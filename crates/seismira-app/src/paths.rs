//! Finding the application folders.
//!
//! Order: environment variable, the folder next to the executable, and during
//! development the folder in the repository root.

use std::path::PathBuf;

fn find(env: &str, name: &str, dev_fallback: &str) -> PathBuf {
    if let Some(dir) = std::env::var_os(env) {
        return PathBuf::from(dir);
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(name);
        if candidate.is_dir() {
            return candidate;
        }
    }
    PathBuf::from(dev_fallback)
}

/// Files shipped with the application such as fonts (`assets/`).
pub fn assets_dir() -> PathBuf {
    find(
        "SEISMIRA_ASSETS",
        "assets",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets"),
    )
}

/// Processed data (`data/`): map files etc.
pub fn data_dir() -> PathBuf {
    find(
        "SEISMIRA_DATA",
        "data",
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../data"),
    )
}
