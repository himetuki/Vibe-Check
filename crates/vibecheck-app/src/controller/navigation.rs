//! Fixed seven-route navigation state. No GPUI or platform types are referenced.

use std::fmt;

/// The seven product areas, in the one and only sidebar order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Route {
    #[default]
    Dashboard,
    Environment,
    Tools,
    Skills,
    Mcp,
    Reports,
    Settings,
}

impl Route {
    /// Canonical sidebar and shortcut order.
    pub const ALL: [Self; 7] = [
        Self::Dashboard,
        Self::Environment,
        Self::Tools,
        Self::Skills,
        Self::Mcp,
        Self::Reports,
        Self::Settings,
    ];

    /// Simplified Chinese label shown in navigation and headings.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "总览",
            Self::Environment => "环境检测",
            Self::Tools => "Coding 工具",
            Self::Skills => "技能管理",
            Self::Mcp => "MCP 诊断",
            Self::Reports => "诊断报告",
            Self::Settings => "设置",
        }
    }

    /// Short uppercase eyebrow used above page headings.
    pub const fn eyebrow(self) -> &'static str {
        match self {
            Self::Dashboard => "OVERVIEW",
            Self::Environment => "ENVIRONMENT",
            Self::Tools => "CODING TOOLS",
            Self::Skills => "SKILLS",
            Self::Mcp => "MCP DIAGNOSTICS",
            Self::Reports => "REPORTS",
            Self::Settings => "SETTINGS",
        }
    }

    /// Stable slug used for test IDs and accessibility author IDs.
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Dashboard => "dashboard",
            Self::Environment => "environment",
            Self::Tools => "tools",
            Self::Skills => "skills",
            Self::Mcp => "mcp",
            Self::Reports => "reports",
            Self::Settings => "settings",
        }
    }

    /// Zero-based position in the sidebar.
    pub const fn index(self) -> usize {
        match self {
            Self::Dashboard => 0,
            Self::Environment => 1,
            Self::Tools => 2,
            Self::Skills => 3,
            Self::Mcp => 4,
            Self::Reports => 5,
            Self::Settings => 6,
        }
    }
}

impl fmt::Display for Route {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.label())
    }
}

/// Current route with change reporting for the view layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NavigationState {
    current: Route,
}

impl NavigationState {
    pub const fn new() -> Self {
        Self {
            current: Route::Dashboard,
        }
    }

    pub const fn current(&self) -> Route {
        self.current
    }

    /// Selects a route and returns whether the visible page changed.
    pub fn navigate(&mut self, route: Route) -> bool {
        if self.current == route {
            false
        } else {
            self.current = route;
            true
        }
    }
}
