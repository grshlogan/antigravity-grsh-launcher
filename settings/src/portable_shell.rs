//! Portable mode host-shell home restoration, toolchain pass-through,
//! and strict allowlist/denylist junction helpers.
//! Keeps `Antigravity.exe` and `language_server.exe` strictly isolated inside `data/antigravity-home`
//! while optionally restoring child shells (`pwsh`, `powershell`, Git Bash) back to the host profile.

use crate::{ConfigError, Result, Settings, atomic_write};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

pub const SHELL_SENTINEL_START: &str = "# >>> antigravity-grsh-launcher portable-host-home >>>";
pub const SHELL_SENTINEL_END: &str = "# <<< antigravity-grsh-launcher portable-host-home <<<";
const MANAGED_LINKS_FILE: &str = ".ag-managed-host-links.json";

/// Hard-coded denylist of directories that must NEVER be junctioned into the host profile.
const HOST_DIR_LINK_DENYLIST: &[&str] = &[
    ".gemini",
    "appdata",
    ".agy-desktop-host",
    "desktop",
    "documents",
    "downloads",
    ".ssh",
];

#[derive(Clone, Debug, Default)]
pub struct HostEnvSnapshot {
    pub userprofile: Option<PathBuf>,
    pub appdata: Option<PathBuf>,
    pub localappdata: Option<PathBuf>,
    pub cargo_home: Option<String>,
    pub rustup_home: Option<String>,
    pub npm_config_userconfig: Option<String>,
    pub npm_config_prefix: Option<String>,
    pub git_config_global: Option<String>,
}

impl HostEnvSnapshot {
    pub fn from_process() -> Self {
        let non_empty_path = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let non_empty_str = |key: &str| {
            std::env::var_os(key)
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string_lossy().into_owned())
        };
        Self {
            userprofile: non_empty_path("USERPROFILE"),
            appdata: non_empty_path("APPDATA"),
            localappdata: non_empty_path("LOCALAPPDATA"),
            cargo_home: non_empty_str("CARGO_HOME"),
            rustup_home: non_empty_str("RUSTUP_HOME"),
            npm_config_userconfig: non_empty_str("NPM_CONFIG_USERCONFIG"),
            npm_config_prefix: non_empty_str("NPM_CONFIG_PREFIX"),
            git_config_global: non_empty_str("GIT_CONFIG_GLOBAL"),
        }
    }
}

/// SSOT portable environment variable builder shared by App, Usage CLI probe, and `ag-cli.exe`.
pub fn build_portable_env_vars(home: &Path, settings: &Settings) -> Vec<(String, String)> {
    let host = HostEnvSnapshot::from_process();
    build_portable_env_vars_with_host(home, settings, &host)
}

pub fn build_portable_env_vars_with_host(
    home: &Path,
    settings: &Settings,
    host: &HostEnvSnapshot,
) -> Vec<(String, String)> {
    let home_str = home.to_string_lossy().into_owned();
    let appdata = home
        .join("AppData")
        .join("Roaming")
        .to_string_lossy()
        .into_owned();
    let localappdata = home
        .join("AppData")
        .join("Local")
        .to_string_lossy()
        .into_owned();
    let desktop_host_dir = home
        .join(".agy-desktop-host")
        .to_string_lossy()
        .into_owned();
    let mut vars = vec![
        ("USERPROFILE".into(), home_str.clone()),
        ("HOME".into(), home_str.clone()),
        ("APPDATA".into(), appdata),
        ("LOCALAPPDATA".into(), localappdata),
        ("AGY_DESKTOP_HOST_DIR".into(), desktop_host_dir),
        ("AG_PORTABLE_HOME".into(), home_str),
    ];
    if let Some(ref hp) = host.userprofile {
        vars.push((
            "AG_HOST_USERPROFILE".into(),
            hp.to_string_lossy().into_owned(),
        ));
    }
    if let Some(ref ha) = host.appdata {
        vars.push(("AG_HOST_APPDATA".into(), ha.to_string_lossy().into_owned()));
    }
    if let Some(ref hl) = host.localappdata {
        vars.push((
            "AG_HOST_LOCALAPPDATA".into(),
            hl.to_string_lossy().into_owned(),
        ));
    }
    if settings.portable.force_file_token_storage {
        vars.push(("AGY_CLI_FORCE_FILE_TOKEN_STORAGE".into(), "true".into()));
    }
    if settings.portable.preserve_dev_toolchains {
        if let Some(ref cargo) = host.cargo_home {
            vars.push(("CARGO_HOME".into(), cargo.clone()));
        } else if let Some(ref hp) = host.userprofile {
            vars.push((
                "CARGO_HOME".into(),
                hp.join(".cargo").to_string_lossy().into_owned(),
            ));
        }
        if let Some(ref rustup) = host.rustup_home {
            vars.push(("RUSTUP_HOME".into(), rustup.clone()));
        } else if let Some(ref hp) = host.userprofile {
            vars.push((
                "RUSTUP_HOME".into(),
                hp.join(".rustup").to_string_lossy().into_owned(),
            ));
        }
        if let Some(ref npmrc) = host.npm_config_userconfig {
            vars.push(("NPM_CONFIG_USERCONFIG".into(), npmrc.clone()));
        } else if let Some(ref hp) = host.userprofile {
            vars.push((
                "NPM_CONFIG_USERCONFIG".into(),
                hp.join(".npmrc").to_string_lossy().into_owned(),
            ));
        }
        if let Some(ref npm_prefix) = host.npm_config_prefix {
            vars.push(("NPM_CONFIG_PREFIX".into(), npm_prefix.clone()));
        } else if let Some(ref ha) = host.appdata {
            vars.push((
                "NPM_CONFIG_PREFIX".into(),
                ha.join("npm").to_string_lossy().into_owned(),
            ));
        } else if let Some(ref hp) = host.userprofile {
            vars.push((
                "NPM_CONFIG_PREFIX".into(),
                hp.join("AppData")
                    .join("Roaming")
                    .join("npm")
                    .to_string_lossy()
                    .into_owned(),
            ));
        }
    }
    if settings.portable.inherit_git_config {
        if let Some(ref cfg) = host.git_config_global {
            vars.push(("GIT_CONFIG_GLOBAL".into(), cfg.clone()));
        } else if let Some(ref hp) = host.userprofile {
            vars.push((
                "GIT_CONFIG_GLOBAL".into(),
                hp.join(".gitconfig").to_string_lossy().into_owned(),
            ));
        }
    }
    vars
}

fn powershell_restore_block() -> String {
    format!(
        "{SHELL_SENTINEL_START}\n\
if ($env:AG_HOST_USERPROFILE) {{\n\
    $env:USERPROFILE = $env:AG_HOST_USERPROFILE\n\
    $env:HOME = $env:AG_HOST_USERPROFILE\n\
    if ($env:AG_HOST_APPDATA) {{ $env:APPDATA = $env:AG_HOST_APPDATA }}\n\
    if ($env:AG_HOST_LOCALAPPDATA) {{ $env:LOCALAPPDATA = $env:AG_HOST_LOCALAPPDATA }}\n\
    try {{ (Get-PSProvider FileSystem).Home = $env:AG_HOST_USERPROFILE }} catch {{}}\n\
}}\n\
{SHELL_SENTINEL_END}\n"
    )
}

fn bash_restore_block() -> String {
    format!(
        "{SHELL_SENTINEL_START}\n\
if [ -n \"${{AG_HOST_USERPROFILE:-}}\" ]; then\n\
  USERPROFILE=\"$AG_HOST_USERPROFILE\"\n\
  export USERPROFILE\n\
  if command -v cygpath >/dev/null 2>&1; then\n\
    HOME=\"$(cygpath -u \"$AG_HOST_USERPROFILE\")\"\n\
  else\n\
    HOME=\"$(printf '%s' \"$AG_HOST_USERPROFILE\" | sed -E 's#^([A-Za-z]):\\\\#/'\\L\\1'/#' -e 's#\\\\#/#g')\"\n\
  fi\n\
  export HOME\n\
  [ -n \"${{AG_HOST_APPDATA:-}}\" ] && APPDATA=\"$AG_HOST_APPDATA\" && export APPDATA\n\
  [ -n \"${{AG_HOST_LOCALAPPDATA:-}}\" ] && LOCALAPPDATA=\"$AG_HOST_LOCALAPPDATA\" && export LOCALAPPDATA\n\
fi\n\
{SHELL_SENTINEL_END}\n"
    )
}

fn strip_sentinel_block(existing: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in existing.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed == SHELL_SENTINEL_START {
            skipping = true;
            continue;
        }
        if skipping {
            if trimmed == SHELL_SENTINEL_END {
                skipping = false;
            }
            continue;
        }
        out.push(trimmed);
    }
    if out.is_empty() {
        String::new()
    } else {
        let joined = out.join("\n");
        let trimmed = joined.trim_matches('\n');
        if trimmed.is_empty() {
            String::new()
        } else {
            format!("{trimmed}\n")
        }
    }
}

fn upsert_sentinel_block(existing: &str, block: &str) -> String {
    let base = strip_sentinel_block(existing);
    if base.is_empty() {
        block.to_string()
    } else {
        format!("{base}\n{block}")
    }
}

fn is_reparse_or_symlink(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (meta.file_attributes() & 0x0400) != 0 {
            return true;
        }
    }
    false
}

fn reject_reparse_chain(root: Option<&Path>, path: &Path) -> Result<()> {
    if let Some(project_root) = root {
        crate::profile::reject_reparse(project_root, path)
    } else {
        for anc in path.ancestors() {
            if is_reparse_or_symlink(anc) {
                return Err(ConfigError::new(
                    "PATH_REPARSE",
                    "portable.home_dir",
                    "便携目录或其父目录不能经过符号链接或目录联接。",
                ));
            }
        }
        Ok(())
    }
}

/// Manages launcher-owned sentinel blocks inside `data/antigravity-home/` shell profiles.
/// Preserves all user-authored lines; when `enabled == false`, removes only launcher blocks
/// (and deletes the file only if nothing else remains).
pub fn sync_shell_host_home_profiles(
    root: Option<&Path>,
    home: &Path,
    enabled: bool,
) -> Result<()> {
    let ps_block = powershell_restore_block();
    let bash_block = bash_restore_block();
    let targets: [(&str, &str); 4] = [
        ("Documents/PowerShell/profile.ps1", &ps_block),
        ("Documents/WindowsPowerShell/profile.ps1", &ps_block),
        (".bashrc", &bash_block),
        (".bash_profile", &bash_block),
    ];

    for (rel, block) in targets {
        let path = home.join(rel);
        reject_reparse_chain(root, &path)?;
        if enabled {
            if let Some(parent) = path.parent() {
                reject_reparse_chain(root, parent)?;
                fs::create_dir_all(parent).map_err(|_| {
                    ConfigError::new(
                        "FILE_WRITE",
                        "portable.restore_shell_host_home",
                        "无法创建便携 Shell 配置目录。",
                    )
                })?;
                reject_reparse_chain(root, parent)?;
            }
            let existing = if path.is_file() {
                fs::read_to_string(&path).unwrap_or_default()
            } else {
                String::new()
            };
            let next = upsert_sentinel_block(&existing, block);
            if next != existing || !path.exists() {
                atomic_write(&path, next.as_bytes())?;
            }
        } else if path.is_file() {
            let existing = fs::read_to_string(&path).unwrap_or_default();
            if existing.contains(SHELL_SENTINEL_START) {
                let cleaned = strip_sentinel_block(&existing);
                if cleaned.is_empty() {
                    let _ = fs::remove_file(&path);
                } else {
                    atomic_write(&path, cleaned.as_bytes())?;
                }
            }
        }
    }
    Ok(())
}

/// Validates `[portable].host_dir_links`: strictly single-segment relative directory names,
/// with a hard-coded denylist rejecting profile-isolation-critical and personal folders.
pub fn validate_host_dir_links(links: &[String]) -> Result<()> {
    if links.len() > 32 {
        return Err(ConfigError::new(
            "CONFIG_INVALID",
            "portable.host_dir_links",
            "允许联接的宿主目录数量不能超过 32。",
        ));
    }
    let mut seen = HashSet::new();
    for raw in links {
        if raw.is_empty()
            || raw.len() > 128
            || raw.trim() != raw
            || raw == "."
            || raw == ".."
            || raw.chars().any(|c| {
                c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
            })
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "portable.host_dir_links",
                "宿主目录联接名须为单个合法目录名，不得包含路径分隔符或 ..。",
            ));
        }
        let lower = raw.to_ascii_lowercase();
        if HOST_DIR_LINK_DENYLIST.contains(&lower.as_str()) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "portable.host_dir_links",
                "禁止联接受隔离保护的目录（如 .gemini、AppData、Desktop、Documents、Downloads、.ssh）。",
            ));
        }
        if matches!(lower.as_str(), "con" | "prn" | "aux" | "nul")
            || (lower.len() == 4
                && (lower.starts_with("com") || lower.starts_with("lpt"))
                && (b'1'..=b'9').contains(&lower.as_bytes()[3]))
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "portable.host_dir_links",
                "宿主目录联接名不能是 Windows 保留设备名。",
            ));
        }
        if !seen.insert(lower) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "portable.host_dir_links",
                "宿主目录联接列表存在重复项。",
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ManagedHostLinks {
    links: Vec<String>,
}

fn unlink_junction_only(link_path: &Path) -> Result<()> {
    if !link_path.exists() && fs::symlink_metadata(link_path).is_err() {
        return Ok(());
    }
    if !is_reparse_or_symlink(link_path) {
        return Err(ConfigError::new(
            "HOST_LINK_NOT_REPARSE",
            "portable.host_dir_links",
            "拒绝清理非联接普通目录，避免误删数据。",
        ));
    }
    // Strictly non-recursive unlink (never `remove_dir_all`!).
    fs::remove_dir(link_path).map_err(|_| {
        ConfigError::new(
            "HOST_LINK_REMOVE",
            "portable.host_dir_links",
            "无法解除受控目录联接。",
        )
    })
}

#[cfg(windows)]
fn create_junction(link_path: &Path, target_dir: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let status = Command::new("cmd.exe")
        .creation_flags(CREATE_NO_WINDOW)
        .args([
            "/D",
            "/C",
            "mklink",
            "/J",
            &link_path.to_string_lossy(),
            &target_dir.to_string_lossy(),
        ])
        .status()
        .map_err(|_| {
            ConfigError::new(
                "HOST_LINK_CREATE",
                "portable.host_dir_links",
                "无法调用 mklink 创建目录联接。",
            )
        })?;
    if !status.success() {
        return Err(ConfigError::new(
            "HOST_LINK_CREATE",
            "portable.host_dir_links",
            "创建宿主目录联接失败。",
        ));
    }
    Ok(())
}

#[cfg(not(windows))]
fn create_junction(_link_path: &Path, _target_dir: &Path) -> Result<()> {
    Err(ConfigError::new(
        "PLATFORM_UNSUPPORTED",
        "portable.host_dir_links",
        "目录联接仅支持 Windows。",
    ))
}

/// Synchronizes allowlisted junctions under `home` to matching directories under `host_profile`.
/// Removed links are unlinked non-recursively so host target contents are NEVER deleted.
/// Returns non-fatal warnings for missing host dirs or pre-existing regular local entries.
pub fn sync_host_dir_links(
    root: Option<&Path>,
    home: &Path,
    links: &[String],
    host_profile_override: Option<&Path>,
) -> Result<Vec<String>> {
    validate_host_dir_links(links)?;
    reject_reparse_chain(root, home)?;
    let record_path = home.join(MANAGED_LINKS_FILE);
    reject_reparse_chain(root, &record_path)?;

    let prev: ManagedHostLinks = fs::read_to_string(&record_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let desired_lower: HashSet<String> = links.iter().map(|s| s.to_ascii_lowercase()).collect();
    let mut warnings = Vec::new();
    let mut active_managed = Vec::new();

    // Unlink any previously managed junction no longer requested.
    for old_name in &prev.links {
        if desired_lower.contains(&old_name.to_ascii_lowercase()) {
            continue;
        }
        let link_path = home.join(old_name);
        if is_reparse_or_symlink(&link_path) {
            unlink_junction_only(&link_path)?;
        }
    }

    let host_profile = host_profile_override.map(Path::to_path_buf).or_else(|| {
        std::env::var_os("USERPROFILE")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });

    for name in links {
        let link_path = home.join(name);
        let Some(ref hp) = host_profile else {
            warnings.push(format!("未检测到宿主 USERPROFILE，跳过目录联接：{name}"));
            continue;
        };
        let target = hp.join(name);
        let target_is_dir = fs::metadata(&target).is_ok_and(|m| m.is_dir());
        if !target_is_dir {
            warnings.push(format!("宿主目录不存在或不是目录，跳过联接：{name}"));
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&link_path) {
            let is_link = is_reparse_or_symlink(&link_path);
            if is_link {
                active_managed.push(name.clone());
            } else if meta.is_dir() || meta.is_file() {
                warnings.push(format!("便携目录已存在同名普通文件/目录，未覆盖：{name}"));
            }
            continue;
        }
        create_junction(&link_path, &target)?;
        active_managed.push(name.clone());
    }

    if active_managed.is_empty() {
        if record_path.is_file() {
            let _ = fs::remove_file(&record_path);
        }
    } else {
        let bytes = serde_json::to_vec_pretty(&ManagedHostLinks {
            links: active_managed,
        })
        .map_err(|_| {
            ConfigError::new(
                "FILE_WRITE",
                "portable.host_dir_links",
                "无法保存受控目录联接记录。",
            )
        })?;
        atomic_write(&record_path, &bytes)?;
    }

    Ok(warnings)
}
