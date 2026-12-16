//! Pure Rust domain services living inside `haruspex-core`.

pub mod home;
pub mod host_folders;

pub use home::{build_home_snapshot, HomeDashboardSnapshot};
pub use host_folders::{
    create_host_folder, create_host_folder_within, list_host_folders, list_host_folders_within,
    HostFolderCreateArgs, HostFolderListArgs, HostFolderListing,
};
