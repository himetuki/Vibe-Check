//! Project-owned runtime data locations.

use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::PathBuf;

const DATA_DIR_NAME: &str = "VibeCheck";

/// Failure to determine a safe default data root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AppDataPathsError {
    /// Neither a non-empty `VIBECHECK_DATA_DIR` override nor `LOCALAPPDATA` exists.
    MissingLocalAppData,
}

impl fmt::Display for AppDataPathsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingLocalAppData => formatter
                .write_str("无法确定 VibeCheck 数据目录：LOCALAPPDATA 未设置且没有显式覆盖。"),
        }
    }
}

impl std::error::Error for AppDataPathsError {}

/// Filesystem locations used only by VibeCheck itself.
///
/// The derived file labels live directly under `data_dir`; only `log_dir` is a
/// subdirectory. No user documents or unrelated application folders are used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppDataPaths {
    pub data_dir: PathBuf,
    pub database_path: PathBuf,
    pub settings_path: PathBuf,
    pub custom_tools_path: PathBuf,
    pub log_dir: PathBuf,
}

impl AppDataPaths {
    /// Builds paths beneath an explicit application data root.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        let data_dir = root.into();
        Self {
            database_path: data_dir.join("vibecheck.db"),
            settings_path: data_dir.join("settings.json"),
            custom_tools_path: data_dir.join("custom-tools.json"),
            log_dir: data_dir.join("logs"),
            data_dir,
        }
    }

    /// Resolves the runtime data root from the current process environment.
    ///
    /// A non-blank `VIBECHECK_DATA_DIR` takes priority over
    /// `%LOCALAPPDATA%\VibeCheck`.
    pub fn from_env() -> Result<Self, AppDataPathsError> {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    /// Resolves paths through an injected environment lookup.
    ///
    /// This is the deterministic seam for tests and embedding applications.
    pub fn from_lookup<F>(lookup: F) -> Result<Self, AppDataPathsError>
    where
        F: Fn(&str) -> Option<OsString>,
    {
        if let Some(override_dir) = lookup("VIBECHECK_DATA_DIR") {
            let text = override_dir.to_string_lossy();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Ok(Self::new(trimmed));
            }
        }
        if let Some(local_app_data) = lookup("LOCALAPPDATA") {
            let text = local_app_data.to_string_lossy();
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return Ok(Self::new(PathBuf::from(trimmed).join(DATA_DIR_NAME)));
            }
        }
        Err(AppDataPathsError::MissingLocalAppData)
    }

    /// Creates only VibeCheck's own data and logs directories.
    ///
    /// Database and JSON files are intentionally not created here. Calling
    /// this repeatedly is harmless.
    pub fn ensure_directories(&self) -> io::Result<()> {
        fs::create_dir_all(&self.data_dir)?;
        fs::create_dir_all(&self.log_dir)?;
        Ok(())
    }
}
