//! Disc planning and optical burning (Linux xorriso, Windows IMAPI2, macOS drutil).

mod burner;
mod history;
mod install;
mod local_id;
mod media;
mod models;
mod pack;
mod project;
mod stage;
mod volid;
mod xorriso;

// Always compiled so unit tests run on Linux CI; wired into create_burner only on macOS.
mod macos_drutil;
#[cfg(target_os = "windows")]
mod windows_imapi;

#[cfg(target_os = "windows")]
pub use windows_imapi::{
    run_burn_job_helper, run_list_drives_helper, BURN_JOB_FLAG, LIST_DRIVES_FLAG,
};

pub use burner::{create_burner, BurnEvent, DiscBurner};
pub use history::{AvailableDownload, BurnHistory, BurnedDisc};
pub use install::{install_xorriso, PackageManager};
pub use local_id::is_local_game_id;
pub use media::DiscMedia;
pub use models::{
    disc_needs_udf, joliet_file_limit_error, xorriso_udf_error, BurnListEntry, BurnOptions,
    BurnPlan, DiscBurnStatus, DiscFilesystem, DiscLayout, DownloadReadiness, OpticalDrive,
    SplitPolicy,
};
pub use pack::{
    folder_size, list_available_downloads, plan_homogeneous_discs, plan_into_discs,
    planned_files_from_download_files, resolve_disc_file_paths,
};
pub use project::BurnProject;
pub use volid::{sanitize_volid, VOLID_MAX_LEN};
