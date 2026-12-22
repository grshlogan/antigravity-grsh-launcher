//! Read-only upstream update check against hardcoded GitHub Releases.
//! Never silently downloads or overwrites executables.

use crate::{ConfigError, Result, Settings, atomic_write, owned_path};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    cmp::Ordering,
    collections::BTreeMap,
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub const UPDATE_REPO_OWNER: &str = "grshlogan";
pub const UPDATE_REPO_NAME: &str = "antigravity-grsh-launcher";
pub const UPDATE_REPO: &str = "grshlogan/antigravity-grsh-launcher";
pub const UPDATE_API_URL: &str =
    "https://api.github.com/repos/grshlogan/antigravity-grsh-launcher/releases/latest";
pub const UPDATE_RELEASES_URL: &str =
    "https://github.com/grshlogan/antigravity-grsh-launcher/releases";
const UPDATE_HTML_URL_PREFIX: &str = "https://github.com/grshlogan/antigravity-grsh-launcher/";
const RELEASE_ASSET_ALLOWED_PREFIXES: &[&str] = &[
    "https://github.com/grshlogan/antigravity-grsh-launcher/",
    "https://objects.githubusercontent.com/",
    "https://release-assets.githubusercontent.com/",
];
const RELEASE_NOTES_MAX_BYTES: usize = 65_536;
const RELEASE_NOTES_TRUNCATED_SUFFIX: &str = "\n…(truncated)";
const UPDATE_STATUS_FILENAME: &str = "update-status.json";
const UPDATE_STATUS_MAX_BYTES: u64 = 1024 * 1024;
const GUI_CARGO_TOML: &str = include_str!("../../gui/Cargo.toml");

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNum(_)) => Ordering::Less,
            (Self::AlphaNum(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNum(a), Self::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => {
                    for (a, b) in self.pre.iter().zip(other.pre.iter()) {
                        let ord = a.cmp(b);
                        if ord != Ordering::Equal {
                            return ord;
                        }
                    }
                    self.pre.len().cmp(&other.pre.len())
                }
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn parse_numeric_no_leading_zero(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if s.len() > 1 && s.starts_with('0') {
        return None;
    }
    s.parse::<u64>().ok()
}

pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let trimmed = raw.trim();
    let stripped = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    if stripped.is_empty() {
        return None;
    }
    let without_build = match stripped.split_once('+') {
        Some((core, build)) => {
            if build.is_empty()
                || build.split('.').any(|part| {
                    part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return None;
            }
            core
        }
        None => stripped,
    };
    let (core, pre_str) = match without_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parse_numeric_no_leading_zero(parts.next()?)?;
    let minor = parse_numeric_no_leading_zero(parts.next()?)?;
    let patch = parse_numeric_no_leading_zero(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    let mut pre = Vec::new();
    if let Some(pre_raw) = pre_str {
        if pre_raw.is_empty() {
            return None;
        }
        for ident in pre_raw.split('.') {
            if ident.is_empty()
                || !ident
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            {
                return None;
            }
            if ident.bytes().all(|b| b.is_ascii_digit()) {
                pre.push(PreIdent::Numeric(parse_numeric_no_leading_zero(ident)?));
            } else {
                pre.push(PreIdent::AlphaNum(ident.to_string()));
            }
        }
    }
    Some(SemVer {
        major,
        minor,
        patch,
        pre,
    })
}

pub fn normalize_version_string(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
        .to_string()
}

pub fn is_newer_version(latest: &str, current: &str) -> Option<bool> {
    Some(parse_semver(latest)? > parse_semver(current)?)
}

pub fn current_app_version() -> String {
    let mut in_package = false;
    for line in GUI_CARGO_TOML.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_package = trimmed == "[package]";
            continue;
        }
        if in_package
            && let Some(rest) = trimmed.strip_prefix("version")
            && let Some(after_eq) = rest.trim_start().strip_prefix('=')
        {
            let value = after_eq.trim().trim_matches('"');
            if parse_semver(value).is_some() {
                return value.to_string();
            }
        }
    }
    env!("CARGO_PKG_VERSION").to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseAsset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ParsedRelease {
    pub latest_version: String,
    pub latest_tag: String,
    pub release_name: String,
    pub html_url: String,
    pub published_at: Option<String>,
    pub release_notes: String,
    pub release_notes_truncated: bool,
    pub assets: Vec<ReleaseAsset>,
    pub assets_sha256: BTreeMap<String, String>,
    pub update_available: bool,
    pub dismissed: bool,
}

fn truncate_utf8_notes(raw: &str) -> (String, bool) {
    if raw.len() <= RELEASE_NOTES_MAX_BYTES {
        return (raw.to_string(), false);
    }
    let limit = RELEASE_NOTES_MAX_BYTES.saturating_sub(RELEASE_NOTES_TRUNCATED_SUFFIX.len());
    let mut end = limit.min(raw.len());
    while end > 0 && !raw.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + RELEASE_NOTES_TRUNCATED_SUFFIX.len());
    out.push_str(&raw[..end]);
    out.push_str(RELEASE_NOTES_TRUNCATED_SUFFIX);
    (out, true)
}

fn parse_hex64(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(trimmed.to_ascii_lowercase())
    } else {
        None
    }
}

fn extract_sha256_map_from_text(text: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        let mut parts = trimmed.split_whitespace();
        let (Some(first), Some(second)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let Some(hash) = parse_hex64(first) {
            let name = second.trim_start_matches('*');
            if !name.is_empty() && name.len() <= 256 && !name.contains("..") {
                map.insert(name.to_string(), hash);
            }
        }
    }
    map
}

pub fn parse_github_release(
    body: &[u8],
    current_version: &str,
    dismissed_version: &str,
) -> Result<ParsedRelease> {
    let value: Value = serde_json::from_slice(body).map_err(|_| {
        ConfigError::new(
            "UPDATE_RESPONSE_INVALID",
            "update",
            "GitHub Release 响应不是有效 JSON。",
        )
    })?;
    let tag_name = value
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| parse_semver(s).is_some())
        .ok_or_else(|| {
            ConfigError::new(
                "UPDATE_RESPONSE_INVALID",
                "tag_name",
                "GitHub Release 缺少合法的 SemVer tag_name。",
            )
        })?;
    let html_url = value
        .get("html_url")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|u| u.starts_with(UPDATE_HTML_URL_PREFIX) && !u.chars().any(char::is_control))
        .ok_or_else(|| {
            ConfigError::new(
                "UPDATE_RESPONSE_INVALID",
                "html_url",
                "GitHub Release 页面链接不在硬编码仓库前缀内，已拒绝。",
            )
        })?;
    let release_name = value
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(tag_name)
        .chars()
        .take(200)
        .collect::<String>();
    let published_at = value
        .get("published_at")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64)
        .map(str::to_string);
    let raw_notes = value.get("body").and_then(Value::as_str).unwrap_or("");
    let mut assets_sha256 = extract_sha256_map_from_text(raw_notes);
    let (release_notes, release_notes_truncated) = truncate_utf8_notes(raw_notes);
    let mut assets = Vec::new();
    if let Some(items) = value.get("assets").and_then(Value::as_array) {
        for item in items.iter().take(64) {
            let Some(name) = item
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 256)
            else {
                continue;
            };
            let Some(url) = item
                .get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|u| {
                    !u.chars().any(char::is_control)
                        && RELEASE_ASSET_ALLOWED_PREFIXES
                            .iter()
                            .any(|prefix| u.starts_with(prefix))
                })
            else {
                continue;
            };
            let size = item.get("size").and_then(Value::as_u64).unwrap_or(0);
            let digest_sha = item
                .get("digest")
                .and_then(Value::as_str)
                .and_then(|d| d.strip_prefix("sha256:"))
                .and_then(parse_hex64);
            let sha256 = digest_sha.or_else(|| assets_sha256.get(name).cloned());
            if let Some(ref hash) = sha256 {
                assets_sha256.insert(name.to_string(), hash.clone());
            }
            assets.push(ReleaseAsset {
                name: name.to_string(),
                size,
                browser_download_url: url.to_string(),
                sha256,
            });
        }
    }
    let latest_version = normalize_version_string(tag_name);
    let update_available = is_newer_version(tag_name, current_version).unwrap_or(false);
    let dismissed = !dismissed_version.trim().is_empty()
        && normalize_version_string(dismissed_version) == latest_version;
    Ok(ParsedRelease {
        latest_version,
        latest_tag: tag_name.to_string(),
        release_name,
        html_url: html_url.to_string(),
        published_at,
        release_notes,
        release_notes_truncated,
        assets,
        assets_sha256,
        update_available,
        dismissed,
    })
}

pub(crate) fn system_exe(name: &str) -> Result<PathBuf> {
    let sysroot = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let exe = sysroot.join("System32").join(name);
    if !exe.is_file() {
        return Err(ConfigError::new(
            "SYSTEM_TOOL_MISSING",
            name,
            &format!("未找到系统内置工具 System32\\{name}。"),
        ));
    }
    Ok(exe)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NetworkRoute {
    Direct,
    CoreProxy(String),
    ConfiguredProxy(String),
}

impl NetworkRoute {
    pub(crate) fn label(&self) -> &'static str {
        match self {
            Self::Direct => "direct",
            Self::CoreProxy(_) => "core_socks5",
            Self::ConfiguredProxy(_) => "configured_proxy",
        }
    }

    pub(crate) fn proxy_url(&self) -> Option<&str> {
        match self {
            Self::Direct => None,
            Self::CoreProxy(u) | Self::ConfiguredProxy(u) => Some(u.as_str()),
        }
    }
}

pub(crate) fn resolve_network_route(
    network_mode: &str,
    proxy_url: &str,
    core_socks_proxy: Option<String>,
    proxy_required_code: &str,
) -> Result<NetworkRoute> {
    let trimmed_proxy = proxy_url.trim();
    match network_mode {
        "direct" => Ok(NetworkRoute::Direct),
        "auto" => {
            if let Some(core) = core_socks_proxy {
                Ok(NetworkRoute::CoreProxy(core))
            } else if !trimmed_proxy.is_empty() {
                Ok(NetworkRoute::ConfiguredProxy(trimmed_proxy.to_string()))
            } else {
                Ok(NetworkRoute::Direct)
            }
        }
        "proxy_only" => {
            if let Some(core) = core_socks_proxy {
                Ok(NetworkRoute::CoreProxy(core))
            } else if !trimmed_proxy.is_empty() {
                Ok(NetworkRoute::ConfiguredProxy(trimmed_proxy.to_string()))
            } else {
                Err(ConfigError::new(
                    proxy_required_code,
                    "network_mode",
                    "当前设置为仅走代理（proxy_only），但专用核心未运行且未配置 proxy_url。",
                ))
            }
        }
        _ => Err(ConfigError::new(
            "CONFIG_INVALID",
            "network_mode",
            "网络模式仅支持 auto、proxy_only 或 direct。",
        )),
    }
}

pub(crate) fn write_curl_proxy_config(
    state_dir: &Path,
    proxy_url: &str,
) -> Result<tempfile::NamedTempFile> {
    fs::create_dir_all(state_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "state", "无法建立状态目录。"))?;
    let mut cfg = tempfile::NamedTempFile::new_in(state_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "curl", "无法建立临时代理配置文件。"))?;
    // Escape backslashes and double quotes per curl config grammar so creds stay off CLI args.
    let escaped = proxy_url.replace('\\', "\\\\").replace('"', "\\\"");
    writeln!(cfg, "proxy = \"{escaped}\"")
        .and_then(|()| cfg.flush())
        .map_err(|_| ConfigError::new("FILE_WRITE", "curl", "无法写入临时代理配置文件。"))?;
    Ok(cfg)
}

fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

fn status_path(root: &Path, settings: &Settings) -> Result<PathBuf> {
    let path = owned_path(
        root,
        &Path::new(&settings.paths.state)
            .join(UPDATE_STATUS_FILENAME)
            .to_string_lossy(),
    )?;
    crate::profile::reject_reparse(root, &path)?;
    Ok(path)
}

fn default_status_value(current_version: &str, dismissed_version: &str) -> Value {
    json!({
        "schema_version": 1,
        "repo": UPDATE_REPO,
        "releases_url": UPDATE_RELEASES_URL,
        "current_version": current_version,
        "latest_version": null,
        "latest_tag": null,
        "release_name": null,
        "html_url": null,
        "published_at": null,
        "release_notes": "",
        "release_notes_truncated": false,
        "assets": [],
        "assets_sha256": {},
        "update_available": false,
        "dismissed_version": dismissed_version,
        "dismissed": false,
        "checked_at_ms": null,
        "network_route": null,
        "last_error": null,
        "cached": false
    })
}

fn read_status_raw(path: &Path) -> Option<Value> {
    use std::io::Read;
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(UPDATE_STATUS_MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > UPDATE_STATUS_MAX_BYTES {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok()
}

fn sync_status_fields(value: &mut Value, current_version: &str, dismissed_version: &str) {
    let Some(obj) = value.as_object_mut() else {
        return;
    };
    obj.insert("schema_version".into(), json!(1));
    obj.insert("repo".into(), json!(UPDATE_REPO));
    obj.insert("releases_url".into(), json!(UPDATE_RELEASES_URL));
    obj.insert("current_version".into(), json!(current_version));
    obj.insert("dismissed_version".into(), json!(dismissed_version));
    let latest_tag = obj
        .get("latest_tag")
        .and_then(Value::as_str)
        .or_else(|| obj.get("latest_version").and_then(Value::as_str));
    let update_available = latest_tag
        .and_then(|tag| is_newer_version(tag, current_version))
        .unwrap_or(false);
    let dismissed = !dismissed_version.trim().is_empty()
        && latest_tag.is_some_and(|tag| {
            normalize_version_string(tag) == normalize_version_string(dismissed_version)
        });
    obj.insert("update_available".into(), json!(update_available));
    obj.insert("dismissed".into(), json!(dismissed));
}

pub fn get_update_state(
    root: &Path,
    settings: &Settings,
    current_version_override: Option<&str>,
) -> Result<Value> {
    let current = current_version_override
        .filter(|s| parse_semver(s).is_some())
        .map(str::to_string)
        .unwrap_or_else(current_app_version);
    let path = status_path(root, settings)?;
    if let Some(mut value) = read_status_raw(&path)
        && value.is_object()
    {
        sync_status_fields(&mut value, &current, &settings.update.dismissed_version);
        if let Some(obj) = value.as_object_mut() {
            obj.insert("cached".into(), json!(true));
        }
        return Ok(value);
    }
    Ok(default_status_value(
        &current,
        &settings.update.dismissed_version,
    ))
}

fn sanitize_curl_error(stderr: &[u8], fallback: &str, proxy_url: Option<&str>) -> String {
    let text = String::from_utf8_lossy(stderr);
    let mut first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(fallback)
        .to_string();
    if let Some(raw_proxy) = proxy_url
        && !raw_proxy.is_empty()
    {
        let redacted = crate::redact_proxy_url(raw_proxy);
        first = first.replace(raw_proxy, &redacted);
        let rest = raw_proxy
            .split_once("://")
            .map(|(_, r)| r)
            .unwrap_or(raw_proxy);
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some((userinfo, _)) = authority.rsplit_once('@')
            && !userinfo.is_empty()
        {
            first = first.replace(userinfo, "***");
            if let Some((_, password)) = userinfo.split_once(':')
                && password.len() >= 3
            {
                first = first.replace(password, "***");
            }
        }
    }
    first.chars().take(240).collect()
}

fn persist_error_status(
    root: &Path,
    settings: &Settings,
    current_version: &str,
    network_route: Option<&str>,
    error: &ConfigError,
) {
    let Ok(path) = status_path(root, settings) else {
        return;
    };
    let mut value = read_status_raw(&path)
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            default_status_value(current_version, &settings.update.dismissed_version)
        });
    sync_status_fields(
        &mut value,
        current_version,
        &settings.update.dismissed_version,
    );
    if let Some(obj) = value.as_object_mut() {
        obj.insert("checked_at_ms".into(), json!(now_epoch_ms()));
        obj.insert("network_route".into(), json!(network_route));
        obj.insert(
            "last_error".into(),
            json!({
                "code": error.code,
                "message": error.message
            }),
        );
        obj.insert("cached".into(), json!(false));
    }
    if let Ok(bytes) = serde_json::to_vec_pretty(&value) {
        let _ = atomic_write(&path, &bytes);
    }
}

#[cfg(windows)]
fn check_app_update_inner(
    root: &Path,
    settings: &Settings,
    core_socks_proxy: Option<String>,
    force: bool,
    current_version_override: Option<&str>,
    endpoint: &str,
    https_only: bool,
) -> Result<Value> {
    let current = current_version_override
        .filter(|s| parse_semver(s).is_some())
        .map(str::to_string)
        .unwrap_or_else(current_app_version);
    let path = status_path(root, settings)?;
    if !force
        && let Some(mut cached) = read_status_raw(&path)
        && cached.is_object()
        && cached.get("last_error").is_none_or(Value::is_null)
        && cached.get("current_version").and_then(Value::as_str) == Some(current.as_str())
        && let Some(checked_ms) = cached.get("checked_at_ms").and_then(Value::as_u64)
    {
        let ttl_ms = settings
            .update
            .check_interval_hours
            .saturating_mul(3_600_000);
        let now = now_epoch_ms();
        if now >= checked_ms && now.saturating_sub(checked_ms) < ttl_ms {
            sync_status_fields(&mut cached, &current, &settings.update.dismissed_version);
            if let Some(obj) = cached.as_object_mut() {
                obj.insert("cached".into(), json!(true));
            }
            return Ok(cached);
        }
    }

    let route = match resolve_network_route(
        &settings.update.network_mode,
        &settings.update.proxy_url,
        core_socks_proxy,
        "UPDATE_PROXY_REQUIRED",
    ) {
        Ok(r) => r,
        Err(err) => {
            persist_error_status(root, settings, &current, None, &err);
            return Err(err);
        }
    };

    let state_dir = owned_path(root, &settings.paths.state)?;
    crate::profile::reject_reparse(root, &state_dir)?;
    let _proxy_cfg = match route.proxy_url() {
        Some(url) => Some(write_curl_proxy_config(&state_dir, url)?),
        None => None,
    };

    let curl = system_exe("curl.exe")?;
    let mut args = vec![
        "--silent".into(),
        "--show-error".into(),
        "--fail".into(),
        "--location".into(),
        "--max-redirs".into(),
        "5".into(),
        "--connect-timeout".into(),
        "8".into(),
        "--max-time".into(),
        "15".into(),
        "-H".into(),
        "Accept: application/vnd.github+json".into(),
        "-H".into(),
        "X-GitHub-Api-Version: 2022-11-28".into(),
        "-H".into(),
        format!("User-Agent: antigravity-grsh-launcher/{current}"),
    ];
    if https_only {
        args.extend([
            "--proto".into(),
            "=https".into(),
            "--proto-redir".into(),
            "=https".into(),
        ]);
    } else {
        args.extend([
            "--proto".into(),
            "=http,https".into(),
            "--proto-redir".into(),
            "=http,https".into(),
        ]);
    }
    if let Some(ref cfg) = _proxy_cfg {
        args.push("--config".into());
        args.push(cfg.path().to_string_lossy().into_owned());
    }
    args.push(endpoint.to_string());

    let output = match crate::win32::run_captured(
        &curl,
        &args,
        root,
        &[],
        std::time::Duration::from_secs(20),
        2 * 1024 * 1024,
        16 * 1024,
    ) {
        Ok(out) => out,
        Err(err) => {
            persist_error_status(root, settings, &current, Some(route.label()), &err);
            return Err(err);
        }
    };
    if output.exit_code != Some(0) || output.stdout_truncated {
        let detail = sanitize_curl_error(
            &output.stderr,
            "无法连接 GitHub Releases API。",
            route.proxy_url(),
        );
        let err = ConfigError::new(
            "UPDATE_CHECK_FAILED",
            "update",
            &format!("检查更新失败：{detail}"),
        );
        persist_error_status(root, settings, &current, Some(route.label()), &err);
        return Err(err);
    }

    let parsed =
        match parse_github_release(&output.stdout, &current, &settings.update.dismissed_version) {
            Ok(p) => p,
            Err(err) => {
                persist_error_status(root, settings, &current, Some(route.label()), &err);
                return Err(err);
            }
        };

    let status = json!({
        "schema_version": 1,
        "repo": UPDATE_REPO,
        "releases_url": UPDATE_RELEASES_URL,
        "current_version": current,
        "latest_version": parsed.latest_version,
        "latest_tag": parsed.latest_tag,
        "release_name": parsed.release_name,
        "html_url": parsed.html_url,
        "published_at": parsed.published_at,
        "release_notes": parsed.release_notes,
        "release_notes_truncated": parsed.release_notes_truncated,
        "assets": parsed.assets,
        "assets_sha256": parsed.assets_sha256,
        "update_available": parsed.update_available,
        "dismissed_version": settings.update.dismissed_version,
        "dismissed": parsed.dismissed,
        "checked_at_ms": now_epoch_ms(),
        "network_route": route.label(),
        "last_error": null,
        "cached": false
    });
    let bytes = serde_json::to_vec_pretty(&status)
        .map_err(|_| ConfigError::new("SERIALIZE", "update", "无法序列化更新状态。"))?;
    atomic_write(&path, &bytes)?;
    Ok(status)
}

#[cfg(windows)]
pub fn check_app_update(
    root: &Path,
    settings: &Settings,
    core_socks_proxy: Option<String>,
    force: bool,
    current_version_override: Option<&str>,
) -> Result<Value> {
    check_app_update_inner(
        root,
        settings,
        core_socks_proxy,
        force,
        current_version_override,
        UPDATE_API_URL,
        true,
    )
}

#[cfg(all(test, windows))]
pub fn check_app_update_with_endpoint_for_test(
    root: &Path,
    settings: &Settings,
    core_socks_proxy: Option<String>,
    force: bool,
    current_version_override: Option<&str>,
    endpoint: &str,
) -> Result<Value> {
    check_app_update_inner(
        root,
        settings,
        core_socks_proxy,
        force,
        current_version_override,
        endpoint,
        false,
    )
}

pub fn dismiss_update_version(root: &Path, settings: &Settings, version: &str) -> Result<Value> {
    let normalized = version.trim();
    if !crate::valid_version_tag(normalized) {
        return Err(ConfigError::new(
            "CONFIG_INVALID",
            "version",
            "版本号格式无效。",
        ));
    }
    let document = crate::editing_document(root, "update.dismissed_version", &json!(normalized))?;
    let config_path = root.join("config.toml");
    crate::profile::reject_reparse(root, &config_path)?;
    atomic_write(&config_path, document.as_bytes())?;

    let mut updated_settings = settings.clone();
    updated_settings.update.dismissed_version = normalized.to_string();
    let current = current_app_version();
    let path = status_path(root, &updated_settings)?;
    if let Some(mut status) = read_status_raw(&path)
        && status.is_object()
    {
        sync_status_fields(&mut status, &current, normalized);
        let bytes = serde_json::to_vec_pretty(&status)
            .map_err(|_| ConfigError::new("SERIALIZE", "update", "无法序列化更新状态。"))?;
        atomic_write(&path, &bytes)?;
        return Ok(status);
    }
    Ok(default_status_value(&current, normalized))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use std::thread;

    #[test]
    fn check_app_update_mock_server_caches_and_enforces_proxy_only() {
        let dir = tempfile::tempdir().unwrap();
        crate::initialize(dir.path()).unwrap();
        let mut settings = crate::load(dir.path()).unwrap().settings;

        // 1. proxy_only with no running core and empty proxy_url returns UPDATE_PROXY_REQUIRED.
        settings.update.network_mode = "proxy_only".into();
        settings.update.proxy_url.clear();
        let err = check_app_update_with_endpoint_for_test(
            dir.path(),
            &settings,
            None,
            true,
            Some("0.7.4"),
            "http://127.0.0.1:1/unused",
        )
        .unwrap_err();
        assert_eq!(err.code, "UPDATE_PROXY_REQUIRED");

        // 2. Spin up a local mock GitHub Releases endpoint and verify fetch + atomic write + caching.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_clone = Arc::clone(&hits);
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut req_buf = [0_u8; 4096];
            let _ = stream.read(&mut req_buf);
            hits_clone.fetch_add(1, Ordering::SeqCst);
            let body = serde_json::to_string(&json!({
                "tag_name": "v0.8.0",
                "name": "v0.8.0",
                "html_url": "https://github.com/grshlogan/antigravity-grsh-launcher/releases/tag/v0.8.0",
                "published_at": "2026-12-22T01:00:00Z",
                "body": "离线 mock 更新说明",
                "assets": []
            }))
            .unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();
        });

        settings.update.network_mode = "direct".into();
        let endpoint = format!("http://127.0.0.1:{}/releases/latest", addr.port());
        let first = check_app_update_with_endpoint_for_test(
            dir.path(),
            &settings,
            None,
            true,
            Some("0.7.4"),
            &endpoint,
        )
        .unwrap();
        server.join().unwrap();

        assert_eq!(first["latest_version"], "0.8.0");
        assert_eq!(first["update_available"], true);
        assert_eq!(first["cached"], false);
        assert_eq!(first["network_route"], "direct");
        assert!(dir.path().join("data/state/update-status.json").is_file());
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        // Second call with force=false returns cached status without hitting the server again.
        let second = check_app_update_with_endpoint_for_test(
            dir.path(),
            &settings,
            None,
            false,
            Some("0.7.4"),
            &endpoint,
        )
        .unwrap();
        assert_eq!(second["cached"], true);
        assert_eq!(second["latest_version"], "0.8.0");
        assert_eq!(hits.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn f10_sanitize_curl_error_redacts_proxy_password_containing_at() {
        let proxy = "http://alice:p@ss@secret@127.0.0.1:7890";
        let stderr =
            b"curl: (5) Could not resolve proxy: http://alice:p@ss@secret@127.0.0.1:7890\n";
        let sanitized = sanitize_curl_error(stderr, "fallback", Some(proxy));
        assert!(!sanitized.contains("p@ss@secret"), "{sanitized}");
        assert!(!sanitized.contains("alice"), "{sanitized}");
        assert!(sanitized.contains("***@127.0.0.1:7890"), "{sanitized}");

        let stderr_partial = b"auth rejected for password p@ss@secret on proxy";
        let sanitized_partial = sanitize_curl_error(stderr_partial, "fallback", Some(proxy));
        assert!(
            !sanitized_partial.contains("p@ss@secret"),
            "{sanitized_partial}"
        );
    }
}
