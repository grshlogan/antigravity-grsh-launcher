//! Native settings and project-owned control. Private credentials are never returned.
pub mod bootstrap;
pub mod cli_shim;
mod config;
pub mod control;
mod integrity;
pub mod portable_shell;
mod profile;
mod proxy;
pub use proxy::*;
pub mod ui_prefs;
pub mod update;
#[cfg(windows)]
#[allow(unsafe_code)]
mod win32;
#[cfg(windows)]
#[allow(unsafe_code)]
mod win32_hotspot;
pub mod workspace_init;
pub use profile::*;
mod route;
mod store;
mod usage_ledger;
pub use config::*;
pub use integrity::*;
pub use route::*;
use serde::{Deserialize, Serialize};
pub use store::*;
pub use ui_prefs::*;
pub use usage_ledger::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigError {
    pub code: String,
    pub field: String,
    pub message: String,
    pub suggestion: String,
}
impl ConfigError {
    pub fn new(code: &str, field: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            field: field.into(),
            message: message.into(),
            suggestion: "检查对应配置；已有组件可使用停止命令安全收尾。".into(),
        }
    }
}
impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} ({})", self.code, self.message, self.field)
    }
}
impl std::error::Error for ConfigError {}
pub type Result<T> = std::result::Result<T, ConfigError>;
