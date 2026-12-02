//! Shared leaf constants and host-memory helpers for model VRAM/context fit
//! calculations, breaking the `hardware ↔ models ↔ server` module cycle.

/// Upper cap (MiB) on llama-server's `--cache-ram` prompt cache.
pub const CACHE_RAM_MAX_MIB: u32 = 2048;

/// Maximum concurrent local llama-server slots offered in Settings.
pub const MAX_PARALLEL: u32 = 4;

/// Total installed system RAM in bytes (`0` if `sysinfo` cannot read it).
pub fn total_ram_bytes() -> u64 {
    memory_bytes().0
}

/// Installed and available system RAM in bytes (`(0, 0)` if unreadable).
pub fn memory_bytes() -> (u64, u64) {
    match sysinfo::System::new() {
        Ok(mut sys) => {
            sys.refresh_memory();
            (sys.total_memory(), sys.available_memory())
        }
        Err(e) => {
            log::warn!("could not read system memory: {e}");
            (0, 0)
        }
    }
}
