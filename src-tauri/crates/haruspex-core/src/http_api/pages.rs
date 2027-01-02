//! Which browser pages are still there, by the event stream each keeps open,
//! so a shell can end with its page.
//!
//! A page ends its shells itself when it closes (`src/lib/shell/pageShells.ts`).
//! One that crashed, or whose computer went away, can't, and no other page can
//! reach its shells. So a page names itself on its event stream and when it
//! starts a shell, and when it has had no stream for [`GRACE`] its shells end.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Duration;

/// How long a page may be without an event stream: long enough for a laptop
/// that sleeps or a phone that loses its network to come back.
const GRACE: Duration = Duration::from_secs(60 * 60);

/// Ends one shell.
type End = Box<dyn FnOnce() + Send>;

/// The user a page is signed in as, and the id it gave itself.
type Key = (Option<String>, String);

#[derive(Default)]
struct Page {
    /// Its open event streams: two for a moment when it connects again.
    streams: usize,
    /// Counts the times it was left without one, so an older wait knows it
    /// is over.
    left: u64,
    shells: Vec<End>,
}

/// The pages of this process. A clone is the same pages.
#[derive(Clone)]
pub struct Pages {
    open: Arc<Mutex<HashMap<Key, Page>>>,
    grace: Duration,
}

/// One list for the process: the desktop's server starts anew when its
/// settings change, and its pages and their shells stay.
static ALL: LazyLock<Pages> = LazyLock::new(|| Pages::with_grace(GRACE));

impl Default for Pages {
    fn default() -> Self {
        ALL.clone()
    }
}

impl Pages {
    /// Pages of their own, for a test.
    pub fn with_grace(grace: Duration) -> Self {
        Self {
            open: Arc::default(),
            grace,
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Key, Page>> {
        self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `page` of `user` opened an event stream; it is open until the returned
    /// value is dropped. `None` for an id no page of ours sends.
    pub fn stream(&self, user: Option<&str>, page: &str) -> Option<PageStream> {
        let key = key(user, page)?;
        self.lock().entry(key.clone()).or_default().streams += 1;
        Some(PageStream {
            pages: self.clone(),
            key,
        })
    }

    /// `page` of `user` started a shell, which `end` ends.
    pub fn shell(&self, user: Option<&str>, page: &str, end: impl FnOnce() + Send + 'static) {
        let Some(key) = key(user, page) else {
            return;
        };
        let mut open = self.lock();
        let entry = open.entry(key.clone()).or_default();
        entry.shells.push(Box::new(end));
        // It may have gone while its shell was starting.
        if entry.streams == 0 {
            self.wait(key, entry);
        }
    }

    /// End `page`'s shells unless it opens a stream again in time.
    fn wait(&self, key: Key, page: &mut Page) {
        page.left += 1;
        let left = page.left;
        // None as the process ends, and its shells with it.
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let pages = self.clone();
        runtime.spawn(async move {
            tokio::time::sleep(pages.grace).await;
            let gone = {
                let mut open = pages.lock();
                match open.get(&key) {
                    Some(p) if p.streams == 0 && p.left == left => open.remove(&key),
                    _ => None,
                }
            };
            let Some(gone) = gone.filter(|p| !p.shells.is_empty()) else {
                return;
            };
            log::info!("[api] a browser page is gone: ending its shells");
            // Ending a shell waits for its process.
            let _ = tokio::task::spawn_blocking(move || {
                for end in gone.shells {
                    end();
                }
            })
            .await;
        });
    }
}

/// The key of `page`, when it is an id as a page makes one.
fn key(user: Option<&str>, page: &str) -> Option<Key> {
    let plain = !page.is_empty()
        && page.len() <= 64
        && page.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    plain.then(|| (user.map(str::to_string), page.to_string()))
}

/// A page's open event stream.
pub struct PageStream {
    pages: Pages,
    key: Key,
}

impl Drop for PageStream {
    fn drop(&mut self) {
        let mut open = self.pages.lock();
        let Some(page) = open.get_mut(&self.key) else {
            return;
        };
        page.streams -= 1;
        if page.streams > 0 {
            return;
        }
        if page.shells.is_empty() {
            open.remove(&self.key);
        } else {
            self.pages.wait(self.key.clone(), page);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const HOUR: Duration = Duration::from_secs(3600);

    fn counted(pages: &Pages, user: Option<&str>, page: &str) -> Arc<AtomicUsize> {
        let ended = Arc::new(AtomicUsize::new(0));
        let count = ended.clone();
        pages.shell(user, page, move || {
            count.fetch_add(1, Ordering::SeqCst);
        });
        ended
    }

    /// Let `time` pass, and what waited for it run.
    async fn pass(time: Duration) {
        tokio::time::sleep(time).await;
        for _ in 0..20 {
            tokio::task::yield_now().await;
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_stays_away_loses_its_shells() {
        let pages = Pages::with_grace(HOUR);
        let stream = pages.stream(Some("ann"), "p1");
        let ended = counted(&pages, Some("ann"), "p1");
        pass(HOUR * 3).await;
        assert_eq!(ended.load(Ordering::SeqCst), 0, "its stream is open");
        drop(stream);
        pass(HOUR / 2).await;
        assert_eq!(ended.load(Ordering::SeqCst), 0, "it may come back");
        pass(HOUR).await;
        assert_eq!(ended.load(Ordering::SeqCst), 1);
        assert!(pages.lock().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_page_that_comes_back_keeps_them() {
        let pages = Pages::with_grace(HOUR);
        let first = pages.stream(None, "p1");
        let ended = counted(&pages, None, "p1");
        drop(first);
        pass(HOUR / 2).await;
        let second = pages.stream(None, "p1");
        pass(HOUR * 2).await;
        // Away again: the wait starts over.
        drop(second);
        pass(HOUR / 2).await;
        assert_eq!(ended.load(Ordering::SeqCst), 0);
        pass(HOUR).await;
        assert_eq!(ended.load(Ordering::SeqCst), 1);
    }

    /// Another user's page can't keep a shell open by naming its page.
    #[tokio::test(start_paused = true)]
    async fn a_page_is_its_users() {
        let pages = Pages::with_grace(HOUR);
        let _bobs = pages.stream(Some("bob"), "p1");
        let ended = counted(&pages, Some("ann"), "p1");
        pass(HOUR * 2).await;
        assert_eq!(ended.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn only_an_id_a_page_makes_counts() {
        let pages = Pages::with_grace(HOUR);
        for id in ["", "a b", &"x".repeat(65)] {
            assert!(pages.stream(None, id).is_none(), "{id:?}");
        }
        assert!(pages
            .stream(None, "0c5bb1a5-8f0e-4a8e-9a55-0d3b3f1b2c4d")
            .is_some());
    }
}
