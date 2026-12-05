use std::pin::Pin;

use crate::models::CoreEvent;

use super::{
    active::{
        run_db_refresh, run_page_refresh, run_tree_refresh, ActiveDatabaseOutcome, ActiveDone,
        ActiveOutcome, ActiveTarget, TreeDone,
    },
    detail::{EXPLICIT_DATABASE_ROW_LIMIT, TUI_DATABASE_ROW_LIMIT},
    digest::{compute_next_active_delay, TreeDigest},
    engine::{ActiveRequest, InFlightActive, PendingActive, SyncEngine},
    prefetch::spawn_sibling_prefetch,
    DetailSyncMode,
};

impl SyncEngine {
    pub(super) fn handle_active_done(
        &mut self,
        done: ActiveDone,
        active_sleep: Pin<&mut tokio::time::Sleep>,
    ) {
        let Some(cur) = self.in_flight_active.take_if(|cur| cur.id == done.id) else {
            return;
        };
        if cur.show_busy {
            self.loud_active_busy = false;
        }

        // If a Conditional fetch already fetched a fresh body (e.g. cold cache / changed ts),
        // it already satisfies a queued Force upgrade for the same target without a second GET.
        let mut next_pending = self.pending_active.take();
        let mut upgraded_emit = cur.emit_unchanged;
        let mut upgraded_busy = cur.show_busy;
        if let (
            ActiveOutcome::Page {
                fetched_body: true, ..
            },
            Some(p),
        ) = (&done.outcome, next_pending.as_ref())
        {
            if p.target == cur.target {
                upgraded_emit |= p.emit_unchanged;
                upgraded_busy |= p.show_busy;
                next_pending = None;
            }
        }
        let will_run_pending_same_target = next_pending
            .as_ref()
            .is_some_and(|p| p.target == cur.target);

        let (ok, unauthenticated, http_requests) = match done.outcome {
            ActiveOutcome::Page {
                detail,
                changed,
                http_requests,
                ..
            } => {
                if !will_run_pending_same_target && (upgraded_emit || changed) {
                    let _ = self.event_tx.send(CoreEvent::PageDetailUpdated(detail));
                }
                (true, false, http_requests)
            }
            ActiveOutcome::Database(db_outcome) => {
                let ActiveDatabaseOutcome {
                    database_id,
                    database,
                    rows,
                    rows_truncated,
                    changed,
                } = *db_outcome;
                if !will_run_pending_same_target && (upgraded_emit || changed) {
                    let _ = self.event_tx.send(CoreEvent::DatabaseRowsUpdated {
                        database_id,
                        database,
                        rows,
                        rows_truncated,
                    });
                }
                (true, false, 2)
            }
            ActiveOutcome::Unauthenticated => (false, true, 0),
            ActiveOutcome::Err => (false, false, 1),
        };

        if ok {
            if (upgraded_busy || self.retry_active)
                && !self.loud_tree_busy
                && !self.loud_active_busy
            {
                self.retry_active = false;
                let _ = self.event_tx.send(CoreEvent::SyncStateChanged {
                    busy: false,
                    summary: "Synced".to_string(),
                });
            }
        } else {
            self.retry_active = !unauthenticated;
        }

        if let Some(next) = next_pending {
            let next_explicit = next.db_max_rows >= EXPLICIT_DATABASE_ROW_LIMIT;
            self.start_active(ActiveRequest {
                target: next.target,
                mode: next.mode,
                explicit_db: next_explicit,
                show_busy: next.show_busy,
                emit_unchanged: next.emit_unchanged,
                interactive: next.interactive,
            });
        } else if !unauthenticated {
            let focus = self.focus_rx.borrow().clone();
            if ActiveTarget::from_focus(&focus).is_some() {
                let delay = compute_next_active_delay(
                    self.active_base_ms,
                    http_requests,
                    self.client.rate_limit_remaining(),
                );
                active_sleep.reset(tokio::time::Instant::now() + delay);
                self.active_timer_armed = true;
            }
            if ok && cur.interactive && self.client.rate_limit_remaining().is_zero() {
                if let Some(prev) = self.in_flight_prefetch.take() {
                    prev.abort();
                }
                self.in_flight_prefetch = Some(spawn_sibling_prefetch(
                    self.client.clone(),
                    self.storage.clone(),
                    cur.target,
                ));
            }
        }
    }

    pub(super) fn handle_tree_done(&mut self, done: TreeDone) {
        self.in_flight_tree = None;
        if done.loud {
            self.loud_tree_busy = false;
        }
        if done.profile_loaded {
            self.profile_loaded = true;
        }
        if let Some((digest, update)) = done.result {
            self.last_tree_digest = Some(digest);
            if let Some((workspace_id, pages, databases)) = update {
                let _ = self.event_tx.send(CoreEvent::WorkspaceTreeUpdated {
                    workspace_id,
                    pages,
                    databases,
                });
            }
            if (done.loud || self.retry_active) && !self.loud_tree_busy && !self.loud_active_busy {
                self.retry_active = false;
                let _ = self.event_tx.send(CoreEvent::SyncStateChanged {
                    busy: false,
                    summary: "Synced".to_string(),
                });
            }
        } else {
            self.retry_active = !done.unauthenticated;
        }
        if done.loud
            && self.pending_tree.is_none()
            && std::mem::take(&mut self.shrink_after_refresh_all)
        {
            let storage = self.storage.clone();
            tokio::task::spawn_blocking(move || storage.shrink_memory());
        }
        if let Some(next_loud) = self.pending_tree.take() {
            self.start_tree(
                next_loud,
                next_loud || !self.profile_loaded,
                self.last_tree_digest,
            );
        }
    }

    fn resolve_db_max_rows(&mut self, target: &ActiveTarget, explicit_db: bool) -> usize {
        match target {
            ActiveTarget::Database(did) => {
                if explicit_db {
                    self.expanded_db = Some(did.clone());
                    EXPLICIT_DATABASE_ROW_LIMIT
                } else if self.expanded_db.as_deref() == Some(did.as_str()) {
                    EXPLICIT_DATABASE_ROW_LIMIT
                } else {
                    self.expanded_db = None;
                    TUI_DATABASE_ROW_LIMIT
                }
            }
            ActiveTarget::Page(_) => {
                self.expanded_db = None;
                TUI_DATABASE_ROW_LIMIT
            }
        }
    }

    fn coalesce_or_abort_in_flight(
        &mut self,
        req: ActiveRequest,
        db_max_rows: usize,
    ) -> Option<ActiveRequest> {
        if let Some(cur) = self.in_flight_active.as_mut() {
            if cur.target == req.target {
                let needs_db_upgrade = matches!(req.target, ActiveTarget::Database(_))
                    && db_max_rows > cur.db_max_rows;
                if !needs_db_upgrade
                    && (cur.mode == DetailSyncMode::Force
                        || req.mode == DetailSyncMode::Conditional)
                {
                    // Share the single in-flight network fetch and upgrade delivery/busy semantics.
                    cur.emit_unchanged |= req.emit_unchanged;
                    cur.interactive |= req.interactive;
                    if req.show_busy && !cur.show_busy {
                        cur.show_busy = true;
                        self.loud_active_busy = true;
                        let summary = match req.target {
                            ActiveTarget::Page(_) => "Loading page...",
                            ActiveTarget::Database(_) => "Querying database...",
                        };
                        let _ = self.event_tx.send(CoreEvent::SyncStateChanged {
                            busy: true,
                            summary: summary.to_string(),
                        });
                    }
                    if self
                        .pending_active
                        .as_ref()
                        .is_some_and(|p| p.target != req.target)
                    {
                        self.pending_active = None;
                    }
                    return None;
                }
                // Upgrade an in-flight Conditional check (or truncated DB poll) for the same item.
                cur.emit_unchanged |= req.emit_unchanged;
                cur.interactive |= req.interactive;
                let merged_busy = self
                    .pending_active
                    .as_ref()
                    .filter(|p| p.target == req.target)
                    .map_or(req.show_busy, |p| p.show_busy || req.show_busy);
                let merged_emit = self
                    .pending_active
                    .as_ref()
                    .filter(|p| p.target == req.target)
                    .map_or(req.emit_unchanged, |p| {
                        p.emit_unchanged || req.emit_unchanged
                    });
                let merged_interactive = self
                    .pending_active
                    .as_ref()
                    .filter(|p| p.target == req.target)
                    .map_or(req.interactive, |p| p.interactive || req.interactive);
                let merged_db_max = self
                    .pending_active
                    .as_ref()
                    .filter(|p| p.target == req.target)
                    .map_or(db_max_rows, |p| p.db_max_rows.max(db_max_rows));
                self.pending_active = Some(PendingActive {
                    target: req.target,
                    mode: DetailSyncMode::Force,
                    db_max_rows: merged_db_max,
                    show_busy: merged_busy,
                    emit_unchanged: merged_emit,
                    interactive: merged_interactive,
                });
                return None;
            }
            // Target changed: cancel stale in-flight fetch so rapid focus churn never drops the latest target.
            cur.handle.abort();
            let was_busy = cur.show_busy;
            self.in_flight_active = None;
            self.pending_active = None;
            if was_busy {
                self.loud_active_busy = false;
                if !req.show_busy && !self.loud_tree_busy {
                    let _ = self.event_tx.send(CoreEvent::SyncStateChanged {
                        busy: false,
                        summary: "Synced".to_string(),
                    });
                }
            }
        }
        Some(req)
    }

    pub(super) fn start_active(&mut self, req: ActiveRequest) {
        // Foreground user/active work always takes priority over background prefetch.
        if let Some(prefetch) = self.in_flight_prefetch.take() {
            prefetch.abort();
        }

        let db_max_rows = self.resolve_db_max_rows(&req.target, req.explicit_db);
        let Some(req) = self.coalesce_or_abort_in_flight(req, db_max_rows) else {
            return;
        };

        self.active_timer_armed = false;
        self.next_active_id = self.next_active_id.wrapping_add(1);
        let req_id = self.next_active_id;
        if req.show_busy {
            self.loud_active_busy = true;
            let summary = match req.target {
                ActiveTarget::Page(_) => "Loading page...",
                ActiveTarget::Database(_) => "Querying database...",
            };
            let _ = self.event_tx.send(CoreEvent::SyncStateChanged {
                busy: true,
                summary: summary.to_string(),
            });
        }

        let c = self.client.clone();
        let s = self.storage.clone();
        let tx = self.event_tx.clone();
        let done_tx = self.active_done_tx.clone();
        let target_spawn = req.target.clone();
        let mode = req.mode;
        let emit_unchanged = req.emit_unchanged;
        let handle = tokio::spawn(async move {
            let outcome = match target_spawn {
                ActiveTarget::Page(ref pid) => {
                    run_page_refresh(&c, &s, &tx, pid, mode, emit_unchanged).await
                }
                ActiveTarget::Database(ref did) => {
                    run_db_refresh(&c, &s, &tx, did, db_max_rows, emit_unchanged).await
                }
            };
            let _ = done_tx.send(ActiveDone {
                id: req_id,
                outcome,
            });
        });

        self.in_flight_active = Some(InFlightActive {
            id: req_id,
            target: req.target,
            mode: req.mode,
            db_max_rows,
            show_busy: req.show_busy,
            emit_unchanged: req.emit_unchanged,
            interactive: req.interactive,
            handle,
        });
    }

    pub(super) fn start_tree(
        &mut self,
        loud: bool,
        fetch_profile: bool,
        previous_digest: Option<TreeDigest>,
    ) {
        if self.in_flight_tree.is_some() {
            let merged_loud = self.pending_tree.unwrap_or(false) || loud;
            self.pending_tree = Some(merged_loud);
            return;
        }
        if loud {
            self.loud_tree_busy = true;
            let _ = self.event_tx.send(CoreEvent::SyncStateChanged {
                busy: true,
                summary: "Syncing workspace...".to_string(),
            });
        }
        let c = self.client.clone();
        let s = self.storage.clone();
        let tx = self.event_tx.clone();
        let done_tx = self.tree_done_tx.clone();
        let handle = tokio::spawn(async move {
            let done = run_tree_refresh(&c, &s, &tx, loud, fetch_profile, previous_digest).await;
            let _ = done_tx.send(done);
        });
        self.in_flight_tree = Some(handle);
    }
}
