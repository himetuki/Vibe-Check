//! Application-owned paths for the shell and its diagnostics log.
//!
//! A non-blank `VIBECHECK_DATA_DIR` wins; otherwise user data lives under
//! `%LOCALAPPDATA%\VibeCheck`, matching the infrastructure path contract. Only
//! when both environment values are unavailable (an unusual development
//! environment) does the shell fall back to `<workspace>/tmp/runtime`.

use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use vibecheck_infrastructure::AppDataPaths;

/// Filesystem locations used by the GPUI shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppPaths {
    data: AppDataPaths,
    temporary_workspace_default: bool,
}

impl AppPaths {
    /// Builds paths under an explicit root without consulting the environment.
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self {
            data: AppDataPaths::new(root),
            temporary_workspace_default: false,
        }
    }

    /// Resolves paths from the process environment.
    ///
    /// A non-blank override is used verbatim. Otherwise
    /// `%LOCALAPPDATA%\VibeCheck` is used; the workspace temporary root is only
    /// a degraded fallback when both values are unavailable.
    pub fn from_process() -> Self {
        Self::from_lookup(|name| std::env::var_os(name))
    }

    /// Deterministic environment seam used by tests and embedding code.
    pub fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<OsString>,
    {
        match AppDataPaths::from_lookup(lookup) {
            Ok(data) => Self {
                data,
                temporary_workspace_default: false,
            },
            Err(_) => Self {
                data: AppDataPaths::new(workspace_runtime_root()),
                temporary_workspace_default: true,
            },
        }
    }

    /// Default root used only while the shell has no explicit override.
    pub fn workspace_temporary_root() -> PathBuf {
        workspace_runtime_root()
    }

    /// Whether these paths point at the workspace-local temporary default.
    pub fn is_workspace_temporary(&self) -> bool {
        self.temporary_workspace_default
    }

    /// Underlying infrastructure path contract.
    pub fn as_data_paths(&self) -> &AppDataPaths {
        &self.data
    }

    /// The root beneath which database, settings, JSON and logs live.
    pub fn data_dir(&self) -> &Path {
        &self.data.data_dir
    }

    /// Append-only shell log inside this run's private data directory.
    pub fn log_file(&self) -> PathBuf {
        self.data.log_dir.join("vibecheck.log")
    }

    /// Creates only VibeCheck's own data and log directories.
    pub fn ensure_directories(&self) -> io::Result<()> {
        self.data.ensure_directories()
    }
}

/// `<workspace>/tmp/runtime`, located from the crate manifest at build time.
pub fn workspace_runtime_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tmp")
        .join("runtime")
}

/// Path resolution failures that are safe to show to the user.
#[derive(Debug)]
pub enum AppPathsError {
    Io(io::Error),
}

impl fmt::Display for AppPathsError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "无法准备本地运行目录：{error}"),
        }
    }
}

impl std::error::Error for AppPathsError {}

impl From<io::Error> for AppPathsError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}
