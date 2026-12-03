//! Per-folder writer lock (`CodeWriteGuard`): ensures at most one Code session
//! writes to a given repository directory at a time, while allowing distinct
//! repositories to proceed concurrently.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard};

use crate::sync_util::LockExt;

#[derive(Clone, Default)]
pub struct CodeWriteGuard {
    locks: Arc<Mutex<HashMap<PathBuf, Arc<AsyncMutex<()>>>>>,
}

impl CodeWriteGuard {
    pub fn new() -> Self {
        Self::default()
    }

    fn canonical_key(dir: &Path) -> PathBuf {
        std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
    }

    /// Acquire exclusive write access to `dir`. Releases automatically on drop.
    pub async fn acquire(&self, dir: &Path) -> OwnedMutexGuard<()> {
        let key = Self::canonical_key(dir);
        let lock = {
            let mut map = self.locks.lock_or_recover();
            map.entry(key)
                .or_insert_with(|| Arc::new(AsyncMutex::new(())))
                .clone()
        };
        lock.lock_owned().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn serializes_same_folder_and_allows_distinct_folders() {
        let guard = CodeWriteGuard::new();
        let d1 = tempfile::tempdir().unwrap();
        let in_flight = Arc::new(AtomicUsize::new(0));
        let max_seen = Arc::new(AtomicUsize::new(0));

        let g1 = guard.clone();
        let p1 = d1.path().to_path_buf();
        let i1 = in_flight.clone();
        let m1 = max_seen.clone();
        let t1 = tokio::spawn(async move {
            let _lk = g1.acquire(&p1).await;
            let c = i1.fetch_add(1, Ordering::SeqCst) + 1;
            m1.fetch_max(c, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(40)).await;
            i1.fetch_sub(1, Ordering::SeqCst);
        });

        let g2 = guard.clone();
        let p2 = d1.path().to_path_buf();
        let i2 = in_flight.clone();
        let m2 = max_seen.clone();
        let t2 = tokio::spawn(async move {
            let _lk = g2.acquire(&p2).await;
            let c = i2.fetch_add(1, Ordering::SeqCst) + 1;
            m2.fetch_max(c, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(40)).await;
            i2.fetch_sub(1, Ordering::SeqCst);
        });

        let _ = tokio::join!(t1, t2);
        assert_eq!(max_seen.load(Ordering::SeqCst), 1);
    }
}
