//! What the host has to hand a guest: an address they can reach, and a way to
//! get it onto a phone without typing it. Kept in services
//! (`haruspex_services::owner::guest`), where `haruspex-server` reaches it too.

pub use haruspex_services::owner::guest::{lan_address, qr_matrix, QrMatrix};
