//! Persistance : base SQLite, réglages, géométrie de fenêtre, journal.

pub mod db;
pub mod logger;
pub mod paths;
pub mod settings_store;
pub mod window_state;

pub use db::{DownloadsDb, RETRY_MESSAGE_PREFIX};
pub use logger::Logger;
pub use paths::AppPaths;
pub use settings_store::SettingsStore;
pub use window_state::{WindowState, WindowStateStore, Zone};
