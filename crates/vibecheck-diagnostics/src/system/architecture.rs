//! Read-only native processor architecture detection.

use std::sync::Arc;

use vibecheck_core::{
    CancellationToken, DiagnosticChecker, DiagnosticResult, DiagnosticStatus, IssueSeverity,
};
use windows_sys::Win32::System::SystemInformation::{
    GetNativeSystemInfo, PROCESSOR_ARCHITECTURE_ALPHA, PROCESSOR_ARCHITECTURE_ALPHA64,
    PROCESSOR_ARCHITECTURE_AMD64, PROCESSOR_ARCHITECTURE_ARM,
    PROCESSOR_ARCHITECTURE_ARM32_ON_WIN64, PROCESSOR_ARCHITECTURE_ARM64,
    PROCESSOR_ARCHITECTURE_IA32_ON_ARM64, PROCESSOR_ARCHITECTURE_IA32_ON_WIN64,
    PROCESSOR_ARCHITECTURE_IA64, PROCESSOR_ARCHITECTURE_INTEL, PROCESSOR_ARCHITECTURE_MIPS,
    PROCESSOR_ARCHITECTURE_MSIL, PROCESSOR_ARCHITECTURE_NEUTRAL, PROCESSOR_ARCHITECTURE_PPC,
    PROCESSOR_ARCHITECTURE_SHX, SYSTEM_INFO,
};

use crate::system::common::{
    SystemProbeError, cancelled_result, faq, insert_probe_error_metadata, issue, new_result,
};

pub const ID: &str = "system.architecture";
pub const NAME: &str = "系统架构";
pub const WEIGHT: f64 = 1.0;

/// Native Windows processor architecture as reported by `GetNativeSystemInfo`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SystemArchitecture {
    X64,
    Arm64,
    X86,
    Arm,
    Ia64,
    /// A known Windows architecture constant outside the supported set.
    Other(u16),
    /// `PROCESSOR_ARCHITECTURE_UNKNOWN` or an unrecognised coding.
    Unknown(u16),
}

impl SystemArchitecture {
    /// Maps a Win32 `PROCESSOR_ARCHITECTURE_*` value without panicking.
    pub fn from_native_code(code: u16) -> Self {
        match code {
            PROCESSOR_ARCHITECTURE_AMD64 => Self::X64,
            PROCESSOR_ARCHITECTURE_ARM64 => Self::Arm64,
            PROCESSOR_ARCHITECTURE_INTEL => Self::X86,
            PROCESSOR_ARCHITECTURE_ARM => Self::Arm,
            PROCESSOR_ARCHITECTURE_IA64 => Self::Ia64,
            PROCESSOR_ARCHITECTURE_MIPS
            | PROCESSOR_ARCHITECTURE_ALPHA
            | PROCESSOR_ARCHITECTURE_PPC
            | PROCESSOR_ARCHITECTURE_SHX
            | PROCESSOR_ARCHITECTURE_ALPHA64
            | PROCESSOR_ARCHITECTURE_MSIL
            | PROCESSOR_ARCHITECTURE_IA32_ON_WIN64
            | PROCESSOR_ARCHITECTURE_NEUTRAL
            | PROCESSOR_ARCHITECTURE_ARM32_ON_WIN64
            | PROCESSOR_ARCHITECTURE_IA32_ON_ARM64 => Self::Other(code),
            _ => Self::Unknown(code),
        }
    }

    /// Stable, identifier-like label used in the detected-version field.
    pub fn label(&self) -> String {
        match self {
            Self::X64 => "x64".to_owned(),
            Self::Arm64 => "ARM64".to_owned(),
            Self::X86 => "x86".to_owned(),
            Self::Arm => "ARM".to_owned(),
            Self::Ia64 => "IA64".to_owned(),
            Self::Other(code) => format!("other-{code}"),
            Self::Unknown(code) => format!("unknown-{code}"),
        }
    }

    fn native_code(&self) -> u16 {
        match self {
            Self::X64 => PROCESSOR_ARCHITECTURE_AMD64,
            Self::Arm64 => PROCESSOR_ARCHITECTURE_ARM64,
            Self::X86 => PROCESSOR_ARCHITECTURE_INTEL,
            Self::Arm => PROCESSOR_ARCHITECTURE_ARM,
            Self::Ia64 => PROCESSOR_ARCHITECTURE_IA64,
            Self::Other(code) | Self::Unknown(code) => *code,
        }
    }
}

/// Injectable read-only architecture source.
pub trait ArchitectureProbe: Send + Sync {
    fn read_architecture(&self) -> Result<SystemArchitecture, SystemProbeError>;
}

/// Reads the native architecture through `GetNativeSystemInfo`.
#[derive(Clone, Copy, Debug, Default)]
pub struct NativeArchitectureProbe;

impl ArchitectureProbe for NativeArchitectureProbe {
    fn read_architecture(&self) -> Result<SystemArchitecture, SystemProbeError> {
        let mut info = SYSTEM_INFO::default();
        // GetNativeSystemInfo returns void and fills SYSTEM_INFO; there is no
        // failure code to inspect. The union read is valid after the call.
        let code = unsafe {
            GetNativeSystemInfo(&mut info);
            info.Anonymous.Anonymous.wProcessorArchitecture
        };
        Ok(SystemArchitecture::from_native_code(code))
    }
}

/// Checks whether the native architecture is a supported 64-bit Windows one.
pub struct ArchitectureChecker {
    probe: Arc<dyn ArchitectureProbe>,
}

impl ArchitectureChecker {
    pub fn new() -> Self {
        Self {
            probe: Arc::new(NativeArchitectureProbe),
        }
    }

    pub fn with_probe<P: ArchitectureProbe + 'static>(probe: P) -> Self {
        Self::from_shared_probe(Arc::new(probe))
    }

    pub fn from_shared_probe(probe: Arc<dyn ArchitectureProbe>) -> Self {
        Self { probe }
    }

    fn base_result() -> DiagnosticResult {
        let mut result = new_result(ID, NAME, WEIGHT);
        result.check_method =
            "只读调用 Windows GetNativeSystemInfo 获取系统原生处理器架构，并与已知架构编码对照。"
                .to_owned();
        result.explanation = "AI 编程工具、编译器和依赖包通常区分 x64 与 ARM64。VibeCheck 读取的是系统原生架构而不是单一进程环境变量，因此不会被 32 位兼容层误导。x64 与 ARM64 视为可用；已知的旧式或 32 位架构会提示兼容风险；无法识别的编码保持 Unknown。"
            .to_owned();
        result.official_url = Some(
            "https://learn.microsoft.com/windows/win32/api/sysinfoapi/nf-sysinfoapi-getnativesysteminfo"
                .to_owned(),
        );
        result.faq = vec![
            faq(
                "x64 和 ARM64 有什么区别？",
                "x64 是常见的 64 位 Intel/AMD 架构；ARM64 是 64 位 ARM 架构，常见于 Windows on Arm 设备。两者都能运行完整桌面应用，但底层二进制和部分开发工具包不同。",
            ),
            faq(
                "为什么 ARM64 显示通过，但某些工具仍无法运行？",
                "本项只判断 Windows 的系统原生架构，不验证每个工具是否提供匹配的二进制。具体工具是否可用、是否需要 ARM64 专版或仿真，会在对应工具的检查项中说明。",
            ),
            faq(
                "x86（32 位）为什么是警告？",
                "许多现代 AI 编程工具和编译器只提供 64 位版本，在 32 位 Windows 上无法完整运行。因此检测到已知的 32 位或其他不受支持架构时给出警告。",
            ),
        ];
        result
    }
}

impl Default for ArchitectureChecker {
    fn default() -> Self {
        Self::new()
    }
}

impl DiagnosticChecker for ArchitectureChecker {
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
        let architecture = match self.probe.read_architecture() {
            Ok(architecture) => architecture,
            Err(error) => {
                if cancel.is_cancelled() {
                    return cancelled_result(result);
                }
                return Self::unknown_read_failure(result, &error);
            }
        };
        if cancel.is_cancelled() {
            return cancelled_result(result);
        }

        let label = architecture.label();
        result.detected_version = Some(label.clone());
        result
            .metadata
            .insert("architecture".to_owned(), label.clone());
        result.metadata.insert(
            "architecture_code".to_owned(),
            architecture.native_code().to_string(),
        );

        match architecture {
            SystemArchitecture::X64 => {
                result.status = DiagnosticStatus::Passed;
                result.summary =
                    "当前系统为 64 位 x64 架构，符合主流 AI 编程工具的运行要求。".to_owned();
                result.details = Some(
                    "系统原生架构：x64（64 位 x86）\n支持判断：64 位主流架构，正常通过。\n只读说明：未修改系统配置，也未运行任何工具。"
                        .to_owned(),
                );
                result
                    .metadata
                    .insert("supported".to_owned(), "true".to_owned());
            }
            SystemArchitecture::Arm64 => {
                result.status = DiagnosticStatus::Passed;
                result.summary =
                    "当前系统为 64 位 ARM64 架构；系统可运行，部分工具需要 ARM64 版本或 x64 仿真。"
                        .to_owned();
                result.details = Some(
                    "系统原生架构：ARM64（64 位 ARM）\n支持判断：受支持的 64 位架构，正常通过。\n兼容性说明：具体开发工具是否提供 ARM64 版本，由各自检查项继续确认；VibeCheck 不会安装或切换仿真组件。"
                        .to_owned(),
                );
                result
                    .metadata
                    .insert("supported".to_owned(), "true".to_owned());
            }
            SystemArchitecture::X86 => {
                Self::mark_known_unsupported(
                    &mut result,
                    "x86（32 位 x86）",
                    "当前系统为 32 位 x86 架构，不在 VibeCheck 1.0 的 64 位系统支持范围内。",
                );
            }
            SystemArchitecture::Arm => {
                Self::mark_known_unsupported(
                    &mut result,
                    "ARM（32 位 ARM）",
                    "当前系统为 32 位 ARM 架构，不在 VibeCheck 1.0 的 64 位系统支持范围内。",
                );
            }
            SystemArchitecture::Ia64 => {
                Self::mark_known_unsupported(
                    &mut result,
                    "IA64（Itanium）",
                    "当前系统为 IA64 架构，不受 VibeCheck 1.0 与主流开发工具支持。",
                );
            }
            SystemArchitecture::Other(code) => {
                Self::mark_known_unsupported(
                    &mut result,
                    &format!("已知但不受支持的架构编码 {code}"),
                    "检测到已知但不受支持的 Windows 处理器架构，无法满足现代 AI 编程工具的 64 位要求。",
                );
            }
            SystemArchitecture::Unknown(code) => {
                result.status = DiagnosticStatus::Unknown;
                result.summary = format!(
                    "无法识别系统原生架构（编码 {code}），不能确认当前设备是否兼容开发工具。"
                );
                result.details = Some(format!(
                    "系统原生架构编码：{code}\n支持判断：未知，未按不受支持架构处理，也未误报为未找到。\n建议：在 Windows 系统信息中核对处理器架构后重试。"
                ));
                result
                    .metadata
                    .insert("supported".to_owned(), "unknown".to_owned());
                result.issues.push(issue(
                    "architecture.unknown",
                    "无法识别系统架构",
                    format!("Windows 返回了无法识别的处理器架构编码 {code}，因此无法确认兼容性。"),
                    IssueSeverity::Medium,
                    Some("请在 Windows 系统信息中核对处理器架构后重试；VibeCheck 不会运行额外探测脚本。"),
                ));
            }
        }
        result
    }
}

impl ArchitectureChecker {
    fn mark_known_unsupported(result: &mut DiagnosticResult, description: &str, summary: &str) {
        result.status = DiagnosticStatus::Warning;
        result.summary = summary.to_owned();
        result.details = Some(format!(
            "系统原生架构：{description}\n支持判断：已知但不在 64 位 x64 / ARM64 支持范围内。\n兼容性说明：许多现代开发工具没有对应版本，可能无法安装或运行。"
        ));
        result
            .metadata
            .insert("supported".to_owned(), "false".to_owned());
        result.issues.push(issue(
            "architecture.unsupported",
            "系统架构不受支持",
            format!(
                "当前检测到的架构为 {description}，不在 VibeCheck 1.0 支持的 64 位架构范围内。"
            ),
            IssueSeverity::High,
            Some("请使用 64 位 x64 或 ARM64 的 Windows 系统；VibeCheck 不会修改系统架构。"),
        ));
    }

    fn unknown_read_failure(
        mut result: DiagnosticResult,
        error: &SystemProbeError,
    ) -> DiagnosticResult {
        result.status = DiagnosticStatus::Unknown;
        result.summary = "读取系统架构失败，无法确认当前设备是否兼容。".to_owned();
        let (kind, detail) = match error {
            SystemProbeError::Windows(code) => {
                ("windows_api", format!("Windows API 错误码 {code}"))
            }
            SystemProbeError::InvalidData(_) => ("invalid_data", "读取到的数据无效".to_owned()),
        };
        result.details = Some(format!(
            "未能读取系统原生架构（错误类型：{kind}；{detail}），因此未给出架构结论。"
        ));
        insert_probe_error_metadata(&mut result, error);
        result
            .metadata
            .insert("supported".to_owned(), "unknown".to_owned());
        result.issues.push(issue(
            "architecture.read_failed",
            "无法读取系统架构",
            "读取系统原生处理器架构时发生错误，无法判断是否属于受支持架构。",
            IssueSeverity::Medium,
            Some("请稍后重试，或在 Windows 系统信息中核对处理器架构；VibeCheck 不会运行额外探测脚本。"),
        ));
        result
    }
}
