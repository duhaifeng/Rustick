//! SQLite-backed storage for Rustick.

pub mod paths;
pub mod sqlite;

pub use paths::{attachments_dir, default_data_dir, default_db_path};
pub use sqlite::SqliteStore;
