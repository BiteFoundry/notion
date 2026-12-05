use anyhow::Result;
use tokio::sync::{mpsc, watch};

use crate::{
    auth::AuthManager,
    config::AppConfig,
    models::{CoreEvent, NOT_SIGNED_IN_SUMMARY},
    notion::NotionClient,
    storage::Storage,
    sync::{self, FocusTarget, SyncCommand, SyncController},
    ui::app::UiMsg,
};

/// Opens the cache at `cache_db` and starts a local sync engine on it with a full refresh
/// requested. This is the step that moves sync to another workspace: the engine it replaces
/// keeps the storage it was started with, so it must be shut down, not reused.
///
/// Must be called inside a Tokio runtime.
pub fn rebind_sync(
    config: AppConfig,
    client: NotionClient,
    cache_db: &std::path::Path,
    core_tx: mpsc::UnboundedSender<CoreEvent>,
) -> Result<(SyncController, Storage)> {
    let storage = Storage::open(cache_db)?;
    let ctrl = sync::spawn_sync_engine(config, client, storage.clone(), core_tx);
    ctrl.request(SyncCommand::RefreshAll);
    Ok((ctrl, storage))
}

enum BindingEnd {
    Shutdown,
    Switch(String),
}

async fn next_switch(switch_rx: &mut mpsc::UnboundedReceiver<String>) -> String {
    let Some(mut workspace_id) = switch_rx.recv().await else {
        return std::future::pending().await;
    };
    while let Ok(later) = switch_rx.try_recv() {
        workspace_id = later;
    }
    workspace_id
}

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_sync_supervisor(
    config: AppConfig,
    auth: AuthManager,
    client: NotionClient,
    storage: Storage,
    core_tx: mpsc::UnboundedSender<CoreEvent>,
    ui_tx: mpsc::UnboundedSender<UiMsg>,
    mut proxy_focus_rx: watch::Receiver<FocusTarget>,
    mut proxy_nudge_rx: mpsc::UnboundedReceiver<SyncCommand>,
    mut switch_rx: mpsc::UnboundedReceiver<String>,
) {
    tokio::spawn(async move {
        let mut ws_id = auth.active_workspace_id().await;
        if core_tx.is_closed() {
            return;
        }
        if config.auto_daemon && auth.current_credential().await.is_some() {
            let _ = crate::daemon::ensure_daemon_auto_started(&config).await;
        }
        if core_tx.is_closed() {
            return;
        }
        let mut launch_storage = Some(storage);
        loop {
            match run_sync_binding(
                &config,
                &auth,
                &client,
                &mut launch_storage,
                &ws_id,
                &core_tx,
                &ui_tx,
                &mut proxy_focus_rx,
                &mut proxy_nudge_rx,
                &mut switch_rx,
            )
            .await
            {
                BindingEnd::Shutdown => return,
                BindingEnd::Switch(next) => ws_id = next,
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn run_sync_binding(
    config: &AppConfig,
    auth: &AuthManager,
    client: &NotionClient,
    launch_storage: &mut Option<Storage>,
    ws_id: &str,
    core_tx: &mpsc::UnboundedSender<CoreEvent>,
    ui_tx: &mpsc::UnboundedSender<UiMsg>,
    proxy_focus_rx: &mut watch::Receiver<FocusTarget>,
    proxy_nudge_rx: &mut mpsc::UnboundedReceiver<SyncCommand>,
    switch_rx: &mut mpsc::UnboundedReceiver<String>,
) -> BindingEnd {
    if auth.current_credential().await.is_none() {
        let _ = core_tx.send(CoreEvent::SyncStateChanged {
            busy: false,
            summary: NOT_SIGNED_IN_SUMMARY.to_string(),
        });
        loop {
            tokio::select! {
                cmd = proxy_nudge_rx.recv() => match cmd {
                    None | Some(SyncCommand::Shutdown) => return BindingEnd::Shutdown,
                    Some(SyncCommand::RefreshAll | SyncCommand::RefreshTree) => {
                        if auth.current_credential().await.is_some() {
                            if config.auto_daemon {
                                let _ = crate::daemon::ensure_daemon_auto_started(config).await;
                            }
                            return BindingEnd::Switch(auth.active_workspace_id().await);
                        } else {
                            let _ = core_tx.send(CoreEvent::SyncError(
                                "Not signed in — run `notion login` first".to_string(),
                            ));
                            let _ = core_tx.send(CoreEvent::SyncStateChanged {
                                busy: false,
                                summary: NOT_SIGNED_IN_SUMMARY.to_string(),
                            });
                        }
                    }
                    Some(_) => {}
                },
                changed = proxy_focus_rx.changed() => {
                    if changed.is_err() {
                        return BindingEnd::Shutdown;
                    }
                    let _ = proxy_focus_rx.borrow_and_update();
                }
                next = next_switch(switch_rx) => return BindingEnd::Switch(next),
            }
        }
    }

    let launch_storage = launch_storage.take();
    let after_switch = launch_storage.is_none();
    let mut fell_back = false;
    if let Some(mut conn) = crate::daemon::try_connect_tui(config, Some(ws_id)).await {
        let _ = ui_tx.send(UiMsg::DaemonAttached {
            pid: conn.status.pid,
            sync_busy: conn.status.sync_busy,
        });
        if after_switch {
            conn.sync_ctrl.request(SyncCommand::RefreshAll);
        }
        forward_initial_focus(&conn.sync_ctrl, proxy_focus_rx, true);
        loop {
            tokio::select! {
                ev = conn.events_rx.recv() => match ev {
                    Some(core_ev) => {
                        if core_tx.send(core_ev).is_err() {
                            return BindingEnd::Shutdown;
                        }
                    }
                    None => { fell_back = true; break; }
                },
                cmd = proxy_nudge_rx.recv() => match cmd {
                    None | Some(SyncCommand::Shutdown) => return BindingEnd::Shutdown,
                    Some(cmd) => conn.sync_ctrl.request(cmd),
                },
                changed = proxy_focus_rx.changed() => {
                    if changed.is_err() { return BindingEnd::Shutdown; }
                    conn.sync_ctrl.set_focus(proxy_focus_rx.borrow_and_update().clone());
                }
                next = next_switch(switch_rx) => return BindingEnd::Switch(next),
            }
        }
    }
    if core_tx.is_closed() {
        return BindingEnd::Shutdown;
    }
    let local_ctrl = match launch_storage {
        Some(storage) => {
            let ctrl =
                sync::spawn_sync_engine(config.clone(), client.clone(), storage, core_tx.clone());
            let _ = ui_tx.send(if fell_back {
                UiMsg::DaemonDetached
            } else {
                UiMsg::StartLocalBootstrap
            });
            Some(ctrl)
        }
        None => match rebind_sync(
            config.clone(),
            client.clone(),
            &crate::config::db_path(Some(ws_id)),
            core_tx.clone(),
        ) {
            Ok((ctrl, _)) => {
                if fell_back {
                    let _ = ui_tx.send(UiMsg::DaemonDetached);
                }
                Some(ctrl)
            }
            Err(_) => None,
        },
    };
    if let Some(ctrl) = &local_ctrl {
        forward_initial_focus(ctrl, proxy_focus_rx, fell_back);
    }
    loop {
        tokio::select! {
            cmd = proxy_nudge_rx.recv() => match cmd {
                None | Some(SyncCommand::Shutdown) => {
                    if let Some(c) = &local_ctrl { c.request(SyncCommand::Shutdown); }
                    return BindingEnd::Shutdown;
                }
                Some(cmd) => if let Some(c) = &local_ctrl { c.request(cmd); },
            },
            changed = proxy_focus_rx.changed() => {
                if changed.is_err() {
                    if let Some(c) = &local_ctrl { c.request(SyncCommand::Shutdown); }
                    return BindingEnd::Shutdown;
                }
                let focus = proxy_focus_rx.borrow_and_update().clone();
                if let Some(c) = &local_ctrl { c.set_focus(focus); }
            }
            next = next_switch(switch_rx) => {
                if let Some(c) = &local_ctrl { c.request(SyncCommand::Shutdown); }
                return BindingEnd::Switch(next);
            }
        }
    }
}

fn forward_initial_focus(
    ctrl: &SyncController,
    focus_rx: &mut watch::Receiver<FocusTarget>,
    refresh: bool,
) {
    let focus = focus_rx.borrow_and_update().clone();
    if focus == FocusTarget::default() {
        return;
    }
    ctrl.set_focus(focus.clone());
    if refresh {
        if let Some(page_id) = focus.page_id {
            ctrl.request(SyncCommand::RefreshPage { page_id });
        } else if let Some(database_id) = focus.database_id {
            ctrl.request(SyncCommand::RefreshDatabase { database_id });
        }
    }
}
