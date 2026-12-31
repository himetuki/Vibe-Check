//! Read-only system-drive free-space check with fixed GiB thresholds.

use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticChecker, DiagnosticResult, DiagnosticStatus, IssueSeverity,
};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows_sys::Win32::System::SystemInformation::GetSystemWindowsDirectoryW;

use crate::system::common::{
    SystemProbeError, cancelled_result, faq, insert_probe_error_metadata, issue, new_result,
};

pub const ID: &str = "system.disk";
pub const NAME: &str = "系统盘空间";
pub const WEIGHT: f64 = 2.0;

/// One binary GiB, used for both thresholds and display values.
pub const GIB: u64 = 1_073_741_824;
/// Available space at or above this many bytes is Passed.
pub const DISK_PASS_THRESHOLD_BYTES: u64 = 10 * GIB;
/// Available space at or above this many bytes is Warning; below is Failed.
pub const DISK_WARNING_THRESHOLD_BYTES: u64 = 2 * GIB;

const DISK_EXPLANATION: &str = "系统盘保存 Windows、开发工具和构建缓存。可用空间低于 10 GiB 时，大型更新、编译或日志写入更容易失败；低于 2 GiB 时风险显著升高。这里的 GiB 按 1024³ 字节计算，显示值向下保留两位小数；结果只代表本次容量快照，不会清理或扩容。";
const DISK_RECOMMENDATION: &str = "建议清理临时文件、旧构建缓存或不再需要的大文件，或为系统盘扩容；VibeCheck 不会自动删除、移动或修改任何文件。";

/// Capacity facts read from the Windows system drive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiskSpaceInfo {
    /// Drive root such as `C:\`.
    pub root: String,
    /// Total volume capacity in bytes.
    pub total_bytes: u64,
    /// Space available to the current caller in bytes.
    pub available_bytes: u64,
}

/// Injectable read-only disk-capacity source.
pub trait DiskSpaceProbe: Send + Sync {
    fn read_system_disk(&self) -> Result<DiskSpaceInfo, SystemProbeError>;
}

/// Reads the system drive through `GetDiskFreeSpaceExW`.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemDiskProbe;

impl DiskSpaceProbe for SystemDiskProbe {
    fn read_system_disk(&self) -> Result<DiskSpaceInfo, SystemProbeError> {
        let root = system_drive_root()?;
        let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
        let mut available_bytes = 0u64;
        let mut total_bytes = 0u64;
        let mut total_free_bytes = 0u64;
        let succeeded = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut available_bytes,
                &mut total_bytes,
                &mut total_free_bytes,
            )
        };
        if succeeded == 0 {
            return Err(SystemProbeError::Windows(unsafe { GetLastError() }));
        }
        Ok(DiskSpaceInfo {
            root,
            total_bytes,
            available_bytes,
        })
    }
}

fn system_drive_root() -> Result<String, SystemProbeError> {
    let mut buffer = vec![0u16; 1_024];
    let length = unsafe { GetSystemWindowsDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if length == 0 {
        return Err(SystemProbeError::Windows(unsafe { GetLastError() }));
    }
    let length = length as usize;
    if length >= buffer.len() {
        return Err(SystemProbeError::InvalidData("windows_directory_too_long"));
    }
    let directory = String::from_utf16(&buffer[..length])
        .map_err(|_| SystemProbeError::InvalidData("windows_directory_invalid_utf16"))?;
    let candidate = directory.strip_prefix(r"\\?\").unwrap_or(&directory);
    let bytes = candidate.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return Ok(format!("{}:\\", (bytes[0] as char).to_ascii_uppercase()));
    }
    Err(SystemProbeError::InvalidData("windows_drive_root"))
}

/// Checks free space on the Windows system drive without scanning files.
pub struct DiskSpaceChecker {
    probe: Arc<dyn DiskSpaceProbe>,
}

impl DiskSpaceChecker {
    pub fn new() -> Self {
        Self {
            probe: Arc::new(SystemDiskProbe),
        }
    }

    pub fn with_probe<P: DiskSpaceProbe + 'static>(probe: P) -> Self {
        Self::from_shared_probe(Arc::new(probe))
    }

    pub fn from_shared_probe(probe: Arc<dyn DiskSpaceProbe>) -> Self {
        Self { probe }
    }

    fn base_result() -> DiagnosticResult {
        let mut result = new_result(ID, NAME, WEIGHT);
        result.check_method =
            "只读调用 Windows API 确定系统盘根目录，并用 GetDiskFreeSpaceExW 查询总容量与当前可用字节数；不枚举、不扫描用户文件。"
                .to_owned();
        result.explanation = DISK_EXPLANATION.to_owned();
        result.official_url = Some(
            "https://learn.microsoft.com/windows/win32/api/fileapi/nf-fileapi-getdiskfreespaceexw"
                .to_owned(),
        );
        result.faq = vec![
            faq(
                "为什么显示的是 GiB，而不是包装标注的 GB？",
                "Windows 磁盘容量常按 1024 进制显示；1 GiB = 1,073,741,824 字节。VibeCheck 使用 GiB 以避免与十进制 GB 混淆。",
            ),
            faq(
                "显示值为什么向下保留两位小数？",
                "向下截断可以避免“比阈值少 1 字节”的容量被四舍五入显示为达标值。精确字节数仍保存在结果详情和结构化字段中。",
            ),
            faq(
                "VibeCheck 会帮我清理系统盘吗？",
                "不会。本项只读查询容量，不扫描目录内容，不删除、不移动、不修改任何文件。",
            ),
        ];
        result
    }

    fn failed_invalid_data(
        mut result: DiagnosticResult,
        error: Option<&SystemProbeError>,
    ) -> DiagnosticResult {
        result.status = DiagnosticStatus::Failed;
        result.summary = "系统盘容量数据无效，无法判断可用空间是否充足。".to_owned();
        result.details = Some(
            "未能获得合理的系统盘容量数据（总容量为 0、可用量大于总容量，或卷根无效），因此没有给出空间阈值结论。\n只读说明：未修改磁盘或文件。"
                .to_owned(),
        );
        if let Some(error) = error {
            insert_probe_error_metadata(&mut result, error);
        } else {
            result
                .metadata
                .insert("error_type".to_owned(), "invalid_data".to_owned());
        }
        result.issues.push(issue(
            "disk.invalid_data",
            "系统盘容量数据无效",
            "读取到的总容量或可用容量不合理，无法据此判断剩余空间。",
            IssueSeverity::High,
            Some("请稍后重试并检查系统盘/卷状态；VibeCheck 不会修改磁盘。"),
        ));
        result
    }

    fn failed_read(mut result: DiagnosticResult, error: &SystemProbeError) -> DiagnosticResult {
        if matches!(error, SystemProbeError::InvalidData(_)) {
            return Self::failed_invalid_data(result, Some(error));
        }
        result.status = DiagnosticStatus::Failed;
        result.summary = "无法读取系统盘空间，暂时无法判断剩余容量。".to_owned();
        let detail = match error {
            SystemProbeError::Windows(code) => format!("Windows API 错误码 {code}"),
            SystemProbeError::InvalidData(_) => "读取到的数据无效".to_owned(),
        };
        result.details = Some(format!(
            "读取系统盘容量失败（错误类型：{}；{detail}），因此未给出空间阈值结论。\n只读说明：未修改磁盘或文件。",
            error.kind()
        ));
        insert_probe_error_metadata(&mut result, error);
        result.issues.push(issue(
            "disk.read_failed",
            "无法读取系统盘空间",
            format!("只读查询系统盘容量失败（{detail}）。"),
            IssueSeverity::High,
            Some("请确认系统盘可访问后重试；VibeCheck 不会修改磁盘或清理文件。"),
        ));
        result
    }
}

impl Default for DiskSpaceChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticChecker for DiskSpaceChecker {
    fn id(&self) -> &str {
        ID
    }

    fn name(&self) -> &str {
        NAME
    }

    fn category(&self) -> vibecheck_core::DiagnosticCategory {
        vibecheck_core::DiagnosticCategory::System
    }

    fn check(&self, cancel: &CancellationToken) -> DiagnosticResult {
        let mut result = Self::base_result();
        if cancel.is_cancelled() {
            return cancelled_result(result);
        }
        let info = match self.probe.read_system_disk() {
            Ok(info) => info,
            Err(error) => {
                if cancel.is_cancelled() {
                    return cancelled_result(result);
                }
                return Self::failed_read(result, &error);
            }
        };
        if cancel.is_cancelled() {
            return cancelled_result(result);
        }
        if info.root.trim().is_empty()
            || info.total_bytes == 0
            || info.available_bytes > info.total_bytes
        {
            return Self::failed_invalid_data(result, None);
        }

        let available_gib = format_gib(info.available_bytes);
        let total_gib = format_gib(info.total_bytes);
        let root = info.root.trim();
        result
            .metadata
            .insert("drive_root".to_owned(), info.root.trim().to_owned());
        result.metadata.insert(
            "available_bytes".to_owned(),
            info.available_bytes.to_string(),
        );
        result
            .metadata
            .insert("total_bytes".to_owned(), info.total_bytes.to_string());
        result
            .metadata
            .insert("available_gib".to_owned(), available_gib.clone());
        result
            .metadata
            .insert("total_gib".to_owned(), total_gib.clone());
        result.metadata.insert(
            "pass_threshold_bytes".to_owned(),
            DISK_PASS_THRESHOLD_BYTES.to_string(),
        );
        result.metadata.insert(
            "warning_threshold_bytes".to_owned(),
            DISK_WARNING_THRESHOLD_BYTES.to_string(),
        );
        result.details = Some(format!(
            "系统盘：{root}\n可用空间：{available_gib} GiB（{} 字节）\n总容量：{total_gib} GiB（{} 字节）\n阈值：可用空间 ≥ 10.00 GiB 为通过；≥ 2.00 GiB 且 < 10.00 GiB 为警告；< 2.00 GiB 为失败。\n显示规则：GiB 数值向下截断保留两位小数（1 GiB = {GIB} 字节），避免边界值被四舍五入成更高档位。\n只读说明：仅查询容量，不扫描文件、不执行清理。",
            info.available_bytes, info.total_bytes
        ));

        if info.available_bytes >= DISK_PASS_THRESHOLD_BYTES {
            result.status = DiagnosticStatus::Passed;
            result.summary = format!(
                "系统盘 {root} 可用空间充足：剩余 {available_gib} GiB，总容量 {total_gib} GiB（通过阈值：≥ 10.00 GiB）。"
            );
        } else if info.available_bytes >= DISK_WARNING_THRESHOLD_BYTES {
            result.status = DiagnosticStatus::Warning;
            result.summary = format!(
                "系统盘 {root} 可用空间偏低：剩余 {available_gib} GiB，总容量 {total_gib} GiB；低于 10.00 GiB 建议阈值，但仍不低于 2.00 GiB 的严重不足阈值。"
            );
            result.issues.push(issue(
                "disk.space_low",
                "系统盘可用空间偏低",
                format!(
                    "系统盘 {root} 可用空间为 {available_gib} GiB，低于 10.00 GiB 的建议阈值（总容量 {total_gib} GiB）。"
                ),
                IssueSeverity::Medium,
                Some(DISK_RECOMMENDATION),
            ));
        } else {
            result.status = DiagnosticStatus::Failed;
            result.summary = format!(
                "系统盘 {root} 可用空间严重不足：剩余 {available_gib} GiB，总容量 {total_gib} GiB；低于 2.00 GiB 严重不足阈值。"
            );
            result.issues.push(issue(
                "disk.space_critical",
                "系统盘可用空间严重不足",
                format!(
                    "系统盘 {root} 仅剩 {available_gib} GiB，低于 2.00 GiB 的安全阈值（总容量 {total_gib} GiB），可能影响 Windows 更新、编译和日志写入。"
                ),
                IssueSeverity::High,
                Some(DISK_RECOMMENDATION),
            ));
        }
        result
    }
}

/// Formats bytes as GiB truncated (never rounded up) to two decimals.
pub fn format_gib(bytes: u64) -> String {
    let whole = bytes / GIB;
    let remainder = bytes % GIB;
    let hundredths = ((remainder as u128) * 100 / (GIB as u128)) as u64;
    format!("{whole}.{hundredths:02}")
}
