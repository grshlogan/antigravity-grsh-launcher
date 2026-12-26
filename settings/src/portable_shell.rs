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
        Self::from_lookup(|key| std::env::var_os(key))
    }

    pub fn from_lookup<F>(lookup: F) -> Self
    where
        F: Fn(&str) -> Option<std::ffi::OsString>,
    {
        let non_empty_path = |keys: &[&str]| {
            keys.iter()
                .find_map(|k| lookup(k).filter(|v| !v.is_empty()))
                .map(PathBuf::from)
        };
        let non_empty_str = |key: &str| {
            lookup(key)
                .filter(|v| !v.is_empty())
                .map(|v| v.to_string_lossy().into_owned())
        };
        Self {
            userprofile: non_empty_path(&["AG_HOST_USERPROFILE", "USERPROFILE"]),
            appdata: non_empty_path(&["AG_HOST_APPDATA", "APPDATA"]),
            localappdata: non_empty_path(&["AG_HOST_LOCALAPPDATA", "LOCALAPPDATA"]),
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

pub fn bash_restore_block() -> String {
    format!(
        "{SHELL_SENTINEL_START}\n\
if [ -n \"${{AG_HOST_USERPROFILE:-}}\" ]; then\n\
  export USERPROFILE=\"$AG_HOST_USERPROFILE\"\n\
  if command -v cygpath >/dev/null 2>&1; then\n\
    export HOME=\"$(cygpath -u \"$AG_HOST_USERPROFILE\")\"\n\
  else\n\
    _ag_p=\"${{AG_HOST_USERPROFILE//\\\\//}}\"\n\
    case \"$_ag_p\" in\n\
      [A-Za-z]:/*)\n\
        _ag_d=\"${{_ag_p%%:*}}\"\n\
        _ag_d=\"${{_ag_d,,}}\"\n\
        _ag_rest=\"${{_ag_p#?:/}}\"\n\
        if [ -n \"$_ag_rest\" ]; then\n\
          export HOME=\"/${{_ag_d}}/${{_ag_rest}}\"\n\
        else\n\
          export HOME=\"/${{_ag_d}}\"\n\
        fi\n\
        ;;\n\
      [A-Za-z]:)\n\
        _ag_d=\"${{_ag_p%%:*}}\"\n\
        _ag_d=\"${{_ag_d,,}}\"\n\
        export HOME=\"/${{_ag_d}}\"\n\
        ;;\n\
      *)\n\
        export HOME=\"$_ag_p\"\n\
        ;;\n\
    esac\n\
    unset _ag_p _ag_d _ag_rest\n\
  fi\n\
fi\n\
if [ -n \"${{AG_HOST_APPDATA:-}}\" ]; then export APPDATA=\"$AG_HOST_APPDATA\"; fi\n\
if [ -n \"${{AG_HOST_LOCALAPPDATA:-}}\" ]; then export LOCALAPPDATA=\"$AG_HOST_LOCALAPPDATA\"; fi\n\
{SHELL_SENTINEL_END}\n"
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProfileEncoding {
    Utf8,
    Utf8Bom,
    Utf16LeBom,
}

fn read_profile_text(path: &Path) -> std::result::Result<(String, ProfileEncoding), String> {
    let bytes = fs::read(path).map_err(|_| "无法读取配置文件字节内容".to_string())?;
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let rest = &bytes[2..];
        if !rest.len().is_multiple_of(2) {
            return Err("UTF-16LE 字节长度非法".to_string());
        }
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let text = String::from_utf16(&units).map_err(|_| "UTF-16LE 代理对无效".to_string())?;
        return Ok((text, ProfileEncoding::Utf16LeBom));
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        return Err("暂不支持 UTF-16BE 编码的 Shell 配置文件".to_string());
    }
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        let text = std::str::from_utf8(&bytes[3..])
            .map_err(|_| "UTF-8 BOM 文件包含无效 UTF-8 字节".to_string())?;
        return Ok((text.to_string(), ProfileEncoding::Utf8Bom));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| "检测到非 UTF-8 编码（如 GBK/二进制），已拒绝覆盖".to_string())?;
    Ok((text.to_string(), ProfileEncoding::Utf8))
}

fn encode_profile_text(text: &str, encoding: ProfileEncoding) -> Vec<u8> {
    match encoding {
        ProfileEncoding::Utf8 => text.as_bytes().to_vec(),
        ProfileEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(3 + text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            out
        }
        ProfileEncoding::Utf16LeBom => {
            let mut out = Vec::with_capacity(2 + text.len() * 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
    }
}

fn validate_sentinels(existing: &str) -> std::result::Result<bool, &'static str> {
    let mut in_block = false;
    let mut found_block = false;
    for line in existing.lines() {
        let trimmed = line.trim_end_matches('\r');
        if trimmed == SHELL_SENTINEL_START {
            if in_block {
                return Err("检测到嵌套或未闭合的哨兵起始标记");
            }
            in_block = true;
            found_block = true;
        } else if trimmed == SHELL_SENTINEL_END {
            if !in_block {
                return Err("检测到缺少起始标记的哨兵结束标记");
            }
            in_block = false;
        } else if trimmed.contains(SHELL_SENTINEL_START) || trimmed.contains(SHELL_SENTINEL_END) {
            return Err("检测到损坏的哨兵标记行");
        }
    }
    if in_block {
        return Err("检测到缺少结束标记的哨兵区块");
    }
    Ok(found_block)
}

fn strip_sentinel_block(existing: &str) -> std::result::Result<String, &'static str> {
    validate_sentinels(existing)?;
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
        Ok(String::new())
    } else {
        let joined = out.join("\n");
        let trimmed = joined.trim_matches('\n');
        if trimmed.is_empty() {
            Ok(String::new())
        } else {
            Ok(format!("{trimmed}\n"))
        }
    }
}

fn upsert_sentinel_block(existing: &str, block: &str) -> std::result::Result<String, &'static str> {
    let base = strip_sentinel_block(existing)?;
    if base.is_empty() {
        Ok(block.to_string())
    } else {
        Ok(format!("{base}\n{block}"))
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
/// Preserves all user-authored lines and supported encodings (UTF-8, UTF-8 BOM, UTF-16LE BOM).
/// Fails closed (leaving files untouched and returning warnings) on unreadable files, unsupported
/// encodings, or malformed/truncated sentinel blocks.
pub fn sync_shell_host_home_profiles(
    root: Option<&Path>,
    home: &Path,
    enabled: bool,
) -> Result<Vec<String>> {
    let ps_block = powershell_restore_block();
    let bash_block = bash_restore_block();
    let targets: [(&str, &str); 4] = [
        ("Documents/PowerShell/profile.ps1", &ps_block),
        ("Documents/WindowsPowerShell/profile.ps1", &ps_block),
        (".bashrc", &bash_block),
        (".bash_profile", &bash_block),
    ];

    let mut warnings = Vec::new();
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
            let (existing, encoding) = if path.is_file() {
                match read_profile_text(&path) {
                    Ok(v) => v,
                    Err(reason) => {
                        warnings.push(format!("已跳过便携 Shell 配置 {rel}：{reason}。"));
                        continue;
                    }
                }
            } else {
                (String::new(), ProfileEncoding::Utf8)
            };
            let next = match upsert_sentinel_block(&existing, block) {
                Ok(v) => v,
                Err(reason) => {
                    warnings.push(format!(
                        "已保留便携 Shell 配置 {rel} 原内容未改动：{reason}。"
                    ));
                    continue;
                }
            };
            if next != existing || !path.exists() {
                let bytes = encode_profile_text(&next, encoding);
                atomic_write(&path, &bytes)?;
            }
        } else if path.is_file() {
            let (existing, encoding) = match read_profile_text(&path) {
                Ok(v) => v,
                Err(reason) => {
                    warnings.push(format!("已跳过便携 Shell 配置清理 {rel}：{reason}。"));
                    continue;
                }
            };
            if existing.contains(SHELL_SENTINEL_START) || existing.contains(SHELL_SENTINEL_END) {
                let has_block = match validate_sentinels(&existing) {
                    Ok(v) => v,
                    Err(reason) => {
                        warnings.push(format!(
                            "已保留便携 Shell 配置 {rel} 原内容未改动：{reason}。"
                        ));
                        continue;
                    }
                };
                if has_block {
                    let cleaned = match strip_sentinel_block(&existing) {
                        Ok(v) => v,
                        Err(reason) => {
                            warnings.push(format!(
                                "已保留便携 Shell 配置 {rel} 原内容未改动：{reason}。"
                            ));
                            continue;
                        }
                    };
                    if cleaned.trim().is_empty() {
                        let _ = fs::remove_file(&path);
                    } else {
                        let bytes = encode_profile_text(&cleaned, encoding);
                        atomic_write(&path, &bytes)?;
                    }
                }
            }
        }
    }
    Ok(warnings)
}

fn is_reserved_windows_name(lower: &str) -> bool {
    let stem = lower.split('.').next().unwrap_or("").trim_end();
    matches!(stem, "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4
            && (stem.starts_with("com") || stem.starts_with("lpt"))
            && (b'1'..=b'9').contains(&stem.as_bytes()[3]))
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
            || raw.ends_with('.')
            || raw.ends_with(' ')
            || raw == "."
            || raw == ".."
            || raw.chars().any(|c| {
                c.is_control()
                    || matches!(
                        c,
                        '/' | '\\'
                            | ':'
                            | '*'
                            | '?'
                            | '"'
                            | '<'
                            | '>'
                            | '|'
                            | '&'
                            | '%'
                            | '^'
                            | '!'
                            | '('
                            | ')'
                            | ';'
                            | '\''
                            | '`'
                            | '$'
                    )
            })
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "portable.host_dir_links",
                "宿主目录联接名须为单个合法目录名，不得包含路径分隔符、尾随点/空格、.. 或 Shell 元字符。",
            ));
        }
        let lower = raw.to_ascii_lowercase();
        let trimmed_lower = lower.trim_end_matches(['.', ' ']);
        if HOST_DIR_LINK_DENYLIST.contains(&lower.as_str())
            || HOST_DIR_LINK_DENYLIST.contains(&trimmed_lower)
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "portable.host_dir_links",
                "禁止联接受隔离保护的目录（如 .gemini、AppData、Desktop、Documents、Downloads、.ssh）。",
            ));
        }
        if is_reserved_windows_name(&lower) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "portable.host_dir_links",
                "宿主目录联接名不能是 Windows 保留设备名。",
            ));
        }
        if !seen.insert(trimmed_lower.to_string()) {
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
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let ps_exe = std::env::var_os("SystemRoot")
        .filter(|v| !v.is_empty())
        .map(|sr| {
            PathBuf::from(sr)
                .join("System32")
                .join("WindowsPowerShell")
                .join("v1.0")
                .join("powershell.exe")
        })
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("powershell.exe"));
    let output = Command::new(ps_exe)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "New-Item -ItemType Junction -Path $env:AG_LINK_PATH -Value $env:AG_LINK_TARGET -ErrorAction Stop | Out-Null",
        ])
        .env("AG_LINK_PATH", link_path)
        .env("AG_LINK_TARGET", target_dir)
        .status()
        .map_err(|_| {
            ConfigError::new(
                "HOST_LINK_CREATE",
                "portable.host_dir_links",
                "无法调用 PowerShell 创建目录联接。",
            )
        })?;
    if !output.success() {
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

fn norm_path_cmp(path: &Path) -> String {
    let s = path.to_string_lossy();
    let stripped = s
        .strip_prefix(r"\\?\UNC\")
        .map(|tail| format!(r"\\{tail}"))
        .or_else(|| s.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| s.into_owned());
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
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
        std::env::var_os("AG_HOST_USERPROFILE")
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()))
            .map(PathBuf::from)
    });

    let home_norm = norm_path_cmp(home);
    let same_as_home = host_profile
        .as_deref()
        .is_some_and(|hp| norm_path_cmp(hp) == home_norm);

    for name in links {
        let link_path = home.join(name);
        let existing_is_link = is_reparse_or_symlink(&link_path);
        let Some(ref hp) = host_profile else {
            if existing_is_link {
                active_managed.push(name.clone());
            }
            warnings.push(format!("未检测到宿主 USERPROFILE，跳过目录联接：{name}"));
            continue;
        };
        if same_as_home {
            if existing_is_link {
                active_managed.push(name.clone());
            }
            warnings.push(format!(
                "宿主目录与便携主目录相同，已拒绝自引用联接：{name}"
            ));
            continue;
        }
        let target = hp.join(name);
        let target_is_dir = fs::metadata(&target).is_ok_and(|m| m.is_dir());
        if !target_is_dir {
            if existing_is_link {
                active_managed.push(name.clone());
            }
            warnings.push(format!("宿主目录不存在或不是目录，跳过联接：{name}"));
            continue;
        }
        if let Ok(meta) = fs::symlink_metadata(&link_path) {
            if existing_is_link {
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
