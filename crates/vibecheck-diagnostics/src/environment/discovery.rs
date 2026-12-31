//! Read-only host facts used by the optional GUI and SDK checks.
//!
//! Only fixed, documented locations are inspected. Nothing here starts a
//! process, enumerates a disk, or writes to the host.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Narrow read-only view of environment variables.
///
/// Production code reads the current process environment with
/// [`SystemHostEnvironment`]. Tests inject a small key/value map so no real
/// user environment is consulted.
pub trait HostEnvironment: Send + Sync {
    /// Returns one environment variable value, or `None` when it is unset.
    fn variable(&self, name: &str) -> Option<OsString>;
}

/// Real process environment used by the default checker factories.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemHostEnvironment;

impl HostEnvironment for SystemHostEnvironment {
    fn variable(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name)
    }
}

fn non_empty_variable(host: &dyn HostEnvironment, name: &str) -> Option<OsString> {
    host.variable(name)
        .filter(|value| !value.is_empty() && !value.to_string_lossy().trim().is_empty())
}

/// Resolves the local application-data directory from `LOCALAPPDATA`, with
/// the equivalent fixed `%USERPROFILE%\\AppData\\Local` fallback when the
/// dedicated variable is absent.
fn local_app_data(host: &dyn HostEnvironment) -> Option<PathBuf> {
    if let Some(value) = non_empty_variable(host, "LOCALAPPDATA") {
        return Some(PathBuf::from(value));
    }
    non_empty_variable(host, "USERPROFILE")
        .map(|value| PathBuf::from(value).join("AppData").join("Local"))
}

/// Result of a single metadata-only existence check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PathInspection {
    File,
    Directory,
    Other,
    Missing,
    Inaccessible,
}

pub(crate) fn inspect_path(path: &Path) -> PathInspection {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => PathInspection::File,
        Ok(metadata) if metadata.is_dir() => PathInspection::Directory,
        Ok(_) => PathInspection::Other,
        Err(error) if error.kind() == io::ErrorKind::NotFound => PathInspection::Missing,
        Err(_) => PathInspection::Inaccessible,
    }
}

/// Why a candidate location could not be verified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LocationProblem {
    NotAFile,
    NotADirectory,
    Inaccessible,
}

impl LocationProblem {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::NotAFile => "not_a_file",
            Self::NotADirectory => "not_a_directory",
            Self::Inaccessible => "inaccessible",
        }
    }
}

/// Outcome of checking a bounded, ordered list of fixed locations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum LocationOutcome {
    Found {
        path: PathBuf,
        source: &'static str,
    },
    NotFound {
        checked: usize,
    },
    Inconclusive {
        path: PathBuf,
        source: &'static str,
        problem: LocationProblem,
    },
}

fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .to_lowercase()
        .trim_end_matches('\\')
        .to_owned()
}

/// Checks for the VS Code **GUI** executable only.
///
/// `path_candidate` is the static `Code.exe` PATH lookup result. Fixed
/// per-user and per-machine install roots are inspected next. This function
/// never looks for `code`/`code.cmd` and never launches the GUI.
pub(crate) fn detect_vscode_gui(
    host: &dyn HostEnvironment,
    path_candidate: Option<&Path>,
) -> LocationOutcome {
    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |path: PathBuf, source: &'static str| {
        if seen.insert(path_key(&path)) {
            candidates.push((path, source));
        }
    };

    if let Some(path) = path_candidate {
        push(path.to_path_buf(), "path");
    }
    if let Some(local) = local_app_data(host) {
        push(
            local
                .join("Programs")
                .join("Microsoft VS Code")
                .join("Code.exe"),
            "local_app_data",
        );
    }
    if let Some(program_files) = non_empty_variable(host, "ProgramFiles") {
        push(
            PathBuf::from(program_files)
                .join("Microsoft VS Code")
                .join("Code.exe"),
            "program_files",
        );
    }
    if let Some(program_files_x86) = non_empty_variable(host, "ProgramFiles(x86)") {
        push(
            PathBuf::from(program_files_x86)
                .join("Microsoft VS Code")
                .join("Code.exe"),
            "program_files_x86",
        );
    }

    let checked = candidates.len();
    for (path, source) in candidates {
        match inspect_path(&path) {
            PathInspection::File => return LocationOutcome::Found { path, source },
            PathInspection::Missing => continue,
            PathInspection::Directory | PathInspection::Other => {
                return LocationOutcome::Inconclusive {
                    path,
                    source,
                    problem: LocationProblem::NotAFile,
                };
            }
            PathInspection::Inaccessible => {
                return LocationOutcome::Inconclusive {
                    path,
                    source,
                    problem: LocationProblem::Inaccessible,
                };
            }
        }
    }
    LocationOutcome::NotFound { checked }
}

/// Checks Android SDK roots named by the two conventional environment
/// variables and the default Android Studio location. Only `metadata` is
/// consulted: no SDK tool is executed and no directory is traversed.
pub(crate) fn detect_android_sdk(host: &dyn HostEnvironment) -> LocationOutcome {
    let mut candidates: Vec<(PathBuf, &'static str)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut push = |path: PathBuf, source: &'static str| {
        if seen.insert(path_key(&path)) {
            candidates.push((path, source));
        }
    };

    for variable in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Some(value) = non_empty_variable(host, variable) {
            push(PathBuf::from(value), variable);
        }
    }
    if let Some(local) = local_app_data(host) {
        push(local.join("Android").join("Sdk"), "default_local_app_data");
    }

    let checked = candidates.len();
    for (path, source) in candidates {
        match inspect_path(&path) {
            PathInspection::Directory => return LocationOutcome::Found { path, source },
            PathInspection::File | PathInspection::Other => {
                return LocationOutcome::Inconclusive {
                    path,
                    source,
                    problem: LocationProblem::NotADirectory,
                };
            }
            PathInspection::Inaccessible => {
                return LocationOutcome::Inconclusive {
                    path,
                    source,
                    problem: LocationProblem::Inaccessible,
                };
            }
            PathInspection::Missing => continue,
        }
    }
    LocationOutcome::NotFound { checked }
}
