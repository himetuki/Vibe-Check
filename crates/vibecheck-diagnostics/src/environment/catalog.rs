//! Static, reviewable metadata for the development environment checkers.

use vibecheck_core::DiagnosticGroup;

use super::parser::VersionParser;

/// One built-in development environment or auxiliary tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EnvironmentTool {
    Git,
    Node,
    Npm,
    Pnpm,
    Python,
    Uv,
    Java,
    Adb,
    Docker,
    Wsl,
    VsCode,
    AndroidSdk,
}

impl EnvironmentTool {
    /// All 12 checkers in stable display/registration order.
    pub const ALL: [Self; 12] = [
        Self::Git,
        Self::Node,
        Self::Npm,
        Self::Pnpm,
        Self::Python,
        Self::Uv,
        Self::Java,
        Self::Adb,
        Self::Docker,
        Self::Wsl,
        Self::VsCode,
        Self::AndroidSdk,
    ];

    /// Six required development basics, in stable order.
    pub const DEVELOPMENT: [Self; 6] = [
        Self::Git,
        Self::Node,
        Self::Npm,
        Self::Pnpm,
        Self::Python,
        Self::Uv,
    ];

    /// Optional tools: Java (shown in the development group) plus the five
    /// development auxiliary checks.
    pub const AUXILIARY: [Self; 6] = [
        Self::Java,
        Self::Adb,
        Self::Docker,
        Self::Wsl,
        Self::VsCode,
        Self::AndroidSdk,
    ];

    /// Stable result identifier, such as `env.git` or `aux.android-sdk`.
    pub fn id(self) -> &'static str {
        spec(self).id
    }

    /// Human-readable product name.
    pub fn name(self) -> &'static str {
        spec(self).name
    }

    /// Whether this check is optional and has zero scoring weight.
    pub fn is_optional(self) -> bool {
        spec(self).is_optional
    }

    /// Scoring weight declared for this checker. Optional tools have `0.0`.
    pub fn weight(self) -> f64 {
        spec(self).weight
    }

    /// Presentation group declared for this checker.
    pub fn group(self) -> DiagnosticGroup {
        spec(self).group
    }

    fn index(self) -> usize {
        match self {
            Self::Git => 0,
            Self::Node => 1,
            Self::Npm => 2,
            Self::Pnpm => 3,
            Self::Python => 4,
            Self::Uv => 5,
            Self::Java => 6,
            Self::Adb => 7,
            Self::Docker => 8,
            Self::Wsl => 9,
            Self::VsCode => 10,
            Self::AndroidSdk => 11,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ProbeKind {
    Process {
        commands: &'static [&'static str],
        args: &'static [&'static str],
        parser: VersionParser,
    },
    VsCodeGui,
    AndroidSdk,
}

pub(crate) struct ToolSpec {
    pub(crate) id: &'static str,
    pub(crate) name: &'static str,
    pub(crate) group: DiagnosticGroup,
    pub(crate) weight: f64,
    pub(crate) is_optional: bool,
    pub(crate) official_url: &'static str,
    pub(crate) explanation: &'static str,
    pub(crate) check_method: &'static str,
    pub(crate) faq: &'static [(&'static str, &'static str)],
    pub(crate) probe: ProbeKind,
    pub(crate) install_advice: &'static str,
    pub(crate) verify_advice: &'static str,
}

impl ToolSpec {
    pub(crate) fn kind_label(&self) -> &'static str {
        match self.probe {
            ProbeKind::Process { .. } => "cli",
            ProbeKind::VsCodeGui => "gui",
            ProbeKind::AndroidSdk => "sdk_root",
        }
    }
}

pub(crate) fn spec(tool: EnvironmentTool) -> &'static ToolSpec {
    &SPECS[tool.index()]
}

static SPECS: [ToolSpec; 12] = [
    ToolSpec {
        id: "env.git",
        name: "Git",
        group: DiagnosticGroup::DevelopmentEnvironment,
        weight: 7.0,
        is_optional: false,
        official_url: "https://git-scm.com/downloads",
        explanation: "Git 是现代软件开发常用的版本控制工具，负责记录代码的修改历史。很多 AI 编程工具和教程都假设电脑上可以使用 Git，它也是本基础环境清单中的必装项。",
        check_method: "静态解析 PATH 中的 `git` 入口，再通过安全进程运行器执行固定只读参数 `git --version`；只检查解析到的第一个入口。",
        faq: &[
            (
                "检查结果是 NotFound，说明电脑没有安装 Git 吗？",
                "在 VibeCheck 当前读取到的 PATH 中没有找到 git 可执行入口。可能确实未安装，也可能安装目录没有加入 PATH；请从官方页面安装或检查 PATH 后重新打开 VibeCheck。",
            ),
            (
                "为什么显示“已找到但无法验证”？",
                "VibeCheck 已经找到 git 入口，但版本命令超时、非零退出、没有输出或输出无法识别。这不能证明 Git 没安装，可以按建议手动运行 `git --version` 排查。",
            ),
            (
                "VibeCheck 会自动安装软件或修改 PATH 吗？",
                "不会。检测只读取 PATH 并运行只读版本参数，不安装软件，也不修改环境变量。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["git"],
            args: &["--version"],
            parser: VersionParser::Git,
        },
        install_advice: "请先从 Git 官方下载页安装 Git for Windows，安装时保留将 Git 加入 PATH 的选项；完成后重新打开终端和 VibeCheck，再重新检测。VibeCheck 不会自动安装软件或修改 PATH。",
        verify_advice: "请打开终端手动运行 `git --version`，查看是否有超时、报错或异常输出；也可以尝试重新打开终端和 VibeCheck，并检查安全软件是否拦截了子进程。请不要仅凭这一结果重新安装 Git。",
    },
    ToolSpec {
        id: "env.node",
        name: "Node.js",
        group: DiagnosticGroup::DevelopmentEnvironment,
        weight: 7.0,
        is_optional: false,
        official_url: "https://nodejs.org/",
        explanation: "Node.js 是运行 JavaScript 程序的运行时，也是 npm、pnpm 等前端与命令行工具的基础。很多 AI 编程工具本身也由 Node.js 编写，因此它是必装的基础环境。",
        check_method: "静态解析 PATH 中的 `node` 入口，再通过安全进程运行器执行固定只读参数 `node --version`；只检查解析到的第一个入口。",
        faq: &[
            (
                "Node.js 和 npm、pnpm 是什么关系？",
                "Node.js 是运行时；npm 通常随 Node.js 一起安装，pnpm 需要单独安装。VibeCheck 分别检查它们，不能只看 Node.js 的结果就推断其它包管理器是否可用。",
            ),
            (
                "为什么只显示 PATH 中解析到的第一个 Node.js？",
                "同一个命令在 PATH 的不同目录中可能出现多次，VibeCheck 按解析顺序只对第一个入口做版本检查。其它同名候选只会作为“仅提示，未执行”列出，不会切换版本。",
            ),
            (
                "Node.js 的版本号为什么带 v 前缀？",
                "Node.js 官方版本输出习惯使用 v 开头，例如 v24.21.0。VibeCheck 会原样保留这个版本号，不会改写或猜测。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["node"],
            args: &["--version"],
            parser: VersionParser::Node,
        },
        install_advice: "请从 Node.js 官方网站下载安装 LTS 版本，安装时保留加入 PATH 的默认选项；安装完成后重新打开 VibeCheck 再检测。VibeCheck 不会自动安装或修改 PATH。",
        verify_advice: "请打开终端手动运行 `node --version`，确认能快速输出形如 `v24.21.0` 的版本号；检查是否有多个 node 入口或安全软件拦截。请不要仅凭这一结果重装 Node.js。",
    },
    ToolSpec {
        id: "env.npm",
        name: "npm",
        group: DiagnosticGroup::DevelopmentEnvironment,
        weight: 4.0,
        is_optional: false,
        official_url: "https://docs.npmjs.com/",
        explanation: "npm 是安装和管理 JavaScript 依赖包的包管理器，通常随 Node.js 一起安装。它能帮助项目下载所需的库并运行脚本，是很多前端和命令行工具的基础。",
        check_method: "静态解析 PATH 中的 `npm` 入口，再通过安全进程运行器执行固定只读参数 `npm --version`；Windows 下的 `.cmd` shim 走固定白名单批处理分支，只检查第一个入口。",
        faq: &[
            (
                "装好了 Node.js，为什么还提示找不到 npm？",
                "有些 Node.js 安装不包含 npm，或 npm 的 shim 不在当前 PATH 中。请确认 Node.js 安装完整、npm 可执行入口存在后重新打开 VibeCheck。",
            ),
            (
                "npm 在 Windows 上是 .cmd 文件，VibeCheck 会怎么运行它？",
                "VibeCheck 只通过固定的系统命令解释器，以只读的 `--version` 参数运行解析到的 npm 入口。如果路径或参数包含不安全的批处理字符，会拒绝启动并保留为无法验证，不会拼接任意命令。",
            ),
            (
                "为什么显示“已找到但无法验证”？",
                "可能是 npm 启动超时、返回非零退出码、输出为空或输出格式变化。请手动运行 `npm --version` 排查，不要直接认定 npm 没有安装。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["npm"],
            args: &["--version"],
            parser: VersionParser::Npm,
        },
        install_advice: "npm 通常随 Node.js 一起安装。请确认当前 Node.js 安装包含 npm，并检查 npm 的安装目录是否在 PATH 中；也可以参考 npm 官方文档。完成后重新打开 VibeCheck 再检测。",
        verify_advice: "请打开终端手动运行 `npm --version`，确认能快速输出版本号。若 npm 是 `.cmd` 脚本，请检查安装路径是否包含异常字符，以及批处理脚本是否被安全软件拦截。请不要仅凭这一结果重装 npm。",
    },
    ToolSpec {
        id: "env.pnpm",
        name: "pnpm",
        group: DiagnosticGroup::DevelopmentEnvironment,
        weight: 4.0,
        is_optional: false,
        official_url: "https://pnpm.io/installation",
        explanation: "pnpm 是另一种 JavaScript 包管理器，安装依赖通常更快、更节省磁盘空间。许多现代前端项目会要求使用 pnpm，因此它与 npm 一样列为基础环境检查项。",
        check_method: "静态解析 PATH 中的 `pnpm` 入口，再通过安全进程运行器执行固定只读参数 `pnpm --version`；Windows 下的 `.cmd` shim 走固定白名单批处理分支，只检查第一个入口。",
        faq: &[
            (
                "pnpm 和 npm 可以同时安装吗？",
                "可以。它们都是独立的包管理器命令，VibeCheck 会分别解析并检查；一个可用不代表另一个也可用。",
            ),
            (
                "pnpm 的 .cmd shim 为什么有时启动失败？",
                "Windows 上的 pnpm 常通过 .cmd 脚本启动。如果所在目录或参数包含批处理特殊字符，或安全软件拦截脚本，版本检查可能无法启动；VibeCheck 会把这种情况记为 Unknown，而不是未安装。",
            ),
            (
                "如何确认 pnpm 真的能运行？",
                "在终端执行 `pnpm --version`，能快速输出版本号就说明入口可用。VibeCheck 只验证版本命令，不会检查某个项目的依赖是否已经安装。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["pnpm"],
            args: &["--version"],
            parser: VersionParser::Pnpm,
        },
        install_advice: "请先确认 Node.js 可用，再按照 pnpm 官方安装页面安装 pnpm；安装后重新打开终端和 VibeCheck 再检测。VibeCheck 不会自动安装或修改 PATH。",
        verify_advice: "请打开终端手动运行 `pnpm --version`，确认能快速输出版本号；若通过 Corepack 或独立脚本安装，请检查对应 shim 是否完整、是否被杀毒软件拦截。请不要仅凭这一结果重装 pnpm。",
    },
    ToolSpec {
        id: "env.python",
        name: "Python",
        group: DiagnosticGroup::DevelopmentEnvironment,
        weight: 7.0,
        is_optional: false,
        official_url: "https://www.python.org/downloads/windows/",
        explanation: "Python 是一门广泛用于脚本、数据分析与人工智能开发的编程语言。许多命令行工具和 AI 示例需要本机有可用的 Python，所以它是必装的基础环境。",
        check_method: "依次静态解析 PATH 中的 `python`、`python3`，对第一个找到的入口通过安全进程运行器执行固定只读参数 `--version`；只检查这一个入口，不切换到其它候选。",
        faq: &[
            (
                "为什么 VibeCheck 会尝试 python 和 python3 两个命令？",
                "Windows 上不同安装方式可能只提供其中一个命令。VibeCheck 会先解析 python，找不到时再解析 python3，但只运行第一个找到的入口的版本检查。",
            ),
            (
                "运行 python 弹出 Microsoft Store 怎么办？",
                "这通常是 Windows 的应用执行别名，而不是真正的 Python。请从 python.org 安装官方 Python 并勾选加入 PATH，或管理应用执行别名后重新检测。",
            ),
            (
                "版本显示 Python 2.x 也可以用吗？",
                "这里只如实显示检测到的版本，不自动判断项目兼容性。很多现代 AI 工具需要 Python 3，建议优先安装并使用受支持的 Python 3 版本。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["python", "python3"],
            args: &["--version"],
            parser: VersionParser::Python,
        },
        install_advice: "请从 Python 官方网站下载 Windows 安装包；安装时勾选“Add python.exe to PATH”，完成后重新打开 VibeCheck 再检测。如果电脑使用 py 启动器，请确认同时提供 python 或 python3 命令。VibeCheck 不会自动安装或修改 PATH。",
        verify_advice: "请打开终端分别尝试 `python --version` 和 `python3 --version`；如果弹出 Microsoft Store 或没有输出，可能是应用执行别名干扰。请确认使用官方安装包提供的 Python，或重新打开 VibeCheck 再检测，不要仅凭这一结果重装。",
    },
    ToolSpec {
        id: "env.uv",
        name: "uv",
        group: DiagnosticGroup::DevelopmentEnvironment,
        weight: 6.0,
        is_optional: false,
        official_url: "https://docs.astral.sh/uv/getting-started/installation/",
        explanation: "uv 是用 Rust 编写的 Python 包与环境管理工具，可以快速安装 Python、创建虚拟环境并管理依赖。它和 Python 一起列为基础开发环境检查项。",
        check_method: "静态解析 PATH 中的 `uv` 入口，再通过安全进程运行器执行固定只读参数 `uv --version`；只检查解析到的第一个入口。",
        faq: &[
            (
                "uv 和 pip、Python 是什么关系？",
                "uv 是独立的 Python 包与环境管理工具，可以管理 Python 版本、虚拟环境和依赖，并不要求先掌握 pip。VibeCheck 仅检查 uv 命令本身，不验证具体项目环境。",
            ),
            (
                "为什么 uv 显示已找到但无法验证？",
                "可能是版本命令超时、被安全软件拦截，或输出格式无法识别。请手动运行 `uv --version`，不要仅凭这一结果重新安装。",
            ),
            (
                "安装 uv 会修改我的项目吗？",
                "VibeCheck 不会安装 uv，也不会创建虚拟环境或修改项目文件；它只运行解析到的 uv 入口的 `--version`。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["uv"],
            args: &["--version"],
            parser: VersionParser::Uv,
        },
        install_advice: "请按照 uv 官方安装文档安装 uv，并把安装后的可执行目录加入 PATH；安装完成后重新打开终端和 VibeCheck 再检测。VibeCheck 不会自动安装或修改 PATH。",
        verify_advice: "请打开终端手动运行 `uv --version`，确认能输出形如 `uv 0.8.22` 的版本信息，并检查安全软件是否拦截。请不要仅凭这一结果重装 uv。",
    },
    ToolSpec {
        id: "env.java",
        name: "Java",
        group: DiagnosticGroup::DevelopmentEnvironment,
        weight: 0.0,
        is_optional: true,
        official_url: "https://www.oracle.com/java/technologies/downloads/",
        explanation: "Java 是一门通用的面向对象编程语言，也是运行部分企业软件、Android 构建工具和桌面程序所需的环境。它属于可选检查，不要求所有初学者安装。",
        check_method: "静态解析 PATH 中的 `java` 入口，并通过安全进程运行器执行固定只读参数 `java -version`；同时读取标准输出与标准错误，不启动任何 Java 程序。",
        faq: &[
            (
                "Java 是必须安装的吗？",
                "不是。Java 是可选检查，权重为 0，未发现时会跳过，不影响基础开发环境评分。只有需要运行 Java 程序或进行相关开发时才需要它。",
            ),
            (
                "为什么 java -version 的输出在标准错误里？",
                "Java 长期以来把版本信息写到标准错误流，Windows 上旧版 Java 8 还会显示成 `1.8.0_xxx`。VibeCheck 同时读取标准输出和标准错误，并能识别这两种格式。",
            ),
            (
                "找到 Java 就代表 JDK 配置好了吗？",
                "不代表。本检查只验证 java 命令的版本，不验证 javac、JAVA_HOME 或构建工具。需要编译 Java 时请另外确认已安装完整的 JDK。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["java"],
            args: &["-version"],
            parser: VersionParser::Java,
        },
        install_advice: "这是可选检查，不影响基础评分。只有需要运行 Java 程序或进行相关开发时才需要安装；如需安装，请从 Java 官方下载页选择合适版本，并按安装程序提示配置 PATH，完成后重新检测。",
        verify_advice: "这是可选检查，不影响基础评分。如需确认，请在终端运行 `java -version`；Java 通常把版本写到标准错误，旧版 Java 8 会显示 `1.8.0_xxx`。请检查 PATH 是否指向完整可用的 Java 安装。",
    },
    ToolSpec {
        id: "aux.adb",
        name: "ADB",
        group: DiagnosticGroup::DevelopmentAuxiliary,
        weight: 0.0,
        is_optional: true,
        official_url: "https://developer.android.com/tools/releases/platform-tools",
        explanation: "ADB（Android Debug Bridge）是 Android SDK 中的命令行工具，用于连接真机或模拟器进行调试。只有做 Android 开发或调试时才需要它，属于可选的开发辅助工具。",
        check_method: "静态解析 PATH 中的 `adb` 入口，并执行固定只读参数 `adb version`；不连接设备、不启动设备 shell、不安装任何应用。",
        faq: &[
            (
                "ADB 是日常开发必需的吗？",
                "不是。ADB 只在调试 Android 真机或模拟器时常用，属于可选检查，权重为 0，未发现时不影响基础评分。",
            ),
            (
                "adb version 会连接设备或启动后台服务吗？",
                "VibeCheck 只运行固定的 `adb version` 读取版本号，不执行设备连接、安装 APK 或 shell 命令；检测结果不代表设备已连接或已授权。",
            ),
            (
                "为什么 ADB 显示已找到但无法验证？",
                "可能是 platform-tools 文件不完整、被杀毒软件隔离、运行超时或输出格式变化。请手动运行 `adb version` 排查。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["adb"],
            args: &["version"],
            parser: VersionParser::Adb,
        },
        install_advice: "这是可选检查，不影响基础评分。只有需要调试 Android 设备或模拟器时才需要 ADB；如需使用，请从 Android 官方 platform-tools 页面下载，并将解压后的目录加入 PATH，完成后重新检测。",
        verify_advice: "这是可选检查，不影响基础评分。如需确认，请在终端运行 `adb version`，并检查 platform-tools 文件是否被安全软件隔离。",
    },
    ToolSpec {
        id: "aux.docker",
        name: "Docker",
        group: DiagnosticGroup::DevelopmentAuxiliary,
        weight: 0.0,
        is_optional: true,
        official_url: "https://docs.docker.com/get-docker/",
        explanation: "Docker 用于把应用和运行环境打包进容器，便于复现一致的开发环境。它是可选的开发辅助工具，不安装、不启动 Docker Desktop 也能完成基础开发环境检查。",
        check_method: "静态解析 PATH 中的 `docker` 入口，并只执行 `docker --version` 读取客户端版本；不启动 Docker Desktop 或守护进程，不查询服务端，不创建容器。",
        faq: &[
            (
                "没有安装 Docker 会扣分吗？",
                "不会。Docker 是可选辅助检查，权重为 0，未发现时记为 Skipped，不影响基础评分。",
            ),
            (
                "检查 Docker 会启动 Docker Desktop 或守护进程吗？",
                "不会。VibeCheck 只运行 `docker --version` 读取客户端版本，不运行会查询服务端的 `docker version`，不启动 Docker Desktop，也不创建容器。",
            ),
            (
                "为什么 Docker 命令找到了却无法验证？",
                "可能是 docker 客户端启动超时、被安全软件拦截或输出格式异常。请手动运行 `docker --version`；即使该命令成功，也不代表 Docker Desktop 或守护进程工作正常。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["docker"],
            args: &["--version"],
            parser: VersionParser::Docker,
        },
        install_advice: "这是可选检查，不影响基础评分。只有需要容器化开发时才需要安装 Docker Desktop；如需安装，请参考 Docker 官方文档，安装后确认 docker 命令在 PATH 中，再重新检测。",
        verify_advice: "这是可选检查，不影响基础评分。请在终端运行 `docker --version`，确认只读的客户端版本命令是否正常；如果 Docker Desktop 未启动，不必为了本检查而启动它。",
    },
    ToolSpec {
        id: "aux.wsl",
        name: "WSL",
        group: DiagnosticGroup::DevelopmentAuxiliary,
        weight: 0.0,
        is_optional: true,
        official_url: "https://learn.microsoft.com/zh-cn/windows/wsl/install",
        explanation: "WSL（适用于 Linux 的 Windows 子系统）让 Windows 电脑可以运行 Linux 环境，部分 AI 编程工具会优先使用它。它是可选的开发辅助组件。",
        check_method: "静态解析 PATH 中的 `wsl` 入口，并只执行 `wsl --version` 读取组件版本；不启动、不安装、不进入任何 Linux 发行版。",
        faq: &[
            (
                "检查 WSL 会启动我的 Linux 发行版吗？",
                "不会。VibeCheck 只运行只读的 `wsl --version` 读取 WSL 组件版本，不带发行版参数，也不执行 Linux 命令或安装发行版。",
            ),
            (
                "旧版 WSL 不支持 wsl --version 怎么办？",
                "旧版可能只显示用法或报错，此时 VibeCheck 会保留入口并记为 Unknown（已找到但无法验证），不会误报未安装。可按 Microsoft 官方文档更新 WSL 后再检查。",
            ),
            (
                "为什么输出看起来有乱码或空字符？",
                "部分 WSL 版本会以 UTF-16 编码输出。VibeCheck 会尝试去除空字符后再识别版本；如果仍无法识别，会如实记为 Unknown。",
            ),
        ],
        probe: ProbeKind::Process {
            commands: &["wsl"],
            args: &["--version"],
            parser: VersionParser::Wsl,
        },
        install_advice: "这是可选检查，不影响基础评分。只有需要使用 Linux 子系统时才需要安装或更新 WSL；可在 Microsoft 官方 WSL 安装文档查看要求，完成后重新检测。VibeCheck 不会自动安装或启用 Windows 功能。",
        verify_advice: "这是可选检查，不影响基础评分。请在终端运行 `wsl --version`；如果旧版 WSL 不支持该参数，可能只显示用法或报错，此时状态保持 Unknown。可参考 Microsoft 官方文档更新 WSL 后再检测。",
    },
    ToolSpec {
        id: "aux.vscode",
        name: "VS Code",
        group: DiagnosticGroup::DevelopmentAuxiliary,
        weight: 0.0,
        is_optional: true,
        official_url: "https://code.visualstudio.com/Download",
        explanation: "Visual Studio Code 是常用的代码编辑器（图形界面程序）。即使电脑上能找到它，也不代表命令行里的 `code` 命令已经可用；本检查只确认图形界面程序是否存在。",
        check_method: "只读解析 PATH 中的 `Code.exe`，并检查 `%LOCALAPPDATA%\\Programs\\Microsoft VS Code\\Code.exe`、`%ProgramFiles%\\Microsoft VS Code\\Code.exe`、`%ProgramFiles(x86)%\\Microsoft VS Code\\Code.exe` 是否存在；不启动 GUI，不解析或运行 `code` 命令。",
        faq: &[
            (
                "找到了 Code.exe，是不是说明终端里的 code 命令可以用？",
                "不是。VS Code 是图形界面程序，安装图形界面不等于安装了命令行集成。VibeCheck 只确认 Code.exe 文件存在，不会把 GUI 结果当成 code CLI 已验证。",
            ),
            (
                "VibeCheck 会打开 VS Code 窗口吗？",
                "不会。本检查只读取 Code.exe 是否存在，不启动该程序，也不运行任何版本参数。",
            ),
            (
                "为什么没有显示 VS Code 版本号？",
                "为了避免启动图形界面程序并保持检测只读，本检查不调用 VS Code，因此不显示版本号，只确认程序文件存在。",
            ),
        ],
        probe: ProbeKind::VsCodeGui,
        install_advice: "这是可选检查，不影响基础评分。如需使用 Visual Studio Code，请从官方网站下载安装；如只需要命令行 code，应在 VS Code 中另行安装命令行集成。VibeCheck 不会自动安装软件。",
        verify_advice: "这是可选检查，不影响基础评分。请确认 Code.exe 位于标准安装目录且文件可访问；VibeCheck 不会启动 GUI 或验证 code 命令行。",
    },
    ToolSpec {
        id: "aux.android-sdk",
        name: "Android SDK",
        group: DiagnosticGroup::DevelopmentAuxiliary,
        weight: 0.0,
        is_optional: true,
        official_url: "https://developer.android.com/studio",
        explanation: "Android SDK 是开发 Android 应用所需的工具与库集合，通常是 Android Studio 安装的一部分。只有做 Android 开发时才需要，本检查只确认 SDK 根目录是否存在，不验证其中各组件的完整性。",
        check_method: "只读检查 `ANDROID_HOME`、`ANDROID_SDK_ROOT` 指向的目录和默认的 `%LOCALAPPDATA%\\Android\\Sdk` 是否存在；只确认目录，不运行 adb、sdkmanager 等 SDK 工具，不递归扫描磁盘。",
        faq: &[
            (
                "找到了 SDK 根目录就代表可以构建 Android 应用吗？",
                "不代表。本检查只确认 SDK 根目录存在，不运行 sdkmanager、adb 或 Gradle，也不检查平台版本、构建工具或许可证是否已接受。",
            ),
            (
                "VibeCheck 会扫描整个磁盘寻找 Android SDK 吗？",
                "不会。它只检查 ANDROID_HOME、ANDROID_SDK_ROOT 和默认的本地应用数据目录，不递归扫描磁盘或用户项目。",
            ),
            (
                "为什么设置了 ANDROID_HOME 还是显示无法验证？",
                "如果变量指向的路径不存在、不是目录或当前用户无法访问，就无法确认 SDK 存在。请检查变量拼写和目录权限，修正后重新打开 VibeCheck 再检测。",
            ),
        ],
        probe: ProbeKind::AndroidSdk,
        install_advice: "这是可选检查，不影响基础评分。只有进行 Android 开发时才需要 Android SDK；通常通过 Android Studio 安装并设置 ANDROID_HOME 或 ANDROID_SDK_ROOT（或使用默认位置）。VibeCheck 不会下载组件或修改环境变量。",
        verify_advice: "这是可选检查，不影响基础评分。请检查 ANDROID_HOME 或 ANDROID_SDK_ROOT 是否指向真实存在的 SDK 根目录，并确认当前用户有读取权限；VibeCheck 不运行 SDK 工具，也不会检查全部组件。",
    },
];
