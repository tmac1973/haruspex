//! Pure Rust domain services living inside `haruspex-core`.

pub mod home;

pub use home::{build_home_snapshot, HomeDashboardSnapshot};
