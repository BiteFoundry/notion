//! Transient toast queue and background task board backed by [`bitefoundry_tui_chrome::toast`].

use std::time::Instant;

use bitefoundry_tui_chrome::toast as chrome;

pub use chrome::{
    TaskEntry as TaskStatus, TaskState, Toast, ToastLevel as ToastKind, STALE_TASK_AFTER,
};

/// Bounded deduplicating queue of active transient toasts.
#[derive(Debug, Default, Clone)]
pub struct ToastQueue {
    inner: chrome::ToastQueue,
}

impl ToastQueue {
    pub const fn new() -> Self {
        Self {
            inner: chrome::ToastQueue::new(),
        }
    }

    pub fn push(&mut self, toast: Toast) {
        self.inner.push(toast);
    }

    pub fn info(&mut self, message: impl Into<String>) {
        self.inner.info(message);
    }

    pub fn success(&mut self, message: impl Into<String>) {
        self.inner.success(message);
    }

    pub fn warning(&mut self, message: impl Into<String>) {
        self.inner.warn(message);
    }

    pub fn error(&mut self, message: impl Into<String>) {
        self.inner.error(message);
    }

    pub fn current(&self) -> Option<&Toast> {
        self.inner.current()
    }

    pub fn latest(&self) -> Option<&Toast> {
        self.inner.current()
    }

    pub fn len(&self) -> usize {
        self.inner.len()
    }

    pub fn is_empty(&self) -> bool {
        self.inner.is_empty()
    }

    pub fn tick(&mut self, now: Instant) -> bool {
        self.inner.tick(now)
    }

    pub fn next_expiry(&self) -> Option<Instant> {
        self.inner.next_expiry()
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }
}

/// Background task board with automatic 120s stale-task leak protection.
#[derive(Debug, Default, Clone)]
pub struct TaskBoard {
    inner: chrome::TaskBoard,
}

impl TaskBoard {
    pub fn begin(&mut self, label: impl Into<String>) {
        let label = label.into();
        self.inner.start(label.clone(), label);
    }

    pub fn finish(&mut self, label: &str, error: Option<String>) {
        match error {
            Some(err) => self.inner.fail(label, err),
            None => self.inner.finish(label),
        }
    }

    pub fn first_running(&self) -> Option<&TaskStatus> {
        self.inner.first_running()
    }

    pub fn last(&self) -> Option<&TaskStatus> {
        self.inner.last()
    }

    pub fn prune_stale(&mut self, now: Instant) -> usize {
        self.inner.prune_stale(now)
    }

    pub fn clear(&mut self) {
        self.inner.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn toasts_expire_deduplicate_and_track_next_expiry() {
        let mut queue = ToastQueue::new();
        assert!(queue.next_expiry().is_none());

        let t0 = Instant::now();
        queue.push(Toast {
            message: "Sync failed".to_string(),
            level: ToastKind::Error,
            created_at: t0,
            ttl: Duration::from_secs(4),
        });
        queue.push(Toast {
            message: "Sync failed".to_string(),
            level: ToastKind::Error,
            created_at: t0 + Duration::from_secs(1),
            ttl: Duration::from_secs(4),
        });
        assert_eq!(queue.len(), 1);
        assert_eq!(queue.next_expiry(), Some(t0 + Duration::from_secs(5)));

        queue.push(Toast {
            message: "earlier".to_string(),
            level: ToastKind::Success,
            created_at: t0,
            ttl: Duration::from_secs(2),
        });
        assert_eq!(queue.next_expiry(), Some(t0 + Duration::from_secs(2)));
        assert!(queue.tick(t0 + Duration::from_secs(2)));
        assert_eq!(queue.len(), 1);
        assert!(queue.tick(t0 + Duration::from_secs(5)));
        assert!(queue.is_empty());
    }

    #[test]
    fn task_board_tracks_running_done_and_120s_stale_guard() {
        let mut board = TaskBoard::default();
        board.begin("history");
        assert_eq!(board.first_running().unwrap().label, "history");
        assert_eq!(board.prune_stale(Instant::now() + STALE_TASK_AFTER), 1);
        assert!(board.first_running().is_none());

        board.begin("sync");
        board.finish("sync", None);
        assert!(board.first_running().is_none());
        assert_eq!(board.last().unwrap().state, TaskState::Done);
    }
}
