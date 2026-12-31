//! Static, reviewable metadata for built-in AI coding tool checks.

use vibecheck_core::DiagnosticGroup;

/// One required built-in AI coding CLI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodingCliTool {
    Codex,
    ClaudeCode,
    GeminiCli,
    OpenCode,
}

impl CodingCliTool {
    /// All four required CLI checkers in stable display/registration order.
    pub const ALL: [Self; 4] = [
        Self::Codex,
        Self::ClaudeCode,
        Self::GeminiCli,
        Self::OpenCode,
    ];

    fn index(self) -> usize {
        match self {
            Self::Codex => 0,
            Self::ClaudeCode => 1,
            Self::GeminiCli => 2,
            Self::OpenCode => 3,
        }
    }

    /// Stable result identifier, such as `tool.codex`.
    pub fn id(self) -> &'static str {
        self.spec().id
    }

    /// Human-readable product name.
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    /// Bare command resolved through the read-only PATH resolver.
    pub fn command(self) -> &'static str {
        self.spec().command
    }

    /// Required scoring weight: 8, 8, 7, 7 (total 30).
    pub fn weight(self) -> f64 {
        self.spec().weight
    }

    /// Required CLI checks are never optional.
    pub fn is_optional(self) -> bool {
        false
    }

    /// Presentation group for every built-in coding tool check.
    pub fn group(self) -> DiagnosticGroup {
        DiagnosticGroup::CodingTools
    }

    pub(crate) fn spec(self) -> &'static CliSpec {
        &CLI_SPECS[self.index()]
    }
}

/// One optional built-in AI coding GUI.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CodingGuiTool {
    Trae,
    ZCode,
}

impl CodingGuiTool {
    /// Both optional GUI checkers in stable display/registration order.
    pub const ALL: [Self; 2] = [Self::Trae, Self::ZCode];

    fn index(self) -> usize {
        match self {
            Self::Trae => 0,
            Self::ZCode => 1,
        }
    }

    /// Stable result identifier, such as `tool.trae`.
    pub fn id(self) -> &'static str {
        self.spec().id
    }

    /// Human-readable product name.
    pub fn name(self) -> &'static str {
        self.spec().name
    }

    /// Optional GUI checks never affect scoring.
    pub fn weight(self) -> f64 {
        0.0
    }

    /// GUI checks are optional.
    pub fn is_optional(self) -> bool {
        true
    }

    /// Presentation group for every built-in coding tool check.
    pub fn group(self) -> DiagnosticGroup {
        DiagnosticGroup::CodingTools
    }

    pub(crate) fn spec(self) -> &'static GuiSpec {
        &GUI_SPECS[self.index()]
    }
}

pub(crate) struct CliSpec {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) command: &'static str,
    pub(crate) weight: f64,
    pub(crate) official_url: &'static str,
    pub(crate) explanation: &'static str,
    pub(crate) check_method: &'static str,
    pub(crate) faq: &'static [(&'static str, &'static str)],
    pub(crate) install_advice: &'static str,
    pub(crate) verify_advice: &'static str,
}

pub(crate) struct GuiSpec {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) official_url: &'static str,
    pub(crate) explanation: &'static str,
    pub(crate) check_method: &'static str,
    pub(crate) faq: &'static [(&'static str, &'static str)],
    pub(crate) install_advice: &'static str,
    pub(crate) verify_advice: &'static str,
    /// Finite, non-recursive candidates rooted at a host environment variable.
    pub(crate) fixed_locations: &'static [GuiLocationSpec],
    /// Exact App Paths executable names to query read-only.
    pub(crate) app_path_executables: &'static [&'static str],
}

pub(crate) struct GuiLocationSpec {
    pub(crate) variable: &'static str,
    pub(crate) parts: &'static [&'static str],
    pub(crate) source: &'static str,
}

static CLI_SPECS: [CliSpec; 4] = [
    CliSpec {
        id: "tool.codex",
        name: "Codex CLI",
        command: "codex",
        weight: 8.0,
        official_url: "https://github.com/openai/codex",
        explanation: "Codex CLI 是 OpenAI 提供的终端编码代理，可在命令行中协助阅读代码、修改文件和执行开发任务。VibeCheck 只检查 `codex` 命令的入口与版本，不验证账号、模型配置、网络连接或具体项目可用性。",
        check_method: "静态解析 PATH 中的 `codex` 入口，仅对第一个命中的可执行文件通过安全进程运行器执行固定只读参数 `codex --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；不进入交互模式，不执行编码任务，也不检查图形界面。",
        faq: &[
            (
                "检查结果是“未发现 CLI”，说明电脑没有安装 Codex 吗？",
                "只表示 VibeCheck 当前读取的 PATH 中没有解析到 `codex` 可执行入口。可能尚未安装，也可能安装目录没有加入 PATH；图形界面或其它工具的发现结果不会改变这一项。",
            ),
            (
                "为什么找到了入口却显示“已找到但无法验证”？",
                "VibeCheck 已找到 `codex` 入口，但 `codex --version` 超时、以非零退出码结束、没有输出、输出不是可识别的版本格式，或进程未能启动。入口路径会保留在结果中；请手动运行 `codex --version` 排查，不要直接认定未安装。",
            ),
            (
                "版本检查会启动 Codex 交互会话或读取我的账号、项目吗？",
                "不会主动进入交互模式，也不读取账号、配置或项目文件。检查只通过安全进程运行器执行固定参数 `codex --version`；结果只保留解析出的版本号，不保存原始输出。",
            ),
        ],
        install_advice: "请参考 Codex CLI 官方仓库的安装说明安装，并确认 `codex` 命令所在目录位于当前 PATH 中；完成后重新打开终端和 VibeCheck 再检查。VibeCheck 不会自动安装、修改 PATH 或执行登录。",
        verify_advice: "请在终端手动运行 `codex --version`，确认能快速输出可识别的版本号；若有超时、报错或异常输出，请检查入口是否完整、是否被安全软件拦截，以及解析到的文件是否确为 Codex CLI。请不要仅凭这一结果重新安装。",
    },
    CliSpec {
        id: "tool.claude-code",
        name: "Claude Code",
        command: "claude",
        weight: 8.0,
        official_url: "https://docs.claude.com/en/docs/claude-code/overview",
        explanation: "Claude Code 是 Anthropic 提供的终端编码工具，可通过 `claude` 命令在命令行中协助完成软件工程任务。VibeCheck 只验证 `claude` 入口能否响应版本参数，不验证登录、订阅、模型或项目配置。",
        check_method: "静态解析 PATH 中的 `claude` 入口，仅对第一个命中的可执行文件通过安全进程运行器执行固定只读参数 `claude --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；不进入交互模式，不执行编码任务，也不检查图形界面。",
        faq: &[
            (
                "找到了 Claude 的图形界面，为什么 CLI 仍显示未发现？",
                "VibeCheck 将 CLI 与 GUI 分开检测；图形界面存在不能证明 `claude` 命令在 PATH 中可用。本项只解析 `claude` 命令并执行 `claude --version`，不会被其它工具的检查结果替代。",
            ),
            (
                "为什么显示“已找到但无法验证”？",
                "已经找到 `claude` 入口，但版本命令超时、以非零退出码结束、没有输出、输出无法识别或未能启动。这不能说明 Claude Code 没安装；请手动运行 `claude --version`，检查入口是否完整以及是否被安全软件拦截。",
            ),
            (
                "只会运行 `claude --version` 吗？会读取 API Key 或打开会话吗？",
                "这是本项唯一的进程参数；不进入交互会话，不读取凭据或项目文件。结果只保留解析出的版本号，不保存原始标准输出或标准错误。",
            ),
        ],
        install_advice: "请参考 Claude Code 官方文档完成安装，并确认 `claude` 命令所在目录已加入 PATH；完成后重新打开终端和 VibeCheck 再检查。VibeCheck 不会自动安装、登录账号或修改 PATH。",
        verify_advice: "请在终端手动运行 `claude --version`，确认能快速输出可识别的版本号；若有超时、报错或异常输出，请检查入口是否完整、是否被安全软件拦截，以及解析到的文件是否确为 Claude Code CLI。请不要仅凭这一结果重新安装。",
    },
    CliSpec {
        id: "tool.gemini-cli",
        name: "Gemini CLI",
        command: "gemini",
        weight: 7.0,
        official_url: "https://github.com/google-gemini/gemini-cli",
        explanation: "Gemini CLI 是 Google 提供的开源终端 AI 代理，可用 `gemini` 命令在命令行中协助编码。VibeCheck 只检查 `gemini` 入口与版本，不验证 Google 账号、模型配额、网络或扩展配置。",
        check_method: "静态解析 PATH 中的 `gemini` 入口，仅对第一个命中的可执行文件通过安全进程运行器执行固定只读参数 `gemini --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；不进入交互模式，不执行编码任务，也不检查图形界面。",
        faq: &[
            (
                "检查结果是“未发现 CLI”，说明没有安装 Gemini CLI 吗？",
                "只表示 VibeCheck 当前读取的 PATH 中没有解析到 `gemini` 可执行入口。可能尚未安装，也可能安装目录没有加入 PATH；请从官方仓库确认安装方式后，重新打开终端和 VibeCheck 再检查。",
            ),
            (
                "为什么 Gemini CLI 显示“已找到但无法验证”？",
                "已经找到 `gemini` 入口，但版本命令超时、返回非零退出码、无输出、输出无法识别或未能启动。入口路径会保留；请手动运行 `gemini --version` 排查，不要直接重装。",
            ),
            (
                "检测会启动 Gemini 交互会话、登录账号或读取项目吗？",
                "本项只通过安全进程运行器执行固定参数 `gemini --version`，不传入提示词或项目参数，不进入交互模式，也不读取账号或项目文件。VibeCheck 自身不发起网络请求；结果只保留版本号，不保存原始输出。",
            ),
        ],
        install_advice: "请参考 Gemini CLI 官方仓库的安装说明安装，并确认 `gemini` 命令所在目录位于当前 PATH 中；完成后重新打开终端和 VibeCheck 再检查。VibeCheck 不会自动安装、修改 PATH 或执行登录。",
        verify_advice: "请在终端手动运行 `gemini --version`，确认能快速输出可识别的版本号；若有超时、报错或异常输出，请检查入口是否完整、是否被安全软件拦截，以及解析到的文件是否确为 Gemini CLI。请不要仅凭这一结果重新安装。",
    },
    CliSpec {
        id: "tool.opencode",
        name: "OpenCode",
        command: "opencode",
        weight: 7.0,
        official_url: "https://opencode.ai/docs/",
        explanation: "OpenCode 是开源的终端 AI 编码代理，可通过 `opencode` 命令在终端中协助开发。VibeCheck 只检查 `opencode` 入口与版本，不验证模型提供商、账号密钥或项目配置。",
        check_method: "静态解析 PATH 中的 `opencode` 入口，仅对第一个命中的可执行文件通过安全进程运行器执行固定只读参数 `opencode --version`。超时 8000 毫秒，标准输出与标准错误各最多保留 4096 个字符；不进入交互模式，不执行编码任务，也不检查图形界面。",
        faq: &[
            (
                "检查结果是“未发现 CLI”，说明 OpenCode 没安装吗？",
                "只表示当前 PATH 中没有解析到 `opencode` 可执行入口。可能尚未安装，也可能安装目录没有加入 PATH；VibeCheck 不会扫描整个磁盘来寻找它，也不会用其它工具的结果替代这一项。",
            ),
            (
                "为什么 OpenCode 显示“已找到但无法验证”？",
                "已经找到 `opencode` 入口，但版本命令超时、以非零退出码结束、没有输出、输出不是可识别的版本格式或未能启动。入口路径会保留；请手动运行 `opencode --version` 排查，不要直接认定未安装。",
            ),
            (
                "检测会启动 OpenCode 会话或读取模型密钥吗？",
                "不会主动进入交互模式，也不读取模型提供商配置、API Key 或项目文件。检查只通过安全进程运行器执行固定参数 `opencode --version`；结果只保留版本号，不保存原始输出。",
            ),
        ],
        install_advice: "请参考 OpenCode 官方文档的安装说明安装，并确认 `opencode` 命令所在目录位于当前 PATH 中；完成后重新打开终端和 VibeCheck 再检查。VibeCheck 不会自动安装、修改 PATH 或配置模型。",
        verify_advice: "请在终端手动运行 `opencode --version`，确认能快速输出可识别的版本号；若有超时、报错或异常输出，请检查入口是否完整、是否被安全软件拦截，以及解析到的文件是否确为 OpenCode。请不要仅凭这一结果重新安装。",
    },
];

static GUI_SPECS: [GuiSpec; 2] = [
    GuiSpec {
        id: "tool.trae",
        name: "Trae",
        official_url: "https://www.trae.cn/",
        explanation: "Trae 是字节跳动提供的 AI 编程图形界面环境，分为国际版与国内版（Trae CN）。本项是可选 GUI 检查，只确认常见安装位置是否存在程序文件；它不等同于任何 CLI 检查，发现 Trae 不能说明对应命令行工具或其它工具可用。",
        check_method: r#"只读检查有限的固定位置：`%LOCALAPPDATA%\Programs\Trae\Trae.exe`、`%LOCALAPPDATA%\Programs\Trae CN\Trae CN.exe`，以及 `%ProgramFiles%`、`%ProgramFiles(x86)%` 下的同名目录；再查询当前用户和本机 64 位注册表 `App Paths` 中的 `Trae.exe`、`Trae CN.exe`。每个路径只查询文件元数据，不启动程序、不查询版本、不解析快捷方式目标、不递归枚举目录、不扫描磁盘或项目目录。"#,
        faq: &[
            (
                "发现 Trae 图形界面，是否说明 `trae` 命令可以用？",
                "不能。GUI 与 CLI 严格分开；本项只确认某个 Trae 程序文件存在，没有查找、运行或验证任何 Trae 命令行入口。",
            ),
            (
                "为什么 Trae 显示“无法确认”或“未发现”？",
                "候选路径存在但不是普通文件、无权读取元数据、App Paths 记录失效或注册表读取失败时，状态为 Unknown（无法确认）；所有固定位置和 App Paths 都未命中时才记为 Skipped。安装到自定义目录时可能无法发现，VibeCheck 不会递归扫描磁盘。",
            ),
            (
                "检查会打开 Trae、读取配置或连接网络吗？",
                "不会。只读取环境变量指向的固定候选路径元数据和指定的 App Paths 注册表项；不启动 Trae，不显示窗口，不读取账号或项目配置，也不发起网络请求。",
            ),
        ],
        install_advice: "这是可选检查，不影响评分。如需使用 Trae，请从官网了解安装；若安装在自定义目录，可确认程序是否登记在系统 App Paths 中。VibeCheck 不会自动安装、移动软件或修改注册表。",
        verify_advice: "这是可选检查，不影响评分。可手动确认 Trae 是否安装在常见目录；如果安装在自定义目录，当前有限检查可能无法发现。不要为了检测而移动或重新安装软件，本结果也不代表任何 CLI 不可用。",
        fixed_locations: &[
            GuiLocationSpec {
                variable: "LOCALAPPDATA",
                parts: &["Programs", "Trae", "Trae.exe"],
                source: "local_app_data_programs",
            },
            GuiLocationSpec {
                variable: "LOCALAPPDATA",
                parts: &["Programs", "Trae CN", "Trae CN.exe"],
                source: "local_app_data_programs",
            },
            GuiLocationSpec {
                variable: "ProgramFiles",
                parts: &["Trae", "Trae.exe"],
                source: "program_files",
            },
            GuiLocationSpec {
                variable: "ProgramFiles",
                parts: &["Trae CN", "Trae CN.exe"],
                source: "program_files",
            },
            GuiLocationSpec {
                variable: "ProgramFiles(x86)",
                parts: &["Trae", "Trae.exe"],
                source: "program_files_x86",
            },
            GuiLocationSpec {
                variable: "ProgramFiles(x86)",
                parts: &["Trae CN", "Trae CN.exe"],
                source: "program_files_x86",
            },
        ],
        app_path_executables: &["Trae.exe", "Trae CN.exe"],
    },
    GuiSpec {
        id: "tool.zcode",
        name: "ZCode",
        official_url: "https://zcode.z.ai/",
        explanation: "ZCode 是 Z.ai 提供的 AI 编程桌面环境（Agent Harness）。本项是可选 GUI 检查，只确认常见安装位置是否存在程序文件；它不等同于 CLI 检查，发现 ZCode 不能说明 `zcode` 或任何其它命令行工具已安装或可用。",
        check_method: r#"只读检查有限的固定位置：`%LOCALAPPDATA%\Programs\ZCode\ZCode.exe`、`%LOCALAPPDATA%\ZCode\ZCode.exe`、`%ProgramFiles%\ZCode\ZCode.exe`、`%ProgramFiles(x86)%\ZCode\ZCode.exe`；再查询当前用户和本机 64 位注册表 `App Paths` 中的 `ZCode.exe`。每个路径只查询文件元数据，不启动程序、不查询版本、不解析快捷方式目标、不递归枚举目录、不扫描磁盘或项目目录。"#,
        faq: &[
            (
                "找到 ZCode 桌面程序，是否说明 `zcode` 命令可用？",
                "不能。GUI 与 CLI 严格分开；本项只确认 ZCode.exe 是否存在，不查找或运行任何命令行入口，也不验证内置运行时。",
            ),
            (
                "为什么 ZCode 显示“无法确认”或“未发现”？",
                "候选路径存在但不是普通文件、无权读取元数据、App Paths 记录失效或注册表读取失败时，状态为 Unknown（无法确认）；所有固定位置和 App Paths 都未命中时才记为 Skipped。安装到自定义目录或通过 Scoop 等便携方式安装时，本有限检查可能不会发现，且不会递归扫描磁盘。",
            ),
            (
                "检查会启动 ZCode、登录账号或联网吗？",
                "不会。只读取环境变量指向的固定候选路径元数据和指定的 App Paths 注册表项；不启动 ZCode，不显示窗口，不登录账号，不读取项目配置，也不发起网络请求。",
            ),
        ],
        install_advice: "这是可选检查，不影响评分。如需使用 ZCode，请从官网了解安装；若安装在自定义目录，可确认程序是否登记在系统 App Paths 中。VibeCheck 不会自动安装、移动软件或修改注册表。",
        verify_advice: "这是可选检查，不影响评分。可手动确认 ZCode 是否安装在常见目录；如果安装在自定义目录或便携目录，当前有限检查可能无法发现。不要为了检测而移动或重新安装软件，本结果也不代表任何 CLI 可用或不可用。",
        fixed_locations: &[
            GuiLocationSpec {
                variable: "LOCALAPPDATA",
                parts: &["Programs", "ZCode", "ZCode.exe"],
                source: "local_app_data_programs",
            },
            GuiLocationSpec {
                variable: "LOCALAPPDATA",
                parts: &["ZCode", "ZCode.exe"],
                source: "local_app_data",
            },
            GuiLocationSpec {
                variable: "ProgramFiles",
                parts: &["ZCode", "ZCode.exe"],
                source: "program_files",
            },
            GuiLocationSpec {
                variable: "ProgramFiles(x86)",
                parts: &["ZCode", "ZCode.exe"],
                source: "program_files_x86",
            },
        ],
        app_path_executables: &["ZCode.exe"],
    },
];
