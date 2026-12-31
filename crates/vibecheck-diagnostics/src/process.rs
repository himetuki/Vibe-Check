//! Bounded, cancellable process execution and read-only Windows PATH resolution.
//!
//! Ordinary executables are started directly through [`std::process::Command`]
//! with a separate argv and no shell. Batch shims use only the system
//! `cmd.exe` with fixed switches and conservatively validated, quoted tokens.
//! Every started process belongs to a kill-on-close Job Object.

use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs;
use std::io::{self, Read};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use vibecheck_core::CancellationToken;
use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_MORE_DATA, ERROR_SUCCESS, HANDLE,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ,
    RegCloseKey, RegOpenKeyExW, RegQueryValueExW,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const DEFAULT_TIMEOUT_MS: u64 = 8_000;
const DEFAULT_MAX_OUTPUT_CHARS: usize = 16_384;
const OUTPUT_POLL_INTERVAL: Duration = Duration::from_millis(10);
const MAX_BATCH_COMMAND_UNITS: usize = 8_191;
const USER_ENVIRONMENT_KEY: &str = r"Environment";
const SYSTEM_ENVIRONMENT_KEY: &str =
    r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment";
const MAX_REGISTRY_PATH_BYTES: usize = 1024 * 1024;

/// Description of one allowed process launch.
///
/// `executable` may be an absolute path, an explicitly relative path, or a
/// bare command resolved through the runner's [`ExecutableResolver`]. Arguments
/// are always individual values; no argument is ever concatenated into a shell
/// command for ordinary executables.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessRequest {
    pub executable: PathBuf,
    pub args: Vec<String>,
    pub working_directory: Option<PathBuf>,
    pub timeout_ms: u64,
    pub max_output_chars: usize,
}

impl ProcessRequest {
    /// Creates a request with the default 8 second timeout and 16,384-character
    /// per-stream output limits.
    pub fn new(executable: impl Into<PathBuf>) -> Self {
        Self {
            executable: executable.into(),
            args: Vec::new(),
            working_directory: None,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            max_output_chars: DEFAULT_MAX_OUTPUT_CHARS,
        }
    }

    pub fn arg(mut self, argument: impl Into<String>) -> Self {
        self.args.push(argument.into());
        self
    }

    pub fn args<I, S>(mut self, arguments: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.args.extend(arguments.into_iter().map(Into::into));
        self
    }

    pub fn working_directory(mut self, directory: impl Into<PathBuf>) -> Self {
        self.working_directory = Some(directory.into());
        self
    }

    pub fn timeout_ms(mut self, timeout_ms: u64) -> Self {
        self.timeout_ms = timeout_ms;
        self
    }

    pub fn max_output_chars(mut self, max_output_chars: usize) -> Self {
        self.max_output_chars = max_output_chars;
        self
    }
}

impl Default for ProcessRequest {
    fn default() -> Self {
        Self::new(PathBuf::new())
    }
}

/// Structured outcome of a process run; no OS exception escapes to callers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProcessResult {
    pub started: bool,
    pub timed_out: bool,
    pub cancelled: bool,
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub error_message: Option<String>,
}

/// Blocking process runner contract used by diagnostic checkers.
pub trait ProcessRunner: Send + Sync {
    fn run(&self, request: &ProcessRequest, cancel: &CancellationToken) -> ProcessResult;
}

/// Read-only executable and PATH resolution contract.
pub trait ExecutableResolver: Send + Sync {
    /// Returns an existing file candidate without executing it.
    fn resolve(&self, command: &str) -> Option<PathBuf>;

    /// Returns normalized, ordered PATH directories, including nonexistent ones.
    fn effective_path_directories(&self) -> Vec<PathBuf>;
}

/// Default safe process runner backed by a Windows Job Object.
#[derive(Clone)]
pub struct SafeProcessRunner {
    resolver: Arc<dyn ExecutableResolver>,
}

impl SafeProcessRunner {
    /// Creates a runner with the machine's read-only PATH resolver.
    pub fn new() -> Self {
        Self::with_resolver(SystemExecutableResolver::new())
    }

    /// Creates a runner with an injected resolver.
    pub fn with_resolver<R>(resolver: R) -> Self
    where
        R: ExecutableResolver + 'static,
    {
        Self {
            resolver: Arc::new(resolver),
        }
    }

    /// Creates a runner sharing an already-constructed resolver.
    pub fn with_shared_resolver(resolver: Arc<dyn ExecutableResolver>) -> Self {
        Self { resolver }
    }
}

impl Default for SafeProcessRunner {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessRunner for SafeProcessRunner {
    fn run(&self, request: &ProcessRequest, cancel: &CancellationToken) -> ProcessResult {
        if cancel.is_cancelled() {
            return ProcessResult {
                cancelled: true,
                ..ProcessResult::default()
            };
        }

        let command = match prepare_command(request, self.resolver.as_ref()) {
            Ok(command) => command,
            Err(message) => return ProcessResult::not_started(message),
        };

        let job = match JobHandle::new() {
            Ok(job) => job,
            Err(()) => return ProcessResult::not_started("无法创建进程隔离对象。".to_owned()),
        };

        let mut child = match spawn_command(command) {
            Ok(child) => child,
            Err(error) => return ProcessResult::not_started(launch_error_message(&error)),
        };

        let process_handle = child.as_raw_handle() as HANDLE;
        let assigned = unsafe { AssignProcessToJobObject(job.raw(), process_handle) } != 0;
        if !assigned {
            let _ = child.kill();
            let _ = child.wait();
            return ProcessResult {
                started: true,
                error_message: Some("无法将进程加入隔离对象，已终止新进程。".to_owned()),
                ..ProcessResult::default()
            };
        }

        let stdout_thread = match child.stdout.take() {
            Some(pipe) => match spawn_reader(pipe, request.max_output_chars) {
                Ok(handle) => Some(handle),
                Err(()) => {
                    terminate_after_startup_error(&mut child, job);
                    return ProcessResult {
                        started: true,
                        error_message: Some("无法创建标准输出读取线程，已终止进程。".to_owned()),
                        ..ProcessResult::default()
                    };
                }
            },
            None => None,
        };
        let stderr_thread = match child.stderr.take() {
            Some(pipe) => match spawn_reader(pipe, request.max_output_chars) {
                Ok(handle) => Some(handle),
                Err(()) => {
                    terminate_after_startup_error(&mut child, job);
                    let _ = stdout_thread.map(|handle| handle.join());
                    return ProcessResult {
                        started: true,
                        error_message: Some("无法创建标准错误读取线程，已终止进程。".to_owned()),
                        ..ProcessResult::default()
                    };
                }
            },
            None => None,
        };

        let started_at = Instant::now();
        let timeout = Duration::from_millis(request.timeout_ms);
        let mut exit_status: Option<ExitStatus> = None;
        let mut timed_out = false;
        let mut cancelled = false;
        let mut wait_error = false;

        loop {
            if cancel.is_cancelled() {
                cancelled = true;
                break;
            }
            match child.try_wait() {
                Ok(Some(status)) => {
                    exit_status = Some(status);
                    break;
                }
                Ok(None) => {}
                Err(_) => {
                    wait_error = true;
                    break;
                }
            }
            let elapsed = started_at.elapsed();
            if elapsed >= timeout {
                timed_out = true;
                break;
            }
            thread::sleep((timeout - elapsed).min(OUTPUT_POLL_INTERVAL));
        }

        // Always terminate the job after the wait loop: timeout/cancel kill the
        // complete tree, and an otherwise completed root cannot leave behind a
        // descendant that still owns the stdout/stderr pipes.
        let terminated_job = job.terminate(1);
        if timed_out || cancelled || wait_error || !terminated_job {
            let _ = child.kill();
        }
        // Closing the job handle is also a final KILL_ON_JOB_CLOSE safeguard.
        drop(job);
        let final_wait = child.wait();
        let clean_exit = !timed_out && !cancelled && !wait_error && final_wait.is_ok();
        if clean_exit && exit_status.is_none() {
            exit_status = final_wait.ok();
        }

        let stdout = join_reader(stdout_thread);
        let stderr = join_reader(stderr_thread);
        let exit_code = if clean_exit {
            exit_status.and_then(|status| status.code())
        } else {
            None
        };
        let error_message = if timed_out || cancelled {
            None
        } else if !clean_exit || !terminated_job {
            Some("等待或终止进程时发生内部错误。".to_owned())
        } else {
            None
        };

        ProcessResult {
            started: true,
            timed_out,
            cancelled,
            exit_code,
            stdout,
            stderr,
            error_message,
        }
    }
}

impl ProcessResult {
    fn not_started(message: String) -> Self {
        Self {
            error_message: Some(message),
            ..Self::default()
        }
    }
}

fn prepare_command(
    request: &ProcessRequest,
    resolver: &dyn ExecutableResolver,
) -> Result<Command, String> {
    if request.executable.as_os_str().is_empty() {
        return Err("未提供可执行命令。".to_owned());
    }
    let executable_text = request
        .executable
        .to_str()
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| "可执行命令无效。".to_owned())?;
    let resolved = resolver
        .resolve(executable_text)
        .ok_or_else(|| "未找到可执行文件。".to_owned())?;

    if let Some(directory) = request.working_directory.as_deref() {
        let valid_directory = fs::metadata(directory)
            .map(|metadata| metadata.is_dir())
            .unwrap_or(false);
        if !valid_directory {
            return Err("工作目录不存在或不可访问。".to_owned());
        }
    }

    if is_batch_path(&resolved) {
        let program = resolved
            .to_str()
            .ok_or_else(|| "批处理路径包含不允许的编码。".to_owned())?;
        let tail = encode_batch_command(program, &request.args)?;
        let cmd_exe = system_cmd_exe()?;
        let mut command = Command::new(cmd_exe);
        // cmd.exe has non-CRT quoting rules; the entire fixed command tail is
        // supplied as one raw argument after strict validation.
        command.raw_arg(tail);
        configure_command(&mut command, request);
        Ok(command)
    } else {
        let mut command = Command::new(resolved);
        command.args(&request.args);
        configure_command(&mut command, request);
        Ok(command)
    }
}

fn configure_command(command: &mut Command, request: &ProcessRequest) {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(directory) = request.working_directory.as_deref() {
        command.current_dir(directory);
    }
}

fn spawn_command(mut command: Command) -> io::Result<Child> {
    command.spawn()
}

fn launch_error_message(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::NotFound => "无法启动进程：找不到可执行文件或工作目录。".to_owned(),
        io::ErrorKind::PermissionDenied => "无法启动进程：没有执行权限。".to_owned(),
        io::ErrorKind::InvalidInput => "无法启动进程：参数无效。".to_owned(),
        _ => match error.raw_os_error() {
            Some(code) => format!("无法启动进程（Windows 错误码 {code}）。"),
            None => "无法启动进程。".to_owned(),
        },
    }
}

fn terminate_after_startup_error(child: &mut Child, job: JobHandle) {
    let _ = job.terminate(1);
    let _ = child.kill();
    drop(job);
    let _ = child.wait();
}

fn is_batch_path(path: &Path) -> bool {
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
        })
}

fn system_cmd_exe() -> Result<PathBuf, String> {
    let mut buffer = vec![0u16; 260];
    loop {
        let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
        if length == 0 {
            return Err("无法定位 Windows 系统目录中的 cmd.exe。".to_owned());
        }
        let required = length as usize;
        if required >= buffer.len() {
            buffer.resize(required + 1, 0);
            continue;
        }
        let directory = OsString::from_wide(&buffer[..required]);
        let candidate = PathBuf::from(directory).join("cmd.exe");
        if candidate.is_file() {
            return Ok(candidate);
        }
        return Err("系统目录中不存在 cmd.exe。".to_owned());
    }
}

/// Encodes a batch shim command line using cmd's `/s /c` outer-quote convention.
fn encode_batch_command(program: &str, arguments: &[String]) -> Result<String, String> {
    if !is_batch_safe_fragment(program) {
        return Err("批处理路径包含不允许的字符，已拒绝执行。".to_owned());
    }
    if arguments
        .iter()
        .any(|argument| !is_batch_safe_fragment(argument))
    {
        return Err("批处理参数包含不允许的字符，已拒绝执行。".to_owned());
    }

    let mut script = String::new();
    script.push('"');
    script.push_str(program);
    script.push('"');
    for argument in arguments {
        script.push(' ');
        script.push('"');
        script.push_str(argument);
        script.push('"');
    }
    // /s removes exactly the first and last quote and leaves the quoted
    // program/arguments intact. No unquoted caller-controlled token is added.
    let tail = format!("/d /s /v:off /c \"{script}\"");
    if tail.encode_utf16().count() > MAX_BATCH_COMMAND_UNITS {
        return Err("批处理命令行过长，已拒绝执行。".to_owned());
    }
    Ok(tail)
}

/// Conservative allowlist for every batch path and argument fragment.
fn is_batch_safe_fragment(fragment: &str) -> bool {
    fragment.chars().all(|character| {
        if character.is_ascii() {
            character.is_ascii_alphanumeric()
                || matches!(
                    character,
                    ' ' | '_'
                        | '-'
                        | '.'
                        | '\\'
                        | '/'
                        | ':'
                        | '('
                        | ')'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '+'
                        | '='
                        | ','
                        | ';'
                        | '@'
                        | '#'
                        | '$'
                        | '\''
                        | '~'
                        | '`'
                )
        } else {
            // Non-ASCII letters/digits (including Chinese) and a small set of
            // common full-width punctuation are literal inside double quotes.
            character.is_alphanumeric()
                || matches!(
                    character,
                    '（' | '）' | '－' | '＿' | '．' | '，' | '：' | '；' | '·' | '、' | '　'
                )
        }
    })
}

fn spawn_reader<R>(mut reader: R, max_chars: usize) -> Result<thread::JoinHandle<String>, ()>
where
    R: Read + Send + 'static,
{
    thread::Builder::new()
        .name("vibecheck-output-reader".to_owned())
        .spawn(move || drain_output(&mut reader, max_chars))
        .map_err(|_| ())
}

fn join_reader(handle: Option<thread::JoinHandle<String>>) -> String {
    match handle {
        Some(handle) => handle.join().unwrap_or_default(),
        None => String::new(),
    }
}

/// Reads one stream to EOF, retaining at most `max_chars` Unicode scalar values.
///
/// UTF-8 sequences split across reads are decoded correctly. Invalid sequences
/// become U+FFFD, matching boundary-based lossy decoding. Once the retained
/// capacity is reached the remaining bytes are still drained and discarded.
fn drain_output<R: Read>(reader: &mut R, max_chars: usize) -> String {
    const REPLACEMENT: char = '\u{FFFD}';

    let mut output = String::new();
    let mut retained_chars = 0usize;
    let mut carry: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8_192];

    loop {
        let bytes_read = match reader.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };

        if retained_chars >= max_chars {
            carry.clear();
            continue;
        }

        let mut data = Vec::with_capacity(carry.len() + bytes_read);
        data.extend_from_slice(&carry);
        carry.clear();
        data.extend_from_slice(&buffer[..bytes_read]);

        let mut remaining = data.as_slice();
        while !remaining.is_empty() && retained_chars < max_chars {
            match std::str::from_utf8(remaining) {
                Ok(valid) => {
                    append_limited(&mut output, &mut retained_chars, valid, max_chars);
                    break;
                }
                Err(error) => {
                    let valid_length = error.valid_up_to();
                    if valid_length > 0
                        && let Ok(valid) = std::str::from_utf8(&remaining[..valid_length])
                    {
                        append_limited(&mut output, &mut retained_chars, valid, max_chars);
                    }
                    if retained_chars >= max_chars {
                        break;
                    }
                    match error.error_len() {
                        Some(invalid_length) => {
                            output.push(REPLACEMENT);
                            retained_chars += 1;
                            remaining = &remaining[valid_length + invalid_length..];
                        }
                        None => {
                            carry.extend_from_slice(&remaining[valid_length..]);
                            break;
                        }
                    }
                }
            }
        }

        if retained_chars >= max_chars {
            carry.clear();
        }
    }

    if retained_chars < max_chars && !carry.is_empty() {
        output.push(REPLACEMENT);
    }
    output
}

fn append_limited(output: &mut String, retained_chars: &mut usize, text: &str, max_chars: usize) {
    for character in text.chars() {
        if *retained_chars >= max_chars {
            break;
        }
        output.push(character);
        *retained_chars += 1;
    }
}

struct JobHandle(HANDLE);

impl JobHandle {
    fn new() -> Result<Self, ()> {
        let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
        if handle.is_null() {
            return Err(());
        }
        let job = Self(handle);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let configured = unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        } != 0;
        if !configured {
            return Err(());
        }
        Ok(job)
    }

    fn raw(&self) -> HANDLE {
        self.0
    }

    fn terminate(&self, exit_code: u32) -> bool {
        unsafe { TerminateJobObject(self.0, exit_code) != 0 }
    }
}

impl Drop for JobHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Machine-wide read-only PATH inputs, injectable for deterministic tests.
#[derive(Clone)]
pub struct PathEnvironment {
    pub process_path: Option<String>,
    pub user_path: Result<Option<String>, RegistryPathError>,
    pub system_path: Result<Option<String>, RegistryPathError>,
    pub pathext: Option<String>,
    pub current_dir: Option<PathBuf>,
    pub variables: BTreeMap<String, String>,
}

impl fmt::Debug for PathEnvironment {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let user_status = match &self.user_path {
            Ok(None) => "missing",
            Ok(Some(_)) => "present",
            Err(_) => "error",
        };
        let system_status = match &self.system_path {
            Ok(None) => "missing",
            Ok(Some(_)) => "present",
            Err(_) => "error",
        };
        formatter
            .debug_struct("PathEnvironment")
            .field("process_path_present", &self.process_path.is_some())
            .field("user_path_status", &user_status)
            .field("system_path_status", &system_status)
            .field("pathext_present", &self.pathext.is_some())
            .field("current_dir_present", &self.current_dir.is_some())
            .field("variables_count", &self.variables.len())
            .finish_non_exhaustive()
    }
}

impl Default for PathEnvironment {
    fn default() -> Self {
        Self {
            process_path: None,
            user_path: Ok(None),
            system_path: Ok(None),
            pathext: None,
            current_dir: None,
            variables: BTreeMap::new(),
        }
    }
}

impl PathEnvironment {
    /// Captures process PATH/variables and reads only the `Path` registry value
    /// for the current user and the machine.
    pub fn from_process() -> Self {
        let mut variables = BTreeMap::new();
        for (name, value) in std::env::vars_os() {
            if let (Ok(name), Ok(value)) = (name.into_string(), value.into_string()) {
                variables.insert(name, value);
            }
        }
        let process_path =
            std::env::var_os("PATH").map(|value| value.to_string_lossy().into_owned());
        let pathext = std::env::var_os("PATHEXT").map(|value| value.to_string_lossy().into_owned());
        let current_dir = std::env::current_dir().ok();
        let user_path = read_user_path();
        let system_path = read_system_path();
        Self {
            process_path,
            user_path,
            system_path,
            pathext,
            current_dir,
            variables,
        }
    }
}

/// Failure while reading one read-only registry PATH value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegistryPathError {
    Win32(u32),
    InvalidValueType(u32),
    InvalidUtf16,
    TooLarge,
}

impl fmt::Display for RegistryPathError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Win32(code) => write!(formatter, "Windows 注册表读取失败（错误码 {code}）"),
            Self::InvalidValueType(kind) => {
                write!(formatter, "注册表 Path 值的类型不受支持（类型 {kind}）")
            }
            Self::InvalidUtf16 => formatter.write_str("注册表 Path 值不是有效的 UTF-16 文本"),
            Self::TooLarge => formatter.write_str("注册表 Path 值超过安全大小上限"),
        }
    }
}

impl std::error::Error for RegistryPathError {}

/// Which scope's read-only registry PATH produced a failure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegistryPathScope {
    User,
    System,
}

/// One non-fatal registry PATH read failure, retained for diagnostics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistryPathFailure {
    pub scope: RegistryPathScope,
    pub error: RegistryPathError,
}

/// Windows PATH resolver. It inspects the filesystem only and never runs a
/// candidate.
#[derive(Clone)]
pub struct SystemExecutableResolver {
    path_directories: Vec<PathBuf>,
    pathext: Vec<String>,
    current_dir: Option<PathBuf>,
    variables: BTreeMap<String, String>,
    source_errors: Vec<RegistryPathFailure>,
}

impl fmt::Debug for SystemExecutableResolver {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("SystemExecutableResolver")
            .field("path_directory_count", &self.path_directories.len())
            .field("pathext", &self.pathext)
            .field("current_dir_present", &self.current_dir.is_some())
            .field("source_errors", &self.source_errors)
            .finish_non_exhaustive()
    }
}

impl SystemExecutableResolver {
    /// Reads the current process, user registry, and machine registry PATH.
    pub fn new() -> Self {
        Self::from_inputs(PathEnvironment::from_process())
    }

    /// Builds a resolver from injected PATH inputs without touching the real
    /// registry or process environment.
    pub fn from_inputs(inputs: PathEnvironment) -> Self {
        let mut source_errors = Vec::new();
        let mut directories = Vec::new();
        let mut seen = HashSet::new();

        let process_directories = normalize_path_list(
            inputs.process_path.as_deref(),
            &inputs.variables,
            inputs.current_dir.as_deref(),
        );
        append_unique_directories(&mut directories, &mut seen, process_directories);

        match &inputs.user_path {
            Ok(raw) => {
                let user_directories = normalize_path_list(
                    raw.as_deref(),
                    &inputs.variables,
                    inputs.current_dir.as_deref(),
                );
                append_unique_directories(&mut directories, &mut seen, user_directories);
            }
            Err(error) => source_errors.push(RegistryPathFailure {
                scope: RegistryPathScope::User,
                error: error.clone(),
            }),
        }
        match &inputs.system_path {
            Ok(raw) => {
                let system_directories = normalize_path_list(
                    raw.as_deref(),
                    &inputs.variables,
                    inputs.current_dir.as_deref(),
                );
                append_unique_directories(&mut directories, &mut seen, system_directories);
            }
            Err(error) => source_errors.push(RegistryPathFailure {
                scope: RegistryPathScope::System,
                error: error.clone(),
            }),
        }

        let pathext = parse_pathext(inputs.pathext.as_deref());
        Self {
            path_directories: directories,
            pathext,
            current_dir: inputs.current_dir,
            variables: inputs.variables,
            source_errors,
        }
    }

    /// Reports registry reads that failed while other PATH sources remained
    /// usable. No registry values other than `Path` are ever read.
    pub fn source_errors(&self) -> &[RegistryPathFailure] {
        &self.source_errors
    }

    /// Returns normalized PATH directories in process/user/system order.
    pub fn effective_path_directories(&self) -> Vec<PathBuf> {
        self.path_directories.clone()
    }

    /// Resolves a command to an existing file without executing it.
    pub fn resolve(&self, command: &str) -> Option<PathBuf> {
        let trimmed = command.trim();
        let unquoted = trim_outer_quotes(trimmed);
        let expanded = expand_variables(unquoted, &self.variables);
        let cleaned = trim_outer_quotes(expanded.trim());
        if cleaned.is_empty() || cleaned.contains('\0') {
            return None;
        }

        let path = Path::new(cleaned);
        let explicit = path.is_absolute()
            || path.has_root()
            || cleaned.contains('\\')
            || cleaned.contains('/')
            || has_drive_prefix(cleaned);
        if explicit {
            return self.resolve_explicit(cleaned, path);
        }
        if cleaned.contains(':') {
            return None;
        }

        if Path::new(cleaned).extension().is_some() {
            for directory in &self.path_directories {
                let candidate = normalize_lexical(&directory.join(cleaned));
                if let Some(existing) = existing_file_with_actual_name(&candidate) {
                    return Some(existing);
                }
            }
            return None;
        }

        for directory in &self.path_directories {
            for extension in &self.pathext {
                let filename = format!("{cleaned}{extension}");
                let candidate = normalize_lexical(&directory.join(filename));
                if let Some(existing) = existing_file_with_actual_name(&candidate) {
                    return Some(existing);
                }
            }
        }
        None
    }

    fn resolve_explicit(&self, text: &str, path: &Path) -> Option<PathBuf> {
        let base = if path.is_absolute() || path.has_root() || has_drive_prefix(text) {
            path.to_path_buf()
        } else {
            self.current_dir.as_ref()?.join(path)
        };
        let normalized = normalize_lexical(&base);
        let filename = normalized.file_name()?.to_str()?;
        if Path::new(filename).extension().is_some() {
            return existing_file_with_actual_name(&normalized);
        }
        for extension in &self.pathext {
            let mut candidate_os = normalized.as_os_str().to_os_string();
            candidate_os.push(extension);
            let candidate = PathBuf::from(candidate_os);
            if let Some(existing) = existing_file_with_actual_name(&candidate) {
                return Some(existing);
            }
        }
        existing_file_with_actual_name(&normalized)
    }
}

impl Default for SystemExecutableResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecutableResolver for SystemExecutableResolver {
    fn resolve(&self, command: &str) -> Option<PathBuf> {
        Self::resolve(self, command)
    }

    fn effective_path_directories(&self) -> Vec<PathBuf> {
        Self::effective_path_directories(self)
    }
}

fn trim_outer_quotes(value: &str) -> &str {
    value.trim().trim_matches('"').trim()
}

fn clean_path_entry(raw: &str) -> &str {
    trim_outer_quotes(raw)
}

fn has_drive_prefix(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

/// Returns an existing file using the casing exposed by its directory entry.
///
/// Windows filesystem lookup is case-insensitive, while the PATHEXT tokens are
/// conventionally uppercase. Returning the on-disk name keeps resolved paths
/// faithful to the filesystem without resolving symlinks or requiring access
/// to anything except the containing directory.
fn existing_file_with_actual_name(candidate: &Path) -> Option<PathBuf> {
    if !fs::metadata(candidate)
        .map(|metadata| metadata.is_file())
        .unwrap_or(false)
    {
        return None;
    }
    let desired_name = candidate.file_name()?.to_string_lossy();
    let parent = candidate.parent()?;
    if let Ok(entries) = fs::read_dir(parent) {
        for entry in entries.flatten() {
            let entry_name = entry.file_name();
            if entry_name
                .to_string_lossy()
                .eq_ignore_ascii_case(&desired_name)
                && fs::metadata(entry.path())
                    .map(|metadata| metadata.is_file())
                    .unwrap_or(false)
            {
                return Some(entry.path());
            }
        }
    }
    Some(candidate.to_path_buf())
}

fn normalize_path_list(
    raw_path: Option<&str>,
    variables: &BTreeMap<String, String>,
    current_dir: Option<&Path>,
) -> Vec<PathBuf> {
    let Some(raw_path) = raw_path else {
        return Vec::new();
    };
    let expanded = expand_variables(raw_path, variables);
    let mut directories = Vec::new();
    let mut seen = HashSet::new();
    for raw_entry in expanded.split(';') {
        let cleaned = clean_path_entry(raw_entry);
        if cleaned.is_empty() {
            continue;
        }
        let candidate = PathBuf::from(cleaned);
        let absolute =
            if candidate.is_absolute() || candidate.has_root() || has_drive_prefix(cleaned) {
                candidate
            } else if let Some(current_dir) = current_dir {
                current_dir.join(candidate)
            } else {
                candidate
            };
        let normalized = normalize_lexical(&absolute);
        let key = dedupe_path_key(&normalized);
        if seen.insert(key) {
            directories.push(normalized);
        }
    }
    directories
}

fn append_unique_directories(
    target: &mut Vec<PathBuf>,
    seen: &mut HashSet<String>,
    incoming: Vec<PathBuf>,
) {
    for directory in incoming {
        let key = dedupe_path_key(&directory);
        if seen.insert(key) {
            target.push(directory);
        }
    }
}

fn dedupe_path_key(path: &Path) -> String {
    let original = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut key = original.clone();
    while key.len() > 3 && key.ends_with('\\') {
        key.pop();
    }
    if key.is_empty() { original } else { key }
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    let mut has_root = false;
    for component in path.components() {
        match component {
            Component::Prefix(prefix) => normalized.push(prefix.as_os_str()),
            Component::RootDir => {
                normalized.push(Component::RootDir.as_os_str());
                has_root = true;
            }
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(
                    normalized.components().next_back(),
                    Some(Component::Normal(_))
                ) {
                    normalized.pop();
                } else if !has_root {
                    normalized.push("..");
                }
            }
            Component::Normal(part) => normalized.push(part),
        }
    }
    if normalized.as_os_str().is_empty() {
        normalized.push(".");
    }
    normalized
}

fn expand_variables(input: &str, variables: &BTreeMap<String, String>) -> String {
    const MAX_EXPANSION_ROUNDS: usize = 8;

    let mut current = input.to_owned();
    for _ in 0..MAX_EXPANSION_ROUNDS {
        let next = expand_variables_once(&current, variables);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn expand_variables_once(input: &str, variables: &BTreeMap<String, String>) -> String {
    let mut output = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut index = 0usize;
    let mut copied_until = 0usize;
    while index < bytes.len() {
        if bytes[index] != b'%' {
            index += 1;
            continue;
        }
        let Some(relative_end) = input[index + 1..].find('%') else {
            break;
        };
        let end = index + 1 + relative_end;
        let name = &input[index + 1..end];
        if !name.is_empty() {
            let lookup = variables
                .iter()
                .find(|(candidate, _)| candidate.eq_ignore_ascii_case(name))
                .map(|(_, value)| value);
            if let Some(value) = lookup {
                output.push_str(&input[copied_until..index]);
                output.push_str(value);
                index = end + 1;
                copied_until = index;
                continue;
            }
        }
        index = end + 1;
    }
    output.push_str(&input[copied_until..]);
    output
}

fn parse_pathext(raw: Option<&str>) -> Vec<String> {
    const DEFAULT_PATHEXT: [&str; 4] = [".COM", ".EXE", ".BAT", ".CMD"];

    let mut extensions = Vec::new();
    let mut seen = HashSet::new();
    if let Some(raw) = raw {
        for token in raw.split(';') {
            let cleaned = trim_outer_quotes(token);
            if cleaned.is_empty() {
                continue;
            }
            let normalized = if cleaned.starts_with('.') {
                cleaned.to_owned()
            } else {
                format!(".{cleaned}")
            };
            let unsafe_token = normalized.chars().any(|character| {
                character.is_control()
                    || character.is_whitespace()
                    || matches!(character, '/' | '\\' | ':' | ';' | '*' | '?' | '"')
            });
            if unsafe_token {
                continue;
            }
            if seen.insert(normalized.to_ascii_lowercase()) {
                extensions.push(normalized);
            }
        }
    }
    if extensions.is_empty() {
        extensions.extend(
            DEFAULT_PATHEXT
                .iter()
                .map(|extension| (*extension).to_owned()),
        );
    }
    extensions
}

#[cfg(windows)]
mod registry {
    use super::*;

    struct RegistryKey(HKEY);

    impl Drop for RegistryKey {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    RegCloseKey(self.0);
                }
            }
        }
    }

    fn to_wide(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub(super) fn read_path(root: HKEY, subkey: &str) -> Result<Option<String>, RegistryPathError> {
        let subkey_wide = to_wide(subkey);
        let value_wide = to_wide("Path");
        let mut opened: HKEY = std::ptr::null_mut();
        let status = unsafe {
            RegOpenKeyExW(
                root,
                subkey_wide.as_ptr(),
                0,
                KEY_READ | KEY_WOW64_64KEY,
                &mut opened,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(RegistryPathError::Win32(status));
        }
        let key = RegistryKey(opened);

        let mut value_type = 0u32;
        let mut byte_count = 0u32;
        let status = unsafe {
            RegQueryValueExW(
                key.0,
                value_wide.as_ptr(),
                std::ptr::null(),
                &mut value_type,
                std::ptr::null_mut(),
                &mut byte_count,
            )
        };
        if status == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if status != ERROR_SUCCESS {
            return Err(RegistryPathError::Win32(status));
        }
        if !is_string_type(value_type) {
            return Err(RegistryPathError::InvalidValueType(value_type));
        }
        if byte_count as usize > MAX_REGISTRY_PATH_BYTES {
            return Err(RegistryPathError::TooLarge);
        }
        if byte_count == 0 {
            return Ok(Some(String::new()));
        }
        if byte_count % 2 != 0 {
            return Err(RegistryPathError::InvalidUtf16);
        }

        let mut capacity = (byte_count as usize).div_ceil(2).max(1);
        for _ in 0..3 {
            let mut buffer = vec![0u16; capacity];
            let mut queried_type = 0u32;
            let mut queried_bytes = (buffer.len() * 2) as u32;
            let status = unsafe {
                RegQueryValueExW(
                    key.0,
                    value_wide.as_ptr(),
                    std::ptr::null(),
                    &mut queried_type,
                    buffer.as_mut_ptr().cast::<u8>(),
                    &mut queried_bytes,
                )
            };
            if status == ERROR_MORE_DATA {
                if queried_bytes as usize > MAX_REGISTRY_PATH_BYTES {
                    return Err(RegistryPathError::TooLarge);
                }
                capacity = (queried_bytes as usize).div_ceil(2).max(capacity + 1);
                continue;
            }
            if status != ERROR_SUCCESS {
                return Err(RegistryPathError::Win32(status));
            }
            if !is_string_type(queried_type) {
                return Err(RegistryPathError::InvalidValueType(queried_type));
            }
            let bytes_read = queried_bytes as usize;
            if bytes_read > buffer.len() * 2 || bytes_read % 2 != 0 {
                return Err(RegistryPathError::InvalidUtf16);
            }
            let units = &buffer[..bytes_read / 2];
            let end = units
                .iter()
                .position(|unit| *unit == 0)
                .unwrap_or(units.len());
            return String::from_utf16(&units[..end])
                .map(Some)
                .map_err(|_| RegistryPathError::InvalidUtf16);
        }
        Err(RegistryPathError::Win32(ERROR_MORE_DATA))
    }

    fn is_string_type(value_type: u32) -> bool {
        value_type == REG_SZ || value_type == REG_EXPAND_SZ
    }
}

fn read_user_path() -> Result<Option<String>, RegistryPathError> {
    registry::read_path(HKEY_CURRENT_USER, USER_ENVIRONMENT_KEY)
}

fn read_system_path() -> Result<Option<String>, RegistryPathError> {
    registry::read_path(HKEY_LOCAL_MACHINE, SYSTEM_ENVIRONMENT_KEY)
}
