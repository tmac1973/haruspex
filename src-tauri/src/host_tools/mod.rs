//! The host tools core calls on live in `haruspex_services::host_tools`
//! (`bridge::HostTools`); this builds their hosts from the app's handle.

pub mod check3d;
pub mod command_host;
pub mod media;
pub mod office;

pub use haruspex_services::host_tools::bridge::HostTools;
