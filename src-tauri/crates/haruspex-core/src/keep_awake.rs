//! Platform-agnostic keep-awake trait injected into [`crate::HaruspexCore`].
//!
//! Desktop Tauri injects `OsKeepAwakeGuard` backed by `PowerInhibitor`
//! (`keepawake`), while headless tests and daemons use [`NoopKeepAwakeGuard`].

use async_trait::async_trait;

#[async_trait]
pub trait KeepAwakeGuard: Send + Sync {
    /// Hold the OS awake while one or more job runs are in flight. Idempotent.
    async fn acquire(&self) -> Result<(), String>;
    /// Release the sleep inhibit when no job runs remain. Idempotent.
    async fn release(&self) -> Result<(), String>;
}

/// No-op implementation for tests and headless environments without OS power APIs.
#[derive(Clone, Debug, Default)]
pub struct NoopKeepAwakeGuard;

#[async_trait]
impl KeepAwakeGuard for NoopKeepAwakeGuard {
    async fn acquire(&self) -> Result<(), String> {
        Ok(())
    }

    async fn release(&self) -> Result<(), String> {
        Ok(())
    }
}
