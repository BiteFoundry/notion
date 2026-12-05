//! Optional ultra-lightweight single-instance background sync daemon (`notion daemon`).
//!
//! All IPC transport, authenticated framing, broadcast fanout, startup locking, and lifecycle
//! management are provided by [`bitefoundry_runtime::daemon`]; Notion-specific sync hooks and
//! status mapping live here.

use anyhow::{bail, Result};
use bitefoundry_runtime::daemon::{
    self as rt, DaemonBackend, DaemonBindOutcome, DaemonHost, DaemonHostConfig, DaemonPaths,
    DaemonStartConfig, IpcTransportConfig, SyncStatusSnapshot, TuiConnectOptions,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use crate::{
    auth::AuthManager,
    config::AppConfig,
    models::{CoreEvent, POLL_RETRY_SUMMARY},
    notion::NotionClient,
    storage::Storage,
    sync::{self, FocusTarget, SyncCommand, SyncController},
};

fn ipc_config() -> IpcTransportConfig {
    IpcTransportConfig::new("notion-cli", "notion-daemon.sock")
}

fn current_paths() -> DaemonPaths {
    DaemonPaths::prefixed(crate::config::config_dir(), "notion")
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub version: Option<String>,
    pub transport: Option<String>,
    pub endpoint: Option<String>,
    pub user_id: Option<String>,
    pub uptime_secs: Option<u64>,
    pub attached_clients: usize,
    pub sync_busy: bool,
    pub sync_summary: String,
    pub last_sync_at: Option<String>,
    pub last_error: Option<String>,
}

impl From<rt::DaemonStatus> for DaemonStatus {
    fn from(s: rt::DaemonStatus) -> Self {
        Self {
            running: s.running,
            pid: s.pid,
            version: s.version,
            transport: s.transport,
            endpoint: s.endpoint,
            user_id: s.scope,
            uptime_secs: s.uptime_secs,
            attached_clients: s.attached_clients,
            sync_busy: s.sync_busy,
            sync_summary: s.sync_summary,
            last_sync_at: s.last_sync_at,
            last_error: s.last_error,
        }
    }
}

/// Handle returned when a TUI client attaches to a live background sync daemon.
pub struct TuiDaemonConnection {
    pub sync_ctrl: SyncController,
    pub events_rx: mpsc::UnboundedReceiver<CoreEvent>,
    pub status: DaemonStatus,
}

struct NotionDaemonBackend {
    storage: Storage,
    sync_ctrl: SyncController,
    workspace_id: String,
}

impl DaemonBackend<SyncCommand, FocusTarget, CoreEvent> for NotionDaemonBackend {
    fn on_command(&self, cmd: SyncCommand) -> std::result::Result<(), String> {
        if !matches!(cmd, SyncCommand::Shutdown) {
            self.sync_ctrl.request(cmd);
        }
        Ok(())
    }

    fn on_focus(&self, _client_id: Option<u64>, focus: FocusTarget) {
        self.sync_ctrl.set_focus(focus);
    }

    fn apply_event_to_status(&self, ev: &CoreEvent, status: &mut SyncStatusSnapshot) {
        match ev {
            CoreEvent::SyncStateChanged { busy, summary } => {
                status.sync_busy = *busy;
                status.sync_summary = summary.clone();
            }
            CoreEvent::ProfileLoaded(_)
            | CoreEvent::WorkspaceTreeUpdated { .. }
            | CoreEvent::PageDetailUpdated(_)
            | CoreEvent::DatabaseRowsUpdated { .. }
            | CoreEvent::CommentsUpdated { .. } => {
                status.last_sync_at = Some(chrono::Utc::now().to_rfc3339());
                status.last_error = None;
            }
            CoreEvent::SyncError(err) => {
                status.last_error = Some(err.clone());
            }
        }
    }

    fn on_client_attached(&self, _client_id: u64, _status: &rt::DaemonStatus) -> Vec<CoreEvent> {
        self.sync_ctrl.notify_activity();
        Vec::new()
    }

    fn on_client_detached(&self, _client_id: u64, remaining_clients: usize) {
        if remaining_clients == 0 {
            self.sync_ctrl.set_focus(FocusTarget::default());
            // Same worker `Storage::blocking` uses; this hook is sync, so it cannot await it.
            let storage = self.storage.clone();
            tokio::task::spawn_blocking(move || storage.shrink_memory());
        }
    }

    fn on_subscriber_lagged(&self, _skipped: u64) -> Vec<CoreEvent> {
        let Ok(pages) = self.storage.list_page_summaries(&self.workspace_id) else {
            return Vec::new();
        };
        let Ok(databases) = self.storage.list_databases(&self.workspace_id) else {
            return Vec::new();
        };
        vec![CoreEvent::WorkspaceTreeUpdated {
            workspace_id: self.workspace_id.clone(),
            pages,
            databases,
        }]
    }

    fn on_shutdown(&self) {
        self.sync_ctrl.request(SyncCommand::Shutdown);
    }
}

/// Queries live daemon status over IPC (cleaning up stale state files if unreachable).
pub async fn query_daemon_status(_cfg: &AppConfig) -> Result<DaemonStatus> {
    query_daemon_status_at(&current_paths()).await
}

async fn query_daemon_status_at(paths: &DaemonPaths) -> Result<DaemonStatus> {
    Ok(rt::query_daemon_status_at(paths, &ipc_config())
        .await?
        .into())
}

/// Ensures the background daemon process is running, spawning `<current_exe> daemon run` detached if needed.
pub async fn ensure_daemon_started(cfg: &AppConfig) -> Result<DaemonStatus> {
    ensure_daemon_started_at(cfg, &current_paths(), false).await
}

/// Like [`ensure_daemon_started`] for a daemon the TUI starts on the user's behalf: that daemon
/// exits after [`rt::AUTO_SPAWN_IDLE_SHUTDOWN`] without attached clients.
pub async fn ensure_daemon_auto_started(cfg: &AppConfig) -> Result<DaemonStatus> {
    ensure_daemon_started_at(cfg, &current_paths(), true).await
}

async fn ensure_daemon_started_at(
    cfg: &AppConfig,
    paths: &DaemonPaths,
    auto: bool,
) -> Result<DaemonStatus> {
    let mut start_cfg = DaemonStartConfig::new().with_expected_version(env!("CARGO_PKG_VERSION"));
    if auto {
        start_cfg = start_cfg.auto_spawned();
    }
    let cfg_clone = cfg.clone();
    let status = rt::ensure_daemon_started_with_exit_handler(
        paths,
        &ipc_config(),
        &start_cfg,
        |_| async move {
            if let Ok(auth) = AuthManager::new(cfg_clone, None) {
                if auth.current_credential().await.is_none() {
                    return Some("Not logged in. Run 'notion login' first.".to_string());
                }
            }
            None
        },
    )
    .await?;
    Ok(status.into())
}

/// Gracefully stops the running background daemon over IPC, if running.
pub async fn stop_daemon(_cfg: &AppConfig) -> Result<bool> {
    stop_daemon_at(&current_paths()).await
}

async fn stop_daemon_at(paths: &DaemonPaths) -> Result<bool> {
    rt::stop_daemon_at(paths, &ipc_config()).await
}

/// Attempts to attach a TUI session to a running daemon, returning a forwarding `SyncController` and live `CoreEvent` stream.
pub async fn try_connect_tui(
    cfg: &AppConfig,
    expected_user_id: Option<&str>,
) -> Option<TuiDaemonConnection> {
    try_connect_tui_at(cfg, &current_paths(), expected_user_id).await
}

async fn try_connect_tui_at(
    _cfg: &AppConfig,
    paths: &DaemonPaths,
    expected_user_id: Option<&str>,
) -> Option<TuiDaemonConnection> {
    let opts = TuiConnectOptions::new()
        .with_version(env!("CARGO_PKG_VERSION"))
        .with_scope(expected_user_id);
    let client =
        rt::try_connect_tui_at::<SyncCommand, FocusTarget, CoreEvent>(paths, &ipc_config(), &opts)
            .await?;
    let channels = client.into_channels(FocusTarget::default(), |cmd| {
        !matches!(cmd, SyncCommand::Shutdown)
    });
    Some(TuiDaemonConnection {
        sync_ctrl: SyncController::from_channels(channels.focus_tx, channels.cmd_tx),
        events_rx: channels.events_rx,
        status: channels.status.into(),
    })
}

/// Runs the background sync daemon in the foreground until a `Shutdown` RPC or Ctrl+C arrives.
pub async fn run_daemon_foreground(cfg: AppConfig) -> Result<()> {
    let auth = AuthManager::new(cfg.clone(), None)?;
    if auth.current_credential().await.is_none() {
        bail!("Not logged in. Run 'notion login' first.");
    }
    let workspace_id = auth.active_workspace_id().await;
    let storage = Storage::open(&crate::config::db_path(Some(&workspace_id)))?;
    let client = NotionClient::new(&cfg, auth)?;

    let paths = current_paths();
    run_daemon_inner(cfg, paths, client, storage, Some(workspace_id), true, true).await
}

async fn run_daemon_inner(
    cfg: AppConfig,
    paths: DaemonPaths,
    client: NotionClient,
    storage: Storage,
    user_id: Option<String>,
    run_bootstrap: bool,
    enable_signals: bool,
) -> Result<()> {
    let (engine_event_tx, engine_event_rx) = mpsc::unbounded_channel::<CoreEvent>();
    let sync_ctrl = sync::spawn_sync_engine(
        cfg,
        client.clone(),
        storage.clone(),
        engine_event_tx.clone(),
    );

    if run_bootstrap {
        let boot_client = client;
        let boot_storage = storage.clone();
        let boot_tx = engine_event_tx.clone();
        tokio::spawn(async move {
            run_initial_bootstrap(boot_client, boot_storage, boot_tx).await;
        });
    }

    run_daemon_with_engine(
        paths,
        user_id,
        storage,
        sync_ctrl,
        engine_event_rx,
        enable_signals,
    )
    .await
}

async fn run_initial_bootstrap(
    client: NotionClient,
    storage: Storage,
    event_tx: mpsc::UnboundedSender<CoreEvent>,
) {
    let _ = event_tx.send(CoreEvent::SyncStateChanged {
        busy: true,
        summary: "Initial sync...".to_string(),
    });

    match sync::sync_workspace_tree_summaries(&client, &storage).await {
        Ok((workspace_id, pages, databases)) => {
            let _ = event_tx.send(CoreEvent::WorkspaceTreeUpdated {
                workspace_id,
                pages,
                databases,
            });
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary: "Idle".to_string(),
            });
        }
        Err(err) => {
            let summary = if crate::auth::is_unauthenticated_error(&err) {
                "Not signed in".to_string()
            } else {
                POLL_RETRY_SUMMARY.to_string()
            };
            let _ = event_tx.send(CoreEvent::SyncStateChanged {
                busy: false,
                summary,
            });
        }
    }
}

async fn run_daemon_with_engine(
    paths: DaemonPaths,
    user_id: Option<String>,
    storage: Storage,
    sync_ctrl: SyncController,
    engine_event_rx: mpsc::UnboundedReceiver<CoreEvent>,
    enable_signals: bool,
) -> Result<()> {
    let workspace_id = user_id.clone().unwrap_or_else(|| "default".into());
    let host_cfg = DaemonHostConfig::new(paths, ipc_config(), env!("CARGO_PKG_VERSION"))
        .with_scope(user_id)
        .with_signals(enable_signals)
        .with_idle_shutdown_after(rt::auto_spawn_idle_shutdown());
    let backend = NotionDaemonBackend {
        storage,
        sync_ctrl: sync_ctrl.clone(),
        workspace_id,
    };
    match DaemonHost::try_bind(host_cfg, backend).await? {
        DaemonBindOutcome::AlreadyRunning(_) => {
            sync_ctrl.request(SyncCommand::Shutdown);
            Ok(())
        }
        DaemonBindOutcome::Bound(host) => host.serve_with_events(engine_event_rx).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bitefoundry_runtime::daemon::{
        connect_ipc, dir_short_hash, ipc_roundtrip, is_daemon_alive_fast_at, nudge_daemon_at,
        read_json_or_clean, read_limited_line, select_unix_socket_path_with_xdg, write_json_line,
        write_secret_file_atomic, AuthenticatedRequest, DaemonRequest, DaemonResponse,
        DaemonRuntimeInfo, ScopeMatchPolicy, DEFAULT_MAX_IPC_FRAME_BYTES,
    };
    use std::{
        io,
        path::{Path, PathBuf},
        time::{Duration, Instant},
    };
    use tokio::{
        io::{AsyncBufReadExt, BufReader},
        net::TcpListener,
        sync::watch,
    };

    fn is_alive_fast(paths: &DaemonPaths, expected_user_id: Option<&str>) -> bool {
        is_daemon_alive_fast_at(
            paths,
            &ipc_config(),
            Some(env!("CARGO_PKG_VERSION")),
            expected_user_id,
            ScopeMatchPolicy::Permissive,
        )
    }

    struct TestDaemonHarness {
        _dir: tempfile::TempDir,
        paths: DaemonPaths,
        focus_rx: watch::Receiver<FocusTarget>,
        nudge_rx: mpsc::UnboundedReceiver<SyncCommand>,
        engine_event_tx: mpsc::UnboundedSender<CoreEvent>,
        handle: Option<tokio::task::JoinHandle<Result<()>>>,
    }

    impl TestDaemonHarness {
        async fn start(user_id: Option<&str>) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let paths = DaemonPaths::prefixed(dir.path(), "notion");
            let (focus_tx, focus_rx) = watch::channel(FocusTarget::default());
            let (nudge_tx, nudge_rx) = mpsc::unbounded_channel::<SyncCommand>();
            let (engine_event_tx, engine_event_rx) = mpsc::unbounded_channel::<CoreEvent>();
            let sync_ctrl = SyncController::from_channels(focus_tx, nudge_tx);

            let task_paths = paths.clone();
            let uid = user_id.map(str::to_string);
            let storage = Storage::open_in_memory().unwrap();
            let handle = tokio::spawn(async move {
                run_daemon_with_engine(task_paths, uid, storage, sync_ctrl, engine_event_rx, false)
                    .await
            });

            let deadline = Instant::now() + Duration::from_secs(2);
            while Instant::now() < deadline {
                if paths.state_file.exists() && is_alive_fast(&paths, user_id) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }

            Self {
                _dir: dir,
                paths,
                focus_rx,
                nudge_rx,
                engine_event_tx,
                handle: Some(handle),
            }
        }

        async fn wait_exit(&mut self) -> Result<()> {
            if let Some(handle) = self.handle.take() {
                handle.await??;
            }
            Ok(())
        }
    }

    impl Drop for TestDaemonHarness {
        fn drop(&mut self) {
            if let Some(handle) = self.handle.take() {
                handle.abort();
            }
        }
    }

    #[tokio::test]
    async fn daemon_lifecycle_status_and_graceful_shutdown() {
        let mut harness = TestDaemonHarness::start(Some("user-1")).await;
        assert_eq!(
            harness.paths.state_file.file_name().unwrap(),
            "notion-daemon.json"
        );
        assert_eq!(
            harness.paths.lock_file.file_name().unwrap(),
            "notion-daemon.lock"
        );

        assert!(is_alive_fast(&harness.paths, Some("user-1")));
        assert!(is_alive_fast(&harness.paths, None));
        assert!(!is_alive_fast(&harness.paths, Some("other-user")));

        let status = query_daemon_status_at(&harness.paths).await.unwrap();
        assert!(status.running);
        assert_eq!(status.pid, Some(std::process::id()));
        assert_eq!(status.version.as_deref(), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(status.user_id.as_deref(), Some("user-1"));
        assert_eq!(status.attached_clients, 0);

        #[cfg(windows)]
        {
            assert_eq!(status.transport.as_deref(), Some("pipe"));
            assert!(status
                .endpoint
                .as_deref()
                .unwrap()
                .starts_with(r"\\.\pipe\notion-cli-daemon-"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&harness.paths.state_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
            if status.transport.as_deref() == Some("unix") {
                let endpoint = status.endpoint.as_deref().unwrap();
                assert!(endpoint.contains("daemon") && endpoint.ends_with(".sock"));
            }
        }

        let stopped = stop_daemon_at(&harness.paths).await.unwrap();
        assert!(stopped);
        harness.wait_exit().await.unwrap();

        assert!(!harness.paths.state_file.exists());
        assert!(!is_alive_fast(&harness.paths, Some("user-1")));
        let after = query_daemon_status_at(&harness.paths).await.unwrap();
        assert!(!after.running);
    }

    #[tokio::test]
    async fn daemon_rejects_wrong_secret_token() {
        let mut harness = TestDaemonHarness::start(Some("user-sec")).await;
        let info = read_json_or_clean::<DaemonRuntimeInfo>(&harness.paths.state_file).unwrap();
        assert_eq!(info.secret.len(), 64);

        let stream = connect_ipc(
            &ipc_config(),
            &info.transport,
            &info.endpoint,
            Duration::from_millis(500),
        )
        .await
        .unwrap();
        let (read_half, mut write_half) = tokio::io::split(stream);
        let bad_frame = AuthenticatedRequest::<(), ()> {
            secret: "0".repeat(64),
            request: DaemonRequest::Status,
        };
        write_json_line(&mut write_half, &bad_frame).await.unwrap();

        let mut lines = BufReader::new(read_half).lines();
        let resp_line = lines.next_line().await.unwrap().unwrap();
        let resp: DaemonResponse<CoreEvent> = serde_json::from_str(&resp_line).unwrap();
        assert!(matches!(
            resp,
            DaemonResponse::Error { ref message } if message == "unauthorized"
        ));

        let status = query_daemon_status_at(&harness.paths).await.unwrap();
        assert!(status.running);

        assert!(stop_daemon_at(&harness.paths).await.unwrap());
        harness.wait_exit().await.unwrap();
    }

    #[tokio::test]
    async fn tui_attach_broadcast_and_disconnect_keeps_daemon_alive() {
        let mut harness = TestDaemonHarness::start(Some("user-tui")).await;
        let cfg = AppConfig::default();

        let mut conn = try_connect_tui_at(&cfg, &harness.paths, Some("user-tui"))
            .await
            .expect("should attach to running daemon");
        assert!(conn.status.running);
        assert_eq!(conn.status.attached_clients, 1);

        let first_cmd = tokio::time::timeout(Duration::from_secs(1), harness.nudge_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(first_cmd, SyncCommand::NotifyUserActivity));

        let live_status = query_daemon_status_at(&harness.paths).await.unwrap();
        assert_eq!(live_status.attached_clients, 1);

        conn.sync_ctrl.request(SyncCommand::RefreshAll);
        let forwarded_cmd = tokio::time::timeout(Duration::from_secs(1), harness.nudge_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(forwarded_cmd, SyncCommand::RefreshAll));

        conn.sync_ctrl.set_focus(FocusTarget {
            page_id: Some("p-1".to_string()),
            database_id: None,
        });
        tokio::time::timeout(Duration::from_secs(1), harness.focus_rx.changed())
            .await
            .unwrap()
            .unwrap();
        let focus = harness.focus_rx.borrow().clone();
        assert_eq!(focus.page_id.as_deref(), Some("p-1"));

        harness
            .engine_event_tx
            .send(CoreEvent::SyncStateChanged {
                busy: true,
                summary: "Syncing".to_string(),
            })
            .unwrap();
        harness
            .engine_event_tx
            .send(CoreEvent::WorkspaceTreeUpdated {
                workspace_id: "ws-1".to_string(),
                pages: vec![crate::models::NotionPageSummary {
                    id: "p-1".to_string(),
                    workspace_id: "ws-1".to_string(),
                    title: "Welcome".to_string(),
                    ..Default::default()
                }],
                databases: Vec::new(),
            })
            .unwrap();

        let ev1 = tokio::time::timeout(Duration::from_secs(1), conn.events_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            ev1,
            CoreEvent::SyncStateChanged { busy: true, .. }
        ));

        let ev2 = tokio::time::timeout(Duration::from_secs(1), conn.events_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            ev2,
            CoreEvent::WorkspaceTreeUpdated { ref pages, .. } if pages.len() == 1
        ));

        let updated_status = query_daemon_status_at(&harness.paths).await.unwrap();
        assert!(updated_status.sync_busy);
        assert_eq!(updated_status.sync_summary, "Syncing");
        assert!(updated_status.last_sync_at.is_some());

        conn.sync_ctrl.request(SyncCommand::Shutdown);
        drop(conn);

        let deadline = Instant::now() + Duration::from_secs(1);
        let mut detached = false;
        while Instant::now() < deadline {
            let st = query_daemon_status_at(&harness.paths).await.unwrap();
            if st.running && st.attached_clients == 0 {
                detached = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
        assert!(detached, "daemon should remain running with 0 clients");
        assert!(
            harness.focus_rx.borrow().page_id.is_none(),
            "focus must be cleared when last TUI client detaches"
        );

        assert!(nudge_daemon_at::<SyncCommand, FocusTarget>(
            &harness.paths,
            &ipc_config(),
            Some(SyncCommand::RefreshTree),
            None,
        )
        .await
        .unwrap());
        let nudged = tokio::time::timeout(Duration::from_secs(1), harness.nudge_rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(nudged, SyncCommand::RefreshTree));

        assert!(stop_daemon_at(&harness.paths).await.unwrap());
        harness.wait_exit().await.unwrap();
    }

    #[tokio::test]
    async fn stale_daemon_json_is_auto_cleaned_by_probe_and_status() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DaemonPaths::prefixed(dir.path(), "notion");

        let dead_port = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().port()
        };

        let stale = DaemonRuntimeInfo {
            pid: 999_999,
            version: env!("CARGO_PKG_VERSION").to_string(),
            transport: "tcp".to_string(),
            endpoint: format!("127.0.0.1:{dead_port}"),
            secret: "a".repeat(64),
            scope: Some("stale-user".to_string()),
            started_at_unix: 1_700_000_000,
            started_at: "2023-11-14T22:13:20Z".to_string(),
            extra: serde_json::Value::Null,
        };
        write_secret_file_atomic(
            &paths.state_file,
            &serde_json::to_vec_pretty(&stale).unwrap(),
        )
        .unwrap();
        assert!(paths.state_file.exists());

        assert!(!is_alive_fast(&paths, Some("stale-user")));
        let status = query_daemon_status_at(&paths).await.unwrap();
        assert!(!status.running);
        assert!(!paths.state_file.exists());

        write_secret_file_atomic(&paths.state_file, b"{corrupt json").unwrap();
        assert!(!is_alive_fast(&paths, None));
        assert!(!paths.state_file.exists());
    }

    #[tokio::test]
    async fn single_instance_guard_exits_cleanly_when_already_running() {
        let mut harness = TestDaemonHarness::start(Some("user-dup")).await;

        let (focus_tx, _focus_rx) = watch::channel(FocusTarget::default());
        let (nudge_tx, _nudge_rx) = mpsc::unbounded_channel();
        let (_ev_tx, ev_rx) = mpsc::unbounded_channel();
        let dup_ctrl = SyncController::from_channels(focus_tx, nudge_tx);

        let dup_res = run_daemon_with_engine(
            harness.paths.clone(),
            Some("user-dup".into()),
            Storage::open_in_memory().unwrap(),
            dup_ctrl,
            ev_rx,
            false,
        )
        .await;
        assert!(dup_res.is_ok());

        assert!(
            query_daemon_status_at(&harness.paths)
                .await
                .unwrap()
                .running
        );

        assert!(stop_daemon_at(&harness.paths).await.unwrap());
        harness.wait_exit().await.unwrap();
    }

    #[tokio::test]
    async fn ipc_roundtrip_preserves_state_file_on_read_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let paths = DaemonPaths::prefixed(dir.path(), "notion");
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = listener.local_addr().unwrap().to_string();

        let stall_server = tokio::spawn(async move {
            if let Ok((stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(2)).await;
                drop(stream);
            }
        });

        let info = DaemonRuntimeInfo {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            transport: "tcp".to_string(),
            endpoint,
            secret: "b".repeat(64),
            scope: Some("slow-user".to_string()),
            started_at_unix: 1_700_000_000,
            started_at: "2023-11-14T22:13:20Z".to_string(),
            extra: serde_json::Value::Null,
        };
        write_secret_file_atomic(
            &paths.state_file,
            &serde_json::to_vec_pretty(&info).unwrap(),
        )
        .unwrap();

        let resp = ipc_roundtrip::<(), (), ()>(
            &paths,
            &ipc_config(),
            DaemonRequest::Status,
            Duration::from_millis(80),
        )
        .await
        .unwrap();
        assert!(resp.is_none());
        assert!(
            paths.state_file.exists(),
            "read timeout must NOT delete live notion-daemon.json"
        );

        stall_server.abort();
    }

    #[tokio::test]
    async fn read_limited_line_rejects_oversized_frame() {
        let oversized = vec![b'x'; DEFAULT_MAX_IPC_FRAME_BYTES + 16];
        let mut reader = BufReader::new(std::io::Cursor::new(oversized));
        let err = read_limited_line(&mut reader).await.unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);

        let valid = b"{\"ok\":true}\n{\"ok\":false}\n";
        let mut valid_reader = BufReader::new(std::io::Cursor::new(valid));
        assert_eq!(
            read_limited_line(&mut valid_reader)
                .await
                .unwrap()
                .as_deref(),
            Some("{\"ok\":true}")
        );
        assert_eq!(
            read_limited_line(&mut valid_reader)
                .await
                .unwrap()
                .as_deref(),
            Some("{\"ok\":false}")
        );
        assert_eq!(read_limited_line(&mut valid_reader).await.unwrap(), None);
    }

    #[test]
    fn unix_socket_path_isolates_long_profiles_across_xdg_and_tmp() {
        let cfg = ipc_config();
        let short_dir = Path::new("/tmp/nc");
        assert_eq!(
            select_unix_socket_path_with_xdg(&cfg, short_dir, Some("/run/user/1000")),
            short_dir.join("notion-daemon.sock")
        );

        let base = tempfile::tempdir().unwrap();
        let long_seg = "very-long-profile-directory-segment-for-isolation-testing-0123456789";
        let profile_a = base.path().join(long_seg).join("profile-alpha");
        let profile_b = base.path().join(long_seg).join("profile-beta");
        let profile_a_equiv = base.path().join(long_seg).join(".").join("profile-alpha");

        let hash_a = dir_short_hash(&profile_a);
        let hash_b = dir_short_hash(&profile_b);
        let hash_a_equiv = dir_short_hash(&profile_a_equiv);
        assert_eq!(hash_a, hash_a_equiv);
        assert_ne!(hash_a, hash_b);

        let xdg_a = select_unix_socket_path_with_xdg(&cfg, &profile_a, Some("/run/user/1000"));
        let xdg_b = select_unix_socket_path_with_xdg(&cfg, &profile_b, Some("/run/user/1000"));
        assert_eq!(
            xdg_a,
            PathBuf::from("/run/user/1000")
                .join("notion-cli")
                .join(format!("daemon-{hash_a}.sock"))
        );
        assert_eq!(
            xdg_b,
            PathBuf::from("/run/user/1000")
                .join("notion-cli")
                .join(format!("daemon-{hash_b}.sock"))
        );
        assert_ne!(xdg_a, xdg_b);

        let tmp_a = select_unix_socket_path_with_xdg(&cfg, &profile_a, None);
        let tmp_b = select_unix_socket_path_with_xdg(&cfg, &profile_b, None);
        assert_eq!(
            tmp_a,
            PathBuf::from(format!("/tmp/notion-cli-{hash_a}/notion-daemon.sock"))
        );
        assert_ne!(tmp_a, tmp_b);
    }
}
