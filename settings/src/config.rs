use crate::{ConfigError, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    path::{Component, Path, PathBuf},
};

macro_rules! section {
    ($name:ident { $($field:ident: $ty:ty = $value:expr),* $(,)? }) => {
        #[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
        #[serde(default, deny_unknown_fields)]
        pub struct $name { $(pub $field: $ty),* }
        impl Default for $name { fn default() -> Self { Self { $($field: $value),* } } }
    };
}
section!(Paths {
    mihomo: String = "runtime/bin/mihomo.exe".into(),
    firefox: String = "runtime/firefox/firefox.exe".into(),
    app: String = "runtime/app/Antigravity.exe".into(),
    cli: String = "runtime/cli/agy.exe".into(),
    node: String = "runtime/bin/node.exe".into(),
    runtime: String = "data/state/proxy".into(),
    state: String = "data/state".into(),
    logs: String = "logs".into()
});
section!(Portable {
    enabled: bool = false,
    home_dir: String = "data/antigravity-home".into(),
    force_file_token_storage: bool = true,
    preserve_dev_toolchains: bool = true,
    inherit_git_config: bool = false,
    cli_force_auth_code: bool = true,
    restore_shell_host_home: bool = false,
    host_dir_links: Vec<String> = Vec::new()
});
section!(Modules {
    app: bool = true,
    hotspot: bool = false,
    firefox: bool = false,
    langpack: bool = true,
    usage: bool = true
});
section!(Update {
    auto_check: bool = true,
    check_interval_hours: u64 = 6,
    network_mode: String = "auto".into(),
    proxy_url: String = String::new(),
    dismissed_version: String = String::new()
});
section!(Bootstrap {
    network_mode: String = "auto".into(),
    proxy_url: String = String::new()
});
section!(Proxy {
    firefox_port: u16 = 7990,
    app_port: u16 = 7991,
    controller_port: u16 = 7992,
    profiles_dir: String = "data/proxy".into(),
    selected_profile: String = String::new(),
    profiles: Vec<ProxyProfile> = Vec::new()
});
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ProxyProfile {
    pub id: String,
    pub name: String,
    pub config: String,
    #[serde(default)]
    pub target_group: String,
}
section!(Hotspot {
    mode: String = "proxy".into(),
    normal_dns: String = "223.5.5.5".into(),
    ssid: String = "Antigravity-AP".into(),
    passphrase: String = String::new(),
    band: String = "auto".into(),
    tun_device: String = "HotspotTUN".into(),
    controller_port: u16 = 17992,
    fallback_mixed_port: u16 = 17995,
    enable_fallback_proxy: bool = true
});
impl Hotspot {
    pub fn public_value(&self) -> serde_json::Value {
        let mut value = serde_json::to_value(self).unwrap_or_default();
        value
            .as_object_mut()
            .expect("hotspot object")
            .remove("passphrase");
        value["passphrase_configured"] = serde_json::json!(!self.passphrase.is_empty());
        value
    }
}
section!(Monitor {
    status_interval_ms: u64 = 5000,
    metrics_interval_ms: u64 = 1000,
    connect_timeout_ms: u64 = 1000,
    request_timeout_ms: u64 = 2000,
    probe_url: String = "https://api.ipify.org".into(),
    probe_connect_timeout_ms: u64 = 8000,
    probe_timeout_ms: u64 = 20000
});
section!(Lifecycle {
    default_targets: Vec<String> = vec!["app".into()],
    start_timeout_ms: u64 = 30000, stop_timeout_ms: u64 = 15000,
    retry_interval_ms: u64 = 200, retries: u64 = 20, lock_timeout_ms: u64 = 2000,
    control_timeout_ms: u64 = 90000
});
section!(Langpack {
    enabled: bool = true,
    directory: String = "runtime/components/langpack/v1.13.0".into(),
    http_timeout_ms: u64 = 1500,
    command_timeout_ms: u64 = 2000,
    connect_timeout_ms: u64 = 2500,
    poll_interval_ms: u64 = 4000,
    heartbeat_timeout_ms: u64 = 15000,
    failure_limit: u64 = 3,
    stop_timeout_ms: u64 = 6000
});
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum IntegrityMode {
    Off,
    #[default]
    Warn,
    Strict,
}
section!(Integrity {
    routes: IntegrityMode = IntegrityMode::Warn,
    components: IntegrityMode = IntegrityMode::Warn,
    auto_sync: bool = false
});
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub id: String,
    pub name: String,
    pub path: String,
}
section!(Firefox {
    selected_profile: String = "default".into(), new_profiles_dir: String = "data/firefox-profiles".into(),
    profiles: Vec<Profile> = vec![Profile { id: "default".into(), name: "default".into(), path: "data/firefox-profiles/default".into() }]
});
fn default_share_budget_pct() -> f64 {
    100.0
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UsageAccount {
    pub id: String,
    pub label: String,
    pub tier: String,
    #[serde(default)]
    pub is_family_pool: bool,
    #[serde(default = "default_share_budget_pct")]
    pub share_budget_pct: f64,
    #[serde(default)]
    pub auto_match_fingerprint: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_weekly_pool_usd: Option<f64>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct UsagePriceOverride {
    pub model_pattern: String,
    pub input_per_m: f64,
    pub cache_write_per_m: f64,
    pub cache_read_per_m: f64,
    pub output_per_m: f64,
}
section!(Usage {
    enabled: bool = true,
    overlay_enabled: bool = true,
    overlay_slots: Vec<String> = vec![
        "ctx_pct".into(),
        "cache_pct".into(),
        "tps".into(),
        "ttft".into(),
        "account".into(),
        "family_share".into(),
    ],
    overlay_speed_mode: String = "e2e".into(),
    refresh_interval_ms: u64 = 5000,
    compact_warn_pct: u8 = 75,
    ttl_warn_sec: u64 = 300,
    ttl_override_sec: u64 = 0,
    usd_cny_rate: f64 = 7.20,
    quota_auto_cli: bool = false,
    quota_probe_interval_min: u64 = 5,
    active_account_id: String = String::new(),
    conversations_dir: String = String::new(),
    brain_dir: String = String::new(),
    data_dir: String = "data/usage".into(),
    accounts: Vec<UsageAccount> = Vec::new(),
    pricing_overrides: Vec<UsagePriceOverride> = Vec::new()
});
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RouteBinding {
    pub id: String,
    pub first_hop: String,
    pub second_hop: String,
    pub label: String,
    pub config: String,
    pub proxy_name: String,
    #[serde(default)]
    pub expected_exit: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub schema_version: u32,
    pub paths: Paths,
    pub portable: Portable,
    pub modules: Modules,
    pub proxy: Proxy,
    pub hotspot: Hotspot,
    pub monitor: Monitor,
    pub lifecycle: Lifecycle,
    pub langpack: Langpack,
    pub integrity: Integrity,
    pub firefox: Firefox,
    pub usage: Usage,
    pub update: Update,
    pub bootstrap: Bootstrap,
    pub ui: crate::UiPreferences,
    pub routes: Vec<RouteBinding>,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            paths: Paths::default(),
            portable: Portable::default(),
            modules: Modules::default(),
            proxy: Proxy::default(),
            hotspot: Hotspot::default(),
            monitor: Monitor::default(),
            lifecycle: Lifecycle::default(),
            langpack: Langpack::default(),
            integrity: Integrity::default(),
            firefox: Firefox::default(),
            usage: Usage::default(),
            update: Update::default(),
            bootstrap: Bootstrap::default(),
            ui: crate::UiPreferences::default(),
            routes: Vec::new(),
        }
    }
}

pub fn parse(text: &str) -> Result<Settings> {
    let clean = text.trim_start_matches('\u{feff}');
    toml::from_str(clean).map_err(|e| {
        let at = e
            .span()
            .map(|s| {
                clean.as_bytes()[..s.start.min(clean.len())]
                    .iter()
                    .filter(|b| **b == b'\n')
                    .count()
                    + 1
            })
            .unwrap_or(1);
        ConfigError::new(
            "CONFIG_PARSE",
            "config.toml",
            &format!("TOML 语法或字段类型错误，约第 {at} 行；未采用默认值覆盖错误。"),
        )
    })
}
pub fn id_valid(id: &str) -> bool {
    if id.is_empty()
        || id.len() > 64
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
    {
        return false;
    }
    let upper = id.to_ascii_uppercase();
    !matches!(upper.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        && !(upper.len() == 4
            && (upper.starts_with("COM") || upper.starts_with("LPT"))
            && (b'1'..=b'9').contains(&upper.as_bytes()[3]))
}
pub(crate) fn safe_string(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(|c| c.is_control() || c == '"')
}
pub fn valid_usage_fingerprint(fp: &str) -> bool {
    fp.len() == 16 && fp.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
pub fn valid_proxy_url(raw: &str) -> bool {
    if raw.is_empty() {
        return true;
    }
    if raw.len() > 512 || raw.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return false;
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https" | "socks5" | "socks5h") {
        return false;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return false;
    }
    let hostport = authority
        .rsplit_once('@')
        .map(|(_, hp)| hp)
        .unwrap_or(authority);
    if hostport.is_empty() {
        return false;
    }
    let is_bracketed_ipv6 = hostport.starts_with('[');
    let (host, port) = if let Some(after_bracket) = hostport.strip_prefix('[') {
        let Some((ipv6, tail)) = after_bracket.split_once(']') else {
            return false;
        };
        if ipv6.is_empty() || ipv6.parse::<std::net::Ipv6Addr>().is_err() {
            return false;
        }
        if tail.is_empty() {
            (ipv6, None)
        } else if let Some(p) = tail.strip_prefix(':') {
            (ipv6, Some(p))
        } else {
            return false;
        }
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        (h, Some(p))
    } else {
        (hostport, None)
    };
    if host.is_empty() || (!is_bracketed_ipv6 && host.contains(['[', ']', ':'])) {
        return false;
    }
    if let Some(port) = port
        && (port.is_empty()
            || !port.bytes().all(|b| b.is_ascii_digit())
            || !port.parse::<u16>().is_ok_and(|p| p > 0))
    {
        return false;
    }
    true
}
pub fn redact_proxy_url(raw: &str) -> String {
    if let Some((scheme, rest)) = raw.split_once("://") {
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let suffix = &rest[authority_end..];
        if let Some((_, hostport)) = authority.rsplit_once('@') {
            return format!("{scheme}://***@{hostport}{suffix}");
        }
        return raw.to_string();
    }
    let authority_end = raw.find(['/', '?', '#']).unwrap_or(raw.len());
    let authority = &raw[..authority_end];
    let suffix = &raw[authority_end..];
    if let Some((_, hostport)) = authority.rsplit_once('@') {
        return format!("***@{hostport}{suffix}");
    }
    raw.to_string()
}
pub fn valid_version_tag(raw: &str) -> bool {
    raw.is_empty()
        || (raw.len() <= 64
            && safe_string(raw)
            && raw
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+')))
}
pub fn absolute(root: &Path, value: &str) -> Result<PathBuf> {
    if !safe_string(value) {
        return Err(ConfigError::new(
            "PATH_INVALID",
            "path",
            "路径包含不允许的字符。",
        ));
    }
    let path = Path::new(value);
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let mut normalized = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(ConfigError::new("PATH_INVALID", "path", "路径越过根目录。"));
                }
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    // Resolve existing ancestors, so directory junctions cannot bypass ownership checks.
    let mut existing = normalized.as_path();
    let mut suffix = Vec::new();
    while fs::symlink_metadata(existing).is_err() {
        if let Some(name) = existing.file_name() {
            suffix.push(name.to_os_string());
        }
        existing = existing
            .parent()
            .ok_or_else(|| ConfigError::new("PATH_INVALID", "path", "路径没有有效父目录。"))?;
    }
    let mut canonical = fs::canonicalize(existing)
        .map_err(|_| ConfigError::new("PATH_INVALID", "path", "无法核对路径归属。"))?;
    for name in suffix.iter().rev() {
        canonical.push(name);
    }
    #[cfg(windows)]
    {
        canonical = strip_verbatim_prefix(canonical);
    }
    Ok(canonical)
}
/// Checks lexical project ownership without requiring the profile to exist.
/// Physical ownership and reparse points must be checked before filesystem use.
pub fn lexical_owned_path(root: &Path, value: &str) -> Result<PathBuf> {
    if !safe_string(value) {
        return Err(ConfigError::new(
            "PATH_INVALID",
            "path",
            "路径包含不允许的字符。",
        ));
    }
    let root = absolute(root, ".")?;
    let input = Path::new(value);
    let joined = if input.is_absolute() {
        input.to_path_buf()
    } else {
        root.join(input)
    };
    let mut path = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::ParentDir => {
                if !path.pop() {
                    return Err(ConfigError::new(
                        "PATH_OWNERSHIP",
                        "path",
                        "路径越过项目根目录。",
                    ));
                }
            }
            Component::CurDir => {}
            other => path.push(other.as_os_str()),
        }
    }
    check_project_relative(&relative_to_root(&root, &path)?)?;
    Ok(path)
}
pub fn owned_path(root: &Path, value: &str) -> Result<PathBuf> {
    let path = absolute(root, value)?;
    let root = absolute(root, ".")?;
    check_project_relative(&relative_to_root(&root, &path)?)?;
    Ok(path)
}
/// Both paths must already be normalized. Compare Windows spelling without a
/// case-sensitive strip_prefix fallback, then preserve the original suffix.
pub(crate) fn relative_to_root(root: &Path, path: &Path) -> Result<PathBuf> {
    let prefix = format!(
        "{}/",
        root.to_string_lossy()
            .replace('\\', "/")
            .trim_end_matches('/')
    )
    .to_ascii_lowercase();
    let text = path
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    if !text.starts_with(&prefix) {
        return Err(ConfigError::new(
            "PATH_OWNERSHIP",
            "path",
            "程序及运行数据必须位于本项目，不能接管其他应用。",
        ));
    }
    Ok(path.components().skip(root.components().count()).collect())
}
fn check_project_relative(relative: &Path) -> Result<()> {
    let relative = relative.to_string_lossy().replace('\\', "/").to_lowercase();
    if relative
        .split('/')
        .any(|part| part.ends_with([' ', '.']) || part.contains(':'))
        || ["sources", "ghost-test", "backups"]
            .contains(&relative.split('/').next().unwrap_or_default())
    {
        return Err(ConfigError::new(
            "PATH_OWNERSHIP",
            "path",
            "不可使用只读快照、备份或有歧义的目录。",
        ));
    }
    Ok(())
}
#[cfg(windows)]
fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn is_valid_normal_dns(raw: &str) -> bool {
    let value = raw.trim();
    if !(1..=256).contains(&value.len())
        || raw.chars().any(char::is_control)
        || value.chars().any(char::is_whitespace)
        || value.contains('@')
    {
        return false;
    }
    if value == "system" {
        return true;
    }
    let endpoint = value.strip_suffix("#DIRECT").unwrap_or(value);
    if endpoint.contains('#') {
        return false;
    }
    let Some((scheme, address)) = endpoint.split_once("://") else {
        return is_dns_authority(endpoint, false);
    };
    if !matches!(scheme, "udp" | "tcp" | "tls" | "https" | "quic") {
        return false;
    }
    let (authority, suffix) = address.split_at(address.find(['/', '?']).unwrap_or(address.len()));
    is_dns_authority(authority, true) && is_dns_uri_suffix(suffix)
}

fn is_dns_uri_suffix(suffix: &str) -> bool {
    let mut bytes = suffix.bytes();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            if !(0..2).all(|_| bytes.next().is_some_and(|c| c.is_ascii_hexdigit())) {
                return false;
            }
        } else if !b.is_ascii_alphanumeric() && !b"-._~!$&'()*+,;=:/?".contains(&b) {
            return false;
        }
    }
    true
}

// Cross-platform SSOT for the controlled hotspot sidecar TUN/DNS endpoints.
// Mihomo v1.19.34 ignores `tun.inet4-address` (`RawTun.Inet4Address` is commented out in
// config/config.go) and derives `general.Tun.Inet4Address` as `<fake-ip-range addr>/30`
// (defaulting to `198.18.0.1/16` -> `198.18.0.1/30` in both proxy and normal/redir-host modes).
// `component/fakeip/pool.go` (`New`) sets `gateway = hostAddr.Next()` (198.18.0.1),
// `first = gateway.Next().Next().Next()` (198.18.0.4), and `offset = first.Prev()` (198.18.0.3),
// so the entire `/30` (`198.18.0.0..=198.18.0.3`) is reserved and never allocated as fake-ip.
pub(crate) const HOTSPOT_TUN_IPV4: std::net::Ipv4Addr = std::net::Ipv4Addr::new(198, 18, 0, 1);
pub(crate) const HOTSPOT_TUN_DNS_PEER_IPV4: std::net::Ipv4Addr =
    std::net::Ipv4Addr::new(198, 18, 0, 2);
pub(crate) const HOTSPOT_TUN_IP: &str = "198.18.0.1";
pub(crate) const HOTSPOT_TUN_CIDR: &str = "198.18.0.1/30";
pub(crate) const HOTSPOT_TUN_DNS_PEER: &str = "198.18.0.2";
pub(crate) const HOTSPOT_FAKE_IP_RANGE: &str = "198.18.0.1/16";
#[cfg(test)]
pub(crate) const HOTSPOT_FAKE_IP_FIRST: std::net::Ipv4Addr = std::net::Ipv4Addr::new(198, 18, 0, 4);
pub(crate) const HOTSPOT_TUN_MTU: u16 = 1500;

fn is_dns_authority(authority: &str, uri: bool) -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr};

    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !authority.ends_with(']') => (host, Some(port)),
        _ => (authority, None),
    };
    if let Some(port) = port
        && (!port.bytes().all(|b| b.is_ascii_digit()) || !port.parse::<u16>().is_ok_and(|p| p > 0))
    {
        return false;
    }
    // Reject the sidecar's own endpoints, including IPv4-mapped IPv6 literals.
    let allowed = |ip: Ipv4Addr| ip != HOTSPOT_TUN_IPV4 && ip != HOTSPOT_TUN_DNS_PEER_IPV4;
    if let Ok(ip) = host.parse::<Ipv4Addr>() {
        return allowed(ip);
    }
    if !uri {
        return false;
    }
    if let Some(literal) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return literal
            .parse::<Ipv6Addr>()
            .is_ok_and(|ip| ip.to_ipv4_mapped().is_none_or(allowed));
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    name.len() <= 253
        && name.bytes().any(|b| b.is_ascii_alphabetic())
        && name.split('.').all(|label| {
            (1..=63).contains(&label.len())
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

impl Settings {
    pub fn validate(&self, root: &Path) -> Result<()> {
        let invalid =
            |field: &str, message: &str| ConfigError::new("CONFIG_INVALID", field, message);
        if self.schema_version != 1 {
            return Err(invalid("schema_version", "不支持的设置版本。"));
        }
        let ports = [
            self.proxy.firefox_port,
            self.proxy.app_port,
            self.proxy.controller_port,
            self.hotspot.controller_port,
            self.hotspot.fallback_mixed_port,
        ];
        if ports.iter().any(|p| *p < 1024) || ports.into_iter().collect::<HashSet<_>>().len() != 5 {
            return Err(invalid("proxy", "五个端口须互不相同且在 1024–65535。"));
        }
        if !is_valid_normal_dns(&self.hotspot.normal_dns) {
            return Err(invalid(
                "hotspot.normal_dns",
                "正常热点 DNS 须为 system、IPv4（可带端口）或支持的 DNS URI，不能指向热点自身。",
            ));
        }
        if !["proxy", "normal"].contains(&self.hotspot.mode.as_str())
            || !["auto", "2.4ghz", "5ghz"].contains(&self.hotspot.band.as_str())
            || self.hotspot.ssid.is_empty()
            || self.hotspot.ssid.len() > 32
            || self.hotspot.ssid.chars().any(char::is_control)
            || (!self.hotspot.passphrase.is_empty()
                && !(8..=63).contains(&self.hotspot.passphrase.len()))
            || !self
                .hotspot
                .passphrase
                .bytes()
                .all(|b| (32..=126).contains(&b))
            || self.hotspot.tun_device.is_empty()
            || !self
                .hotspot
                .tun_device
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(invalid(
                "hotspot",
                "热点模式、频段、SSID、口令长度或 TUN 名称无效。",
            ));
        }
        proxy_relative_path(root, &self.proxy.profiles_dir, false)?;
        let mut proxy_ids = HashSet::new();
        let mut proxy_paths = HashSet::new();
        for profile in &self.proxy.profiles {
            if !id_valid(&profile.id)
                || !proxy_ids.insert(profile.id.to_ascii_lowercase())
                || !safe_string(&profile.name)
                || (!profile.target_group.is_empty() && !safe_string(&profile.target_group))
            {
                return Err(invalid(
                    "proxy.profiles",
                    "代理配置 ID、名称或目标组无效、重复。",
                ));
            }
            let path = proxy_relative_path(root, &profile.config, true)?;
            if !proxy_paths.insert(path.to_string_lossy().to_ascii_lowercase()) {
                return Err(invalid(
                    "proxy.profiles",
                    "多个配置不能登记同一个 YAML 文件。",
                ));
            }
        }
        if !self.proxy.selected_profile.is_empty()
            && !self
                .proxy
                .profiles
                .iter()
                .any(|p| p.id == self.proxy.selected_profile)
        {
            return Err(invalid("proxy.selected_profile", "所选代理配置未登记。"));
        }
        for (key, value, min, max) in [
            (
                "monitor.status_interval_ms",
                self.monitor.status_interval_ms,
                500,
                300000,
            ),
            (
                "monitor.metrics_interval_ms",
                self.monitor.metrics_interval_ms,
                100,
                60000,
            ),
            (
                "monitor.connect_timeout_ms",
                self.monitor.connect_timeout_ms,
                100,
                60000,
            ),
            (
                "monitor.request_timeout_ms",
                self.monitor.request_timeout_ms,
                100,
                120000,
            ),
            (
                "monitor.probe_connect_timeout_ms",
                self.monitor.probe_connect_timeout_ms,
                100,
                120000,
            ),
            (
                "monitor.probe_timeout_ms",
                self.monitor.probe_timeout_ms,
                100,
                300000,
            ),
            (
                "lifecycle.start_timeout_ms",
                self.lifecycle.start_timeout_ms,
                1000,
                300000,
            ),
            (
                "lifecycle.stop_timeout_ms",
                self.lifecycle.stop_timeout_ms,
                1000,
                300000,
            ),
            (
                "lifecycle.retry_interval_ms",
                self.lifecycle.retry_interval_ms,
                50,
                10000,
            ),
            ("lifecycle.retries", self.lifecycle.retries, 1, 1000),
            (
                "lifecycle.lock_timeout_ms",
                self.lifecycle.lock_timeout_ms,
                100,
                60000,
            ),
            (
                "lifecycle.control_timeout_ms",
                self.lifecycle.control_timeout_ms,
                1000,
                900000,
            ),
            (
                "langpack.http_timeout_ms",
                self.langpack.http_timeout_ms,
                100,
                60000,
            ),
            (
                "langpack.command_timeout_ms",
                self.langpack.command_timeout_ms,
                100,
                60000,
            ),
            (
                "langpack.connect_timeout_ms",
                self.langpack.connect_timeout_ms,
                100,
                60000,
            ),
            (
                "langpack.poll_interval_ms",
                self.langpack.poll_interval_ms,
                250,
                60000,
            ),
            (
                "langpack.heartbeat_timeout_ms",
                self.langpack.heartbeat_timeout_ms,
                1000,
                300000,
            ),
            (
                "langpack.failure_limit",
                self.langpack.failure_limit,
                1,
                100,
            ),
            (
                "langpack.stop_timeout_ms",
                self.langpack.stop_timeout_ms,
                1000,
                60000,
            ),
            (
                "usage.refresh_interval_ms",
                self.usage.refresh_interval_ms,
                1000,
                300000,
            ),
            ("usage.ttl_warn_sec", self.usage.ttl_warn_sec, 30, 3600),
        ] {
            if !(min..=max).contains(&value) {
                return Err(invalid(key, &format!("数值须在 {min}–{max}。")));
            }
        }
        if self.usage.ttl_override_sec != 0 && !(60..=3600).contains(&self.usage.ttl_override_sec) {
            return Err(invalid(
                "usage.ttl_override_sec",
                "自定义缓存 TTL 须为 0（自动拟合）或 60–3600 秒。",
            ));
        }
        if self.usage.quota_probe_interval_min > 60 {
            return Err(invalid(
                "usage.quota_probe_interval_min",
                "后台定时额度探测间隔须为 0（关闭）或 1–60 分钟。",
            ));
        }
        if !(1..=100).contains(&self.usage.compact_warn_pct) {
            return Err(invalid("usage.compact_warn_pct", "数值须在 1–100。"));
        }
        if !self.usage.usd_cny_rate.is_finite()
            || self.usage.usd_cny_rate <= 0.0
            || self.usage.usd_cny_rate > 50.0
        {
            return Err(invalid(
                "usage.usd_cny_rate",
                "离线参考汇率须大于 0 且不超过 50。",
            ));
        }
        if !["e2e", "decode"].contains(&self.usage.overlay_speed_mode.as_str()) {
            return Err(invalid(
                "usage.overlay_speed_mode",
                "速度口径仅支持 e2e 或 decode。",
            ));
        }
        let mut seen_slots = HashSet::new();
        for slot in &self.usage.overlay_slots {
            if ![
                "ctx_pct",
                "cache_pct",
                "tps",
                "ttft",
                "account",
                "family_share",
            ]
            .contains(&slot.as_str())
                || !seen_slots.insert(slot.as_str())
            {
                return Err(invalid(
                    "usage.overlay_slots",
                    "胶囊槽位仅支持白名单项且不可重复。",
                ));
            }
        }
        if !self.usage.conversations_dir.is_empty() && !safe_string(&self.usage.conversations_dir) {
            return Err(invalid(
                "usage.conversations_dir",
                "只读会话目录路径包含不允许的字符。",
            ));
        }
        if !self.usage.brain_dir.is_empty() && !safe_string(&self.usage.brain_dir) {
            return Err(invalid(
                "usage.brain_dir",
                "只读 brain 目录路径包含不允许的字符。",
            ));
        }
        let mut usage_account_ids = HashSet::new();
        let mut usage_fingerprints = HashSet::new();
        for account in &self.usage.accounts {
            if !id_valid(&account.id)
                || account.id.eq_ignore_ascii_case("unattributed")
                || !usage_account_ids.insert(account.id.to_ascii_lowercase())
                || !safe_string(&account.label)
                || account.label.chars().count() > 64
                || !["pro", "ultra", "custom"].contains(&account.tier.as_str())
                || !account.share_budget_pct.is_finite()
                || !(0.0..=100.0).contains(&account.share_budget_pct)
            {
                return Err(invalid(
                    "usage.accounts",
                    "本地账号档案 ID、标签、套餐档位或份额上限无效、重复。",
                ));
            }
            if !account.auto_match_fingerprint.is_empty()
                && (!valid_usage_fingerprint(&account.auto_match_fingerprint)
                    || !usage_fingerprints.insert(account.auto_match_fingerprint.as_str()))
            {
                return Err(invalid(
                    "usage.accounts",
                    "本地账号自动识别指纹须为 16 位小写十六进制 SHA-256 前缀且不可重复。",
                ));
            }
            if let Some(pool_usd) = account.manual_weekly_pool_usd
                && (!pool_usd.is_finite() || pool_usd <= 0.0 || pool_usd > 1_000_000.0)
            {
                return Err(invalid(
                    "usage.accounts",
                    "手动参考周池等效 API 美元须在 0–1,000,000 之间且为有限正数。",
                ));
            }
        }
        if !self.usage.active_account_id.is_empty()
            && !self
                .usage
                .accounts
                .iter()
                .any(|a| a.id == self.usage.active_account_id)
        {
            return Err(invalid(
                "usage.active_account_id",
                "所选激活账号未登记在本地账号档案中。",
            ));
        }
        if !(1..=168).contains(&self.update.check_interval_hours) {
            return Err(invalid(
                "update.check_interval_hours",
                "更新检查间隔须在 1–168 小时。",
            ));
        }
        if !["auto", "proxy_only", "direct"].contains(&self.update.network_mode.as_str()) {
            return Err(invalid(
                "update.network_mode",
                "更新检查网络模式仅支持 auto、proxy_only 或 direct。",
            ));
        }
        if !valid_proxy_url(&self.update.proxy_url) {
            return Err(invalid(
                "update.proxy_url",
                "更新检查代理地址须为空或合法的 http/https/socks5/socks5h URL。",
            ));
        }
        if !valid_version_tag(&self.update.dismissed_version) {
            return Err(invalid(
                "update.dismissed_version",
                "已忽略版本号格式无效。",
            ));
        }
        if !["auto", "proxy_only", "direct"].contains(&self.bootstrap.network_mode.as_str()) {
            return Err(invalid(
                "bootstrap.network_mode",
                "组件拉取网络模式仅支持 auto、proxy_only 或 direct。",
            ));
        }
        if !valid_proxy_url(&self.bootstrap.proxy_url) {
            return Err(invalid(
                "bootstrap.proxy_url",
                "组件拉取代理地址须为空或合法的 http/https/socks5/socks5h URL。",
            ));
        }
        self.ui.validate()?;
        crate::portable_shell::validate_host_dir_links(&self.portable.host_dir_links)?;
        for price in &self.usage.pricing_overrides {
            if !safe_string(&price.model_pattern)
                || price.model_pattern.chars().count() > 128
                || [
                    price.input_per_m,
                    price.cache_write_per_m,
                    price.cache_read_per_m,
                    price.output_per_m,
                ]
                .iter()
                .any(|v| !v.is_finite() || *v < 0.0)
            {
                return Err(invalid(
                    "usage.pricing_overrides",
                    "离线参考价目模型匹配式或单价无效（单价须为非负有限数）。",
                ));
            }
        }
        if self.monitor.request_timeout_ms < self.monitor.connect_timeout_ms
            || self.monitor.probe_timeout_ms < self.monitor.probe_connect_timeout_ms
        {
            return Err(invalid("monitor", "总超时不能短于连接超时。"));
        }
        if self.langpack.heartbeat_timeout_ms <= self.langpack.poll_interval_ms {
            return Err(invalid(
                "langpack.heartbeat_timeout_ms",
                "心跳过期时间须长于轮询间隔。",
            ));
        }
        if !self.monitor.probe_url.starts_with("https://")
            || self.monitor.probe_url.contains('@')
            || self.monitor.probe_url.chars().any(char::is_control)
        {
            return Err(invalid(
                "monitor.probe_url",
                "出口检查地址必须是无凭据的 HTTPS 地址。",
            ));
        }
        for target in &self.lifecycle.default_targets {
            if !["app", "firefox"].contains(&target.as_str()) {
                return Err(invalid(
                    "lifecycle.default_targets",
                    "仅支持 app 和 firefox；空列表仅启动核心。",
                ));
            }
        }
        for value in [
            &self.paths.mihomo,
            &self.paths.app,
            &self.paths.cli,
            &self.paths.node,
            &self.paths.runtime,
            &self.paths.state,
            &self.paths.logs,
            &self.portable.home_dir,
            &self.langpack.directory,
            &self.usage.data_dir,
        ] {
            owned_path(root, value)?;
        }
        let portable_lexical = lexical_owned_path(root, &self.portable.home_dir)?;
        crate::profile::reject_reparse(root, &portable_lexical)?;
        check_firefox_binary_fence(root, &self.paths.firefox)?;
        check_firefox_profile_fence(
            root,
            &self.firefox.new_profiles_dir,
            "firefox.new_profiles_dir",
            true,
        )?;
        let mut names = HashSet::new();
        let mut paths = HashSet::new();
        for profile in &self.firefox.profiles {
            if !id_valid(&profile.id)
                || !names.insert(profile.id.to_ascii_lowercase())
                || !safe_string(&profile.name)
            {
                return Err(invalid("firefox.profiles", "profile ID 或名称无效、重复。"));
            }
            let path = check_firefox_profile_fence(root, &profile.path, "firefox.profiles", false)?;
            if !paths.insert(path.to_string_lossy().to_ascii_lowercase()) {
                return Err(invalid(
                    "firefox.profiles",
                    "多个 profile 不能指向同一目录。",
                ));
            }
        }
        if !(self.firefox.profiles.is_empty() && self.firefox.selected_profile.is_empty())
            && !self
                .firefox
                .profiles
                .iter()
                .any(|profile| profile.id == self.firefox.selected_profile)
        {
            return Err(invalid("firefox.selected_profile", "所选 profile 未登记。"));
        }
        let mut ids = HashSet::new();
        let mut pairs = HashSet::new();
        for route in &self.routes {
            if !id_valid(&route.id)
                || !ids.insert(route.id.to_ascii_lowercase())
                || !pairs.insert((route.first_hop.clone(), route.second_hop.clone()))
                || route.first_hop != "xhttp-reality-vless"
                || !["ss2022", "none"].contains(&route.second_hop.as_str())
                || !safe_string(&route.label)
                || !safe_string(&route.proxy_name)
            {
                return Err(invalid("routes", "链路标识、组合或节点名称无效。"));
            }
            owned_path(root, &route.config)?;
            if !route.expected_exit.is_empty()
                && route.expected_exit.parse::<std::net::IpAddr>().is_err()
            {
                return Err(invalid("routes.expected_exit", "预期出口应为空或合法 IP。"));
            }
        }
        Ok(())
    }
    pub fn resolved(&self, root: &Path) -> Result<Self> {
        self.validate(root)?;
        let mut s = self.clone();
        for p in [
            &mut s.paths.mihomo,
            &mut s.paths.firefox,
            &mut s.paths.app,
            &mut s.paths.cli,
            &mut s.paths.node,
            &mut s.paths.runtime,
            &mut s.paths.state,
            &mut s.paths.logs,
            &mut s.portable.home_dir,
            &mut s.langpack.directory,
            &mut s.firefox.new_profiles_dir,
            &mut s.usage.data_dir,
        ] {
            *p = owned_path(root, p)?.to_string_lossy().into_owned();
        }
        for profile in &mut s.firefox.profiles {
            profile.path = lexical_owned_path(root, &profile.path)?
                .to_string_lossy()
                .into_owned();
        }
        for route in &mut s.routes {
            route.config = owned_path(root, &route.config)?
                .to_string_lossy()
                .into_owned();
        }
        Ok(s)
    }
}

fn firefox_fence_error(field: &str, message: &str) -> ConfigError {
    ConfigError::new("FIREFOX_PATH_OUTSIDE_FENCE", field, message)
}

/// Enforces the strict project fence for the Firefox executable (`runtime/firefox/`,
/// or legacy `firefox/app/` only when that legacy location already exists on disk).
pub fn check_firefox_binary_fence(root: &Path, value: &str) -> Result<PathBuf> {
    let root_abs = absolute(root, ".")
        .map_err(|_| firefox_fence_error("paths.firefox", "无法解析项目根目录。"))?;
    let lexical = lexical_owned_path(&root_abs, value).map_err(|_| {
        firefox_fence_error(
            "paths.firefox",
            "Firefox 可执行文件必须位于项目受控目录 runtime/firefox/ 内。",
        )
    })?;
    let rel = relative_to_root(&root_abs, &lexical)
        .map_err(|_| firefox_fence_error("paths.firefox", "Firefox 可执行文件越出项目根目录。"))?
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let in_runtime = rel.starts_with("runtime/firefox/") && rel.len() > "runtime/firefox/".len();
    let in_legacy = rel.starts_with("firefox/app/")
        && rel.len() > "firefox/app/".len()
        && (lexical.exists() || root_abs.join("firefox/app").is_dir());
    if !in_runtime && !in_legacy {
        return Err(firefox_fence_error(
            "paths.firefox",
            "Firefox 可执行文件必须位于 runtime/firefox/（或已存在的历史目录 firefox/app/）内。",
        ));
    }
    crate::profile::reject_reparse(&root_abs, &lexical).map_err(|_| {
        firefox_fence_error(
            "paths.firefox",
            "Firefox 可执行文件路径不能经过符号链接或目录联接。",
        )
    })?;
    owned_path(&root_abs, value).map_err(|_| {
        firefox_fence_error(
            "paths.firefox",
            "Firefox 可执行文件解析后越出项目受控目录。",
        )
    })
}

/// Enforces the strict project fence for Firefox profile directories (`data/firefox-profiles/`,
/// or legacy `firefox/profiles/` only when already present on disk).
pub fn check_firefox_profile_fence(
    root: &Path,
    value: &str,
    field: &str,
    allow_base_dir: bool,
) -> Result<PathBuf> {
    let root_abs =
        absolute(root, ".").map_err(|_| firefox_fence_error(field, "无法解析项目根目录。"))?;
    let lexical = lexical_owned_path(&root_abs, value).map_err(|_| {
        firefox_fence_error(
            field,
            "Firefox 配置目录必须位于项目受控目录 data/firefox-profiles/ 内。",
        )
    })?;
    let rel = relative_to_root(&root_abs, &lexical)
        .map_err(|_| firefox_fence_error(field, "Firefox 配置目录越出项目根目录。"))?
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let rel = rel.trim_end_matches('/');
    let in_new = (allow_base_dir && rel == "data/firefox-profiles")
        || (rel.starts_with("data/firefox-profiles/")
            && rel.len() > "data/firefox-profiles/".len());
    let in_legacy = ((allow_base_dir && rel == "firefox/profiles")
        || (rel.starts_with("firefox/profiles/") && rel.len() > "firefox/profiles/".len()))
        && (lexical.exists() || root_abs.join("firefox/profiles").is_dir());
    if !in_new && !in_legacy {
        return Err(firefox_fence_error(
            field,
            "Firefox 配置目录必须位于 data/firefox-profiles/（或已存在的历史目录 firefox/profiles/）内。",
        ));
    }
    crate::profile::reject_reparse(&root_abs, &lexical)
        .map_err(|_| firefox_fence_error(field, "Firefox 配置目录不能经过符号链接或目录联接。"))?;
    owned_path(&root_abs, value)
        .map_err(|_| firefox_fence_error(field, "Firefox 配置目录解析后越出项目受控目录。"))
}

pub(crate) fn proxy_relative_path(root: &Path, value: &str, yaml: bool) -> Result<PathBuf> {
    let input = Path::new(value);
    if input.is_absolute()
        || input.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::Prefix(_) | Component::RootDir
            )
        })
        || (yaml
            && !input.extension().is_some_and(|ext| {
                ext.eq_ignore_ascii_case("yaml") || ext.eq_ignore_ascii_case("yml")
            }))
    {
        return Err(ConfigError::new(
            "PROXY_PROFILE_PATH",
            "config",
            "代理配置必须使用项目内相对 YAML 路径。",
        ));
    }
    lexical_owned_path(root, value)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    #[test]
    fn r03_verbatim_unc_prefix_preserves_network_root_without_io() {
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\UNC\server\share\中文")),
            PathBuf::from(r"\\server\share\中文")
        );
        assert_eq!(
            strip_verbatim_prefix(PathBuf::from(r"\\?\E:\project\file")),
            PathBuf::from(r"E:\project\file")
        );
    }
}

#[cfg(test)]
mod path_case_tests {
    use super::*;

    #[test]
    fn r04_relative_path_folds_only_ascii_case() {
        let root = Path::new("C:/Root/Σ");
        assert_eq!(
            relative_to_root(root, Path::new("c:/ROOT/Σ/目录/File.txt")).unwrap(),
            PathBuf::from("目录/File.txt")
        );
        for (root, path) in [
            ("C:/Root/Σ", "C:/Root/σ/file"),
            ("C:/Root/İ", "C:/Root/i\u{307}/file"),
        ] {
            assert_eq!(
                relative_to_root(Path::new(root), Path::new(path))
                    .unwrap_err()
                    .code,
                "PATH_OWNERSHIP"
            );
        }
    }
}
