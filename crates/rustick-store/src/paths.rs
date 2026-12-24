use std::path::PathBuf;

use directories::ProjectDirs;
use rustick_core::StoreError;

pub fn default_data_dir() -> Result<PathBuf, StoreError> {
    if let Some(dir) = std::env::var_os("RUSTICK_DATA_DIR") {
        if !dir.is_empty() {
            return Ok(PathBuf::from(dir));
        }
    }
    ProjectDirs::from("dev", "Rustick", "rustick")
        .map(|d| d.data_dir().to_path_buf())
        .ok_or_else(|| StoreError::Io("could not resolve data directory".into()))
}

pub fn default_db_path() -> Result<PathBuf, StoreError> {
    Ok(default_data_dir()?.join("rustick.db"))
}

pub fn attachments_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("attachments")
}
