//! SQLite-backed storage for Rustick.

pub mod paths;
mod secrets;
pub mod sqlite;
mod transfer;

pub use paths::{attachments_dir, default_data_dir, default_db_path};
pub use sqlite::SqliteStore;
pub use transfer::ImportReport;
