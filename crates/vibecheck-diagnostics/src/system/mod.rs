//! Read-only system foundation checkers (Task-03).

pub mod architecture;
mod common;
pub mod disk;
pub mod path;
pub mod powershell;
pub mod windows;

use std::sync::Arc;

use crate::process::{
    ExecutableResolver, ProcessRunner, SafeProcessRunner, SystemExecutableResolver,
};
use vibecheck_core::DiagnosticChecker;

pub use architecture::{
    ArchitectureChecker, ArchitectureProbe, NativeArchitectureProbe, SystemArchitecture,
};
pub use common::SystemProbeError;
pub use disk::{
    DISK_PASS_THRESHOLD_BYTES, DISK_WARNING_THRESHOLD_BYTES, DiskSpaceChecker, DiskSpaceInfo,
    DiskSpaceProbe, GIB, SystemDiskProbe, format_gib,
};
pub use path::{LocalPathState, PathProbe, SystemPathChecker, SystemPathProbe};
pub use powershell::{
    POWERSHELL_MAX_OUTPUT_CHARS, POWERSHELL_TIMEOUT_MS, POWERSHELL_VERSION_ARGS, PowerShellChecker,
};
pub use windows::{
    RegistryWindowsProbe, WindowsVersionChecker, WindowsVersionInfo, WindowsVersionProbe,
};

/// Builds the five Task-03 system-basics checkers in stable display order.
///
/// The returned trait objects can be appended directly to the orchestrator's
/// `Vec<Arc<dyn DiagnosticChecker>>` together with Task-04's environment
/// checkers.
pub fn system_basic_checkers() -> Vec<Arc<dyn DiagnosticChecker>> {
    let resolver: Arc<dyn ExecutableResolver> = Arc::new(SystemExecutableResolver::new());
    let runner: Arc<dyn ProcessRunner> = Arc::new(SafeProcessRunner::with_shared_resolver(
        Arc::clone(&resolver),
    ));
    system_basic_checkers_with(resolver, runner)
}

/// Builds the same five system-basics checkers with an injected resolver and
/// process runner so every app-level checker can share one read-only PATH
/// snapshot and runner policy.
pub fn system_basic_checkers_with(
    resolver: Arc<dyn ExecutableResolver>,
    runner: Arc<dyn ProcessRunner>,
) -> Vec<Arc<dyn DiagnosticChecker>> {
    vec![
        Arc::new(WindowsVersionChecker::new()),
        Arc::new(ArchitectureChecker::new()),
        Arc::new(PowerShellChecker::from_shared(resolver, runner)),
        Arc::new(SystemPathChecker::new()),
        Arc::new(DiskSpaceChecker::new()),
    ]
}
