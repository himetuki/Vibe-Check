//! Read-only Windows version and build detection from the registry.

use std::mem::size_of;
use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticChecker, DiagnosticResult, DiagnosticStatus, IssueSeverity,
};
use windows_sys::Win32::Foundation::ERROR_SUCCESS;
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_ROUTINE_FLAGS, RRF_NOEXPAND, RRF_RT_REG_DWORD, RRF_RT_REG_EXPAND_SZ,
    RRF_RT_REG_SZ, RRF_SUBKEY_WOW6464KEY, RegGetValueW,
};

use crate::system::common::{
    SystemProbeError, cancelled_result, faq, insert_probe_error_metadata, issue, new_result,
};

pub const ID: &str = "system.windows";
pub const NAME: &str = "Windows 版本";
pub const WEIGHT: f64 = 2.0;

const CURRENT_VERSION_KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";
const WINDOWS_11_MIN_BUILD: u32 = 22_000;
const WINDOWS_10_MIN_BUILD: u32 = 10_240;
const MAX_REGISTRY_VALUE_BYTES: usize = 64 * 1024;

const STRING_FLAGS: REG_ROUTINE_FLAGS =
    RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_SUBKEY_WOW6464KEY | RRF_NOEXPAND;
const DWORD_FLAGS: REG_ROUTINE_FLAGS = RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY;

/// Normalized facts read from the Windows `CurrentVersion` registry key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowsVersionInfo {
    /// Product name as stored by Windows (may still say Windows 10 on Windows 11).
    pub product_name: String,
    /// Feature update display version, for example `24H2`.
    pub display_version: Option<String>,
    /// Build number, for example `26100`.
    pub build: u32,
    /// Update Build Revision appended to the build, when present.
    pub update_build_revision: Option<u32>,
}

/// Injectable read-only source of Windows version facts.
pub trait WindowsVersionProbe: Send + Sync {
    fn read_windows_version(&self) -> Result<WindowsVersionInfo, SystemProbeError>;
}

/// Reads only version-related values from the 64-bit registry view.
#[derive(Clone, Copy, Debug, Default)]
pub struct RegistryWindowsProbe;

impl WindowsVersionProbe for RegistryWindowsProbe {
    fn read_windows_version(&self) -> Result<WindowsVersionInfo, SystemProbeError> {
        read_registry_version_info()
    }
}

impl RegistryWindowsProbe {
    /// Shows the corrected product generation for a raw registry snapshot.
    ///
    /// Kept on the probe for callers that want to verify the correction rule
    /// without touching the registry.
    pub fn normalized_product_name(product_name: &str, build: u32) -> (String, bool) {
        let trimmed = product_name.trim();
        let lower = trimmed.to_ascii_lowercase();
        let is_server = lower.contains("server") || trimmed.contains("服务器");
        if build >= WINDOWS_11_MIN_BUILD && !is_server {
            const LEGACY_PREFIX: &str = "Windows 10";
            if trimmed
                .get(..LEGACY_PREFIX.len())
                .is_some_and(|prefix| prefix.eq_ignore_ascii_case(LEGACY_PREFIX))
            {
                let suffix = &trimmed[LEGACY_PREFIX.len()..];
                return (format!("Windows 11{suffix}"), true);
            }
        }
        (trimmed.to_owned(), false)
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn query_string(value_name: &str) -> Result<String, SystemProbeError> {
    let key = wide(CURRENT_VERSION_KEY);
    let value = wide(value_name);
    let mut value_type = 0u32;
    let mut byte_count = 0u32;
    // A NULL data pointer asks RegGetValueW for the required byte count.
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            STRING_FLAGS,
            &mut value_type,
            std::ptr::null_mut(),
            &mut byte_count,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(SystemProbeError::Windows(status));
    }
    if byte_count as usize > MAX_REGISTRY_VALUE_BYTES {
        return Err(SystemProbeError::InvalidData("registry_value_too_large"));
    }
    if byte_count == 0 {
        return Ok(String::new());
    }
    if byte_count % 2 != 0 {
        return Err(SystemProbeError::InvalidData(
            "registry_value_invalid_encoding",
        ));
    }

    let mut buffer = vec![0u16; (byte_count as usize).div_ceil(2) + 1];
    let mut written = (buffer.len() * size_of::<u16>()) as u32;
    let mut actual_type = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            STRING_FLAGS,
            &mut actual_type,
            buffer.as_mut_ptr().cast(),
            &mut written,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(SystemProbeError::Windows(status));
    }
    let bytes_written = written as usize;
    if bytes_written > buffer.len() * size_of::<u16>() || bytes_written % 2 != 0 {
        return Err(SystemProbeError::InvalidData(
            "registry_value_invalid_encoding",
        ));
    }
    let units = &buffer[..bytes_written / size_of::<u16>()];
    let end = units
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(units.len());
    String::from_utf16(&units[..end])
        .map_err(|_| SystemProbeError::InvalidData("registry_value_invalid_utf16"))
}

fn query_dword(value_name: &str) -> Result<Option<u32>, SystemProbeError> {
    let key = wide(CURRENT_VERSION_KEY);
    let value = wide(value_name);
    let mut data = 0u32;
    let mut size = size_of::<u32>() as u32;
    let mut value_type = 0u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            value.as_ptr(),
            DWORD_FLAGS,
            &mut value_type,
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    if status == ERROR_SUCCESS {
        if size as usize != size_of::<u32>() {
            return Err(SystemProbeError::InvalidData("registry_dword_invalid_size"));
        }
        return Ok(Some(data));
    }
    // Optional value: a missing or differently typed UBR is simply unreported.
    Ok(None)
}

fn parse_build(text: &str) -> Option<u32> {
    let trimmed = text.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u32>().ok().filter(|build| *build > 0)
}

fn read_build() -> Result<u32, SystemProbeError> {
    let mut last_error = SystemProbeError::InvalidData("invalid_build");
    for value_name in ["CurrentBuildNumber", "CurrentBuild"] {
        match query_string(value_name) {
            Ok(text) => {
                if let Some(build) = parse_build(&text) {
                    return Ok(build);
                }
            }
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

fn read_registry_version_info() -> Result<WindowsVersionInfo, SystemProbeError> {
    let product_name = query_string("ProductName")?;
    let product_name = product_name.trim();
    if product_name.is_empty() {
        return Err(SystemProbeError::InvalidData("missing_product_name"));
    }

    let display_version = query_string("DisplayVersion")
        .ok()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            query_string("ReleaseId")
                .ok()
                .filter(|value| !value.trim().is_empty())
        })
        .map(|value| value.trim().to_owned());
    let build = read_build()?;
    let update_build_revision = query_dword("UBR").ok().flatten();

    Ok(WindowsVersionInfo {
        product_name: product_name.to_owned(),
        display_version,
        build,
        update_build_revision,
    })
}

/// Checks Windows product generation, feature version, and build number.
pub struct WindowsVersionChecker {
    probe: Arc<dyn WindowsVersionProbe>,
}

impl WindowsVersionChecker {
    pub fn new() -> Self {
        Self {
            probe: Arc::new(RegistryWindowsProbe),
        }
    }

    pub fn with_probe<P: WindowsVersionProbe + 'static>(probe: P) -> Self {
        Self::from_shared_probe(Arc::new(probe))
    }

    pub fn from_shared_probe(probe: Arc<dyn WindowsVersionProbe>) -> Self {
        Self { probe }
    }

    fn base_result() -> DiagnosticResult {
        let mut result = new_result(ID, NAME, WEIGHT);
        result.check_method =
            "只读查询 Windows 注册表 CurrentVersion 中的 ProductName、DisplayVersion/ReleaseId、Build 与 UBR，并按 Build 号校正 Windows 11 代际。"
                .to_owned();
        result.explanation = "Windows 版本与内部 Build 决定了系统可用的运行库、终端和开发工具兼容性。部分 Windows 11 注册表仍保留“Windows 10”旧产品名，因此 VibeCheck 会按 Build 号（≥ 22000）识别 Windows 11。本项只读取版本信息，不更新或修改系统。"
            .to_owned();
        result.official_url = Some(
            "https://learn.microsoft.com/windows/release-health/windows11-release-information"
                .to_owned(),
        );
        result.faq = vec![
            faq(
                "为什么注册表写着 Windows 10，VibeCheck 却显示 Windows 11？",
                "Windows 11 的 Build 号从 22000 起，部分系统注册表 ProductName 仍保留 Windows 10 旧称。VibeCheck 以 Build 号为准，仅校正显示名称，不修改注册表。",
            ),
            faq(
                "Build 后面的数字是什么？",
                "末尾的小版本号来自 Update Build Revision（UBR），表示累积更新的修订号。例如 Build 26100.6899 中 26100 是内部版本号，6899 是 UBR；缺少 UBR 时只显示主 Build 号。",
            ),
            faq(
                "VibeCheck 会升级我的 Windows 吗？",
                "不会。本项只读版本信息；系统升级与更新需要你在 Windows 设置中自行决定。",
            ),
        ];
        result
    }
}

impl Default for WindowsVersionChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticChecker for WindowsVersionChecker {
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
        let info = match self.probe.read_windows_version() {
            Ok(info) => info,
            Err(error) => {
                if cancel.is_cancelled() {
                    return cancelled_result(result);
                }
                return Self::read_failure(result, &error);
            }
        };
        if cancel.is_cancelled() {
            return cancelled_result(result);
        }
        if info.product_name.trim().is_empty() || info.build == 0 {
            return Self::read_failure(
                result,
                &SystemProbeError::InvalidData("windows_version_info_incomplete"),
            );
        }

        let build = info.build;
        let (product_name, corrected) =
            RegistryWindowsProbe::normalized_product_name(&info.product_name, build);
        let lower_product = product_name.to_ascii_lowercase();
        let is_server = lower_product.contains("server") || product_name.contains("服务器");
        let is_windows_11 = build >= WINDOWS_11_MIN_BUILD && !is_server;
        let generation = if is_server {
            "windows_server"
        } else if build >= WINDOWS_11_MIN_BUILD {
            "windows_11"
        } else if build >= WINDOWS_10_MIN_BUILD {
            "windows_10"
        } else {
            "legacy_windows"
        };
        let full_build = match info.update_build_revision {
            Some(revision) => format!("{build}.{revision}"),
            None => build.to_string(),
        };
        let display_version = info
            .display_version
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        let detected_version = match display_version {
            Some(version) => format!("{product_name} {version}（Build {full_build}）"),
            None => format!("{product_name}（Build {full_build}）"),
        };
        let version_phrase = match display_version {
            Some(version) => format!("版本 {version}"),
            None => "未提供功能更新版本号".to_owned(),
        };
        let generation_label = match generation {
            "windows_11" => "Windows 11（桌面版，Build ≥ 22000）",
            "windows_10" => "Windows 10（桌面版，目标支持平台）",
            "windows_server" => "Windows Server（服务器版）",
            _ => "低于 Windows 10 的旧版 Windows",
        };

        result.detected_version = Some(detected_version);
        result
            .metadata
            .insert("product_name".to_owned(), product_name.clone());
        if let Some(version) = display_version {
            result
                .metadata
                .insert("display_version".to_owned(), version.to_owned());
        }
        result
            .metadata
            .insert("build".to_owned(), build.to_string());
        if let Some(revision) = info.update_build_revision {
            result
                .metadata
                .insert("ubr".to_owned(), revision.to_string());
        }
        result
            .metadata
            .insert("windows_generation".to_owned(), generation.to_owned());
        result
            .metadata
            .insert("windows_11".to_owned(), is_windows_11.to_string());
        result
            .metadata
            .insert("product_name_corrected".to_owned(), corrected.to_string());

        result.details = Some(format!(
            "产品名称：{product_name}\n版本：{}\nBuild：{full_build}\n代际识别：{generation_label}\n产品名校正：{}\n只读说明：版本信息来自系统只读来源，未修改注册表或系统设置。",
            display_version.unwrap_or("未提供"),
            if corrected {
                "注册表保留了旧产品名，已按 Build ≥ 22000 校正为 Windows 11"
            } else {
                "无需校正"
            }
        ));

        if is_server {
            result.status = DiagnosticStatus::Warning;
            result.summary = format!(
                "当前系统为 {product_name}，{version_phrase}，Build {full_build}；检测到 Windows Server 环境，VibeCheck 1.0 主要面向 Windows 10/11 桌面版。"
            );
            result.issues.push(issue(
                "windows.server_edition",
                "当前为 Windows Server",
                "VibeCheck 1.0 主要面向 Windows 10/11 桌面版；服务器版仅提供基础信息检测，部分开发工具兼容性可能不同。",
                IssueSeverity::Low,
                Some("请按服务器实际角色确认开发工具兼容性；VibeCheck 不会修改系统。"),
            ));
        } else if build < WINDOWS_10_MIN_BUILD {
            result.status = DiagnosticStatus::Warning;
            result.summary = format!(
                "当前系统为 {product_name}，{version_phrase}，Build {full_build}；低于 Windows 10 支持范围，可能无法运行现代开发工具。"
            );
            result.issues.push(issue(
                "windows.unsupported_version",
                "Windows 版本不受支持",
                format!("检测到 Build {full_build}，低于 Windows 10 的最低 Build 10240，不在 VibeCheck 1.0 的目标平台范围内。"),
                IssueSeverity::High,
                Some("VibeCheck 1.0 面向 Windows 10/11；建议在受支持的 Windows 版本上运行，VibeCheck 不会自动升级系统。"),
            ));
        } else {
            result.status = DiagnosticStatus::Passed;
            result.summary = format!(
                "当前系统为 {product_name}，{version_phrase}，Build {full_build}；识别为{generation_label}。"
            );
        }
        result
    }
}

impl WindowsVersionChecker {
    fn read_failure(mut result: DiagnosticResult, error: &SystemProbeError) -> DiagnosticResult {
        let invalid = matches!(error, SystemProbeError::InvalidData(_));
        result.status = DiagnosticStatus::Failed;
        let (code, title, message) = match error {
            SystemProbeError::Windows(code) => (
                "windows.read_failed",
                "无法读取 Windows 版本信息",
                format!("只读读取 Windows 版本注册表失败（Windows 错误码 {code}）。"),
            ),
            SystemProbeError::InvalidData(_) => (
                "windows.invalid_data",
                "Windows 版本信息无效",
                "系统返回的 Windows 产品名称、Build 或版本数据缺失或格式无效。".to_owned(),
            ),
        };
        result.summary = if invalid {
            "读取到的 Windows 版本信息无效，无法确认系统版本与 Build。".to_owned()
        } else {
            "无法读取 Windows 版本信息，无法确认系统版本与 Build。".to_owned()
        };
        let error_detail = match error {
            SystemProbeError::Windows(code) => format!("Windows 错误码 {code}"),
            SystemProbeError::InvalidData(_) => "系统返回的数据缺失或格式无效".to_owned(),
        };
        result.details = Some(format!(
            "未能从只读系统来源获得有效的产品名称与内部版本号。\n错误类型：{}\n错误详情：{error_detail}\n只读说明：未修改注册表或系统配置。",
            error.kind()
        ));
        insert_probe_error_metadata(&mut result, error);
        result.issues.push(issue(
            code,
            title,
            message,
            IssueSeverity::High,
            Some("请确认系统注册表可读取且 Windows 组件完整后重试；VibeCheck 不会修改系统。"),
        ));
        result
    }
}
