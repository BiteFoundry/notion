use std::time::Duration;

use tokio::sync::{mpsc, watch};

use crate::{config::AppConfig, models::CoreEvent, notion::NotionClient, storage::Storage};

use super::{
    active::{ActiveDone, ActiveTarget, TreeDone},
    digest::TreeDigest,
    DetailSyncMode, FocusTarget, SyncCommand, SyncController,
};

pub(super) struct InFlightActive {
    pub(super) id: u64,
    pub(super) target: ActiveTarget,
    pub(super) mode: DetailSyncMode,
    pub(super) db_max_rows: usize,
    pub(super) show_busy: bool,
    pub(super) emit_unchanged: bool,
    pub(super) interactive: bool,
    pub(super) handle: tokio::task::JoinHandle<()>,
}

pub(super) struct PendingActive {
    pub(super) target: ActiveTarget,
    pub(super) mode: DetailSyncMode,
    pub(super) db_max_rows: usize,
    pub(super) show_busy: bool,
    pub(super) emit_unchanged: bool,
    pub(super) interactive: bool,
}

pub(super) struct ActiveRequest {
    pub(super) target: ActiveTarget,
    pub(super) mode: DetailSyncMode,
    pub(super) explicit_db: bool,
    pub(super) show_busy: bool,
    pub(super) emit_unchanged: bool,
    pub(super) interactive: bool,
}

pub(super) struct SyncEngine {
    pub(super) client: NotionClient,
    pub(super) storage: Storage,
    pub(super) event_tx: mpsc::UnboundedSender<CoreEvent>,
    pub(super) focus_rx: watch::Receiver<FocusTarget>,
    pub(super) cmd_rx: mpsc::UnboundedReceiver<SyncCommand>,
    pub(super) active_done_tx: mpsc::UnboundedSender<ActiveDone>,
    pub(super) active_done_rx: mpsc::UnboundedReceiver<ActiveDone>,
    pub(super) tree_done_tx: mpsc::UnboundedSender<TreeDone>,
    pub(super) tree_done_rx: mpsc::UnboundedReceiver<TreeDone>,
    pub(super) active_base_ms: u64,
    pub(super) tree_ms: u64,
    pub(super) active_timer_armed: bool,
    pub(super) in_flight_active: Option<InFlightActive>,
    pub(super) pending_active: Option<PendingActive>,
    pub(super) in_flight_tree: Option<tokio::task::JoinHandle<()>>,
    pub(super) pending_tree: Option<bool>,
    pub(super) in_flight_prefetch: Option<tokio::task::JoinHandle<()>>,
    pub(super) loud_active_busy: bool,
    pub(super) loud_tree_busy: bool,
    /// Set by an explicit `RefreshAll`; the loud tree run that completes it shrinks SQLite memory.
    pub(super) shrink_after_refresh_all: bool,
    pub(super) retry_active: bool,
    pub(super) profile_loaded: bool,
    pub(super) last_tree_digest: Option<TreeDigest>,
    pub(super) next_active_id: u64,
    // Database the user explicitly asked to refresh; remembered while staying focused on
    // that database so the 5s background poll never clobbers a >250-row loaded database
    // back to a truncated 250-row slice.
    pub(super) expanded_db: Option<String>,
}

impl SyncEngine {
    fn new(
        config: &AppConfig,
        client: NotionClient,
        storage: Storage,
        event_tx: mpsc::UnboundedSender<CoreEvent>,
        focus_rx: watch::Receiver<FocusTarget>,
        cmd_rx: mpsc::UnboundedReceiver<SyncCommand>,
    ) -> Self {
        let (active_done_tx, active_done_rx) = mpsc::unbounded_channel();
        let (tree_done_tx, tree_done_rx) = mpsc::unbounded_channel();
        Self {
            client,
            storage,
            event_tx,
            focus_rx,
            cmd_rx,
            active_done_tx,
            active_done_rx,
            tree_done_tx,
            tree_done_rx,
            active_base_ms: config.effective_active_poll_ms().max(3_000),
            tree_ms: config.sync_poll_ms.max(15_000),
            active_timer_armed: false,
            in_flight_active: None,
            pending_active: None,
            in_flight_tree: None,
            pending_tree: None,
            in_flight_prefetch: None,
            loud_active_busy: false,
            loud_tree_busy: false,
            shrink_after_refresh_all: false,
            retry_active: false,
            profile_loaded: false,
            last_tree_digest: None,
            next_active_id: 0,
            expanded_db: None,
        }
    }

    async fn run(mut self) {
        let active_sleep = tokio::time::sleep(Duration::from_millis(self.active_base_ms));
        tokio::pin!(active_sleep);

        let mut tree_tick = tokio::time::interval(Duration::from_millis(self.tree_ms));
        tree_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume initial immediate tick so bootstrap controls first tree fetch.
        tree_tick.tick().await;

        loop {
            tokio::select! {
                biased;
                maybe_cmd = self.cmd_rx.recv() => {
                    if self.handle_command(maybe_cmd) {
                        break;
                    }
                }
                Ok(()) = self.focus_rx.changed() => {
                    if self.handle_focus_changed() {
                        break;
                    }
                }
                Some(done) = self.active_done_rx.recv() => {
                    self.handle_active_done(done, active_sleep.as_mut());
                }
                Some(done) = self.tree_done_rx.recv() => {
                    self.handle_tree_done(done);
                }
                _ = &mut active_sleep, if self.active_timer_armed => {
                    self.handle_active_timer();
                }
                _ = tree_tick.tick() => {
                    self.start_tree(false, !self.profile_loaded, self.last_tree_digest);
                }
            }
        }

        self.abort_in_flight();
    }

    fn handle_command(&mut self, maybe_cmd: Option<SyncCommand>) -> bool {
        match maybe_cmd {
            None | Some(SyncCommand::Shutdown) => return true,
            Some(SyncCommand::NotifyUserActivity) => {}
            Some(SyncCommand::RefreshAll) => self.start_refresh_all(),
            Some(SyncCommand::RefreshTree) => {
                self.start_tree(true, !self.profile_loaded, None);
            }
            Some(SyncCommand::RefreshPage { page_id }) => {
                if self.focus_rx.has_changed().unwrap_or(false)
                    && self.focus_rx.borrow().page_id.as_deref() == Some(page_id.as_str())
                {
                    let _ = self.focus_rx.borrow_and_update();
                }
                self.start_active(ActiveRequest {
                    target: ActiveTarget::Page(page_id),
                    mode: DetailSyncMode::Force,
                    explicit_db: false,
                    show_busy: false,
                    emit_unchanged: true,
                    interactive: false,
                });
            }
            Some(SyncCommand::RefreshDatabase { database_id }) => {
                if self.focus_rx.has_changed().unwrap_or(false)
                    && self.focus_rx.borrow().database_id.as_deref() == Some(database_id.as_str())
                {
                    let _ = self.focus_rx.borrow_and_update();
                }
                self.start_active(ActiveRequest {
                    target: ActiveTarget::Database(database_id),
                    mode: DetailSyncMode::Force,
                    explicit_db: true,
                    show_busy: false,
                    emit_unchanged: true,
                    interactive: false,
                });
            }
        }
        false
    }

    fn handle_focus_changed(&mut self) -> bool {
        let focus = self.focus_rx.borrow_and_update().clone();
        // Coalesce a back-to-back RefreshPage/RefreshDatabase/RefreshAll sent alongside
        // set_focus so a single page open or attach never fetches the block tree twice.
        let mut deferred_cmd = None;
        let mut mode = DetailSyncMode::Conditional;
        let mut coalesced_explicit_db = false;
        if let Ok(cmd) = self.cmd_rx.try_recv() {
            match (&cmd, &focus.page_id, &focus.database_id) {
                (SyncCommand::RefreshPage { page_id }, Some(fp), _) if page_id == fp => {
                    mode = DetailSyncMode::Force;
                }
                (SyncCommand::RefreshDatabase { database_id }, _, Some(fd))
                    if database_id == fd =>
                {
                    mode = DetailSyncMode::Force;
                    coalesced_explicit_db = true;
                }
                _ => {
                    deferred_cmd = Some(cmd);
                }
            }
        }
        if let Some(SyncCommand::RefreshAll) = deferred_cmd {
            self.start_refresh_all();
            return false;
        }
        if let Some(target) = ActiveTarget::from_focus(&focus) {
            self.start_active(ActiveRequest {
                target,
                mode,
                explicit_db: coalesced_explicit_db,
                show_busy: false,
                emit_unchanged: true,
                interactive: true,
            });
        } else {
            self.clear_active_focus();
        }
        if let Some(other) = deferred_cmd {
            return self.handle_deferred_command(other);
        }
        false
    }

    fn handle_deferred_command(&mut self, other: SyncCommand) -> bool {
        match other {
            SyncCommand::Shutdown => return true,
            SyncCommand::NotifyUserActivity | SyncCommand::RefreshAll => {}
            SyncCommand::RefreshTree => {
                self.start_tree(true, !self.profile_loaded, None);
            }
            SyncCommand::RefreshPage { page_id } => {
                self.start_active(ActiveRequest {
                    target: ActiveTarget::Page(page_id),
                    mode: DetailSyncMode::Force,
                    explicit_db: false,
                    show_busy: false,
                    emit_unchanged: true,
                    interactive: false,
                });
            }
            SyncCommand::RefreshDatabase { database_id } => {
                self.start_active(ActiveRequest {
                    target: ActiveTarget::Database(database_id),
                    mode: DetailSyncMode::Force,
                    explicit_db: true,
                    show_busy: false,
                    emit_unchanged: true,
                    interactive: false,
                });
            }
        }
        false
    }

    fn handle_active_timer(&mut self) {
        self.active_timer_armed = false;
        let focus = self.focus_rx.borrow().clone();
        if let Some(target) = ActiveTarget::from_focus(&focus) {
            self.start_active(ActiveRequest {
                target,
                mode: DetailSyncMode::Force,
                explicit_db: false,
                show_busy: false,
                emit_unchanged: false,
                interactive: false,
            });
        }
    }

    fn start_refresh_all(&mut self) {
        self.shrink_after_refresh_all = true;
        self.start_tree(true, true, None);
        // Consume any pending focus change so RefreshAll fetches the
        // active page/database exactly once with full explicit DB limit.
        let focus = self.focus_rx.borrow_and_update().clone();
        if let Some(target) = ActiveTarget::from_focus(&focus) {
            let explicit_db = matches!(target, ActiveTarget::Database(_));
            self.start_active(ActiveRequest {
                target,
                mode: DetailSyncMode::Force,
                explicit_db,
                show_busy: true,
                emit_unchanged: true,
                interactive: false,
            });
        }
    }

    fn clear_active_focus(&mut self) {
        // Focus cleared (e.g., last daemon TUI client detached): stop active polling.
        self.expanded_db = None;
        if let Some(prefetch) = self.in_flight_prefetch.take() {
            prefetch.abort();
        }
        if let Some(cur) = self.in_flight_active.take() {
            cur.handle.abort();
            if cur.show_busy {
                self.loud_active_busy = false;
                if !self.loud_tree_busy {
                    let _ = self.event_tx.send(CoreEvent::SyncStateChanged {
                        busy: false,
                        summary: "Synced".to_string(),
                    });
                }
            }
        }
        self.pending_active = None;
        self.active_timer_armed = false;
    }

    fn abort_in_flight(&mut self) {
        if let Some(prefetch) = self.in_flight_prefetch.take() {
            prefetch.abort();
        }
        if let Some(cur) = self.in_flight_active.take() {
            cur.handle.abort();
        }
        if let Some(handle) = self.in_flight_tree.take() {
            handle.abort();
        }
    }
}

/// Spawns the background sync loop returning a `SyncController`.
pub fn spawn_sync_engine(
    config: AppConfig,
    client: NotionClient,
    storage: Storage,
    event_tx: mpsc::UnboundedSender<CoreEvent>,
) -> SyncController {
    let (focus_tx, focus_rx) = watch::channel(FocusTarget::default());
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel::<SyncCommand>();

    let engine = SyncEngine::new(&config, client, storage, event_tx, focus_rx, cmd_rx);
    tokio::spawn(engine.run());

    SyncController::from_channels(focus_tx, cmd_tx)
}
