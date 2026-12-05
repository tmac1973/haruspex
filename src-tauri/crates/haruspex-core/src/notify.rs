//! Desktop notifications from the core: a job that ran while nobody watched
//! says how it ended. The host shows them (the app through its notification
//! plugin); a core with no host shows none.

/// Shows a notification. Best effort: one that can't be shown is dropped.
pub trait Notifier: Send + Sync {
    fn notify(&self, title: &str, body: &str);
}
