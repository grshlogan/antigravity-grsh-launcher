//! Project-owned proxy configuration reading. Never include source text in errors.
use crate::{ConfigError, ProxyProfile, Result, Settings, hash_bytes, owned_path};
use serde_yaml_ng::{Mapping, Value as Yaml};
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub const PROXY_SOURCE_LIMIT: u64 = 256 * 1024;
pub struct CheckedProxy {
    pub config: Yaml,
    pub source_path: PathBuf,
    pub source_sha256: String,
    pub bytes: Vec<u8>,
    pub target_group: String,
}
fn invalid(message: &str) -> ConfigError {
    ConfigError::new("PROXY_PROFILE_INVALID", "proxy.profiles", message)
}
pub fn read_proxy_source(root: &Path, profile: &ProxyProfile) -> Result<(PathBuf, Vec<u8>)> {
    let lexical = crate::config::proxy_relative_path(root, &profile.config, true)?;
    crate::profile::reject_reparse(root, &lexical)?;
    let path = owned_path(root, &profile.config)?;
    let file = fs::File::open(&path).map_err(|_| {
        ConfigError::new(
            "PROXY_PROFILE_MISSING",
            "config",
            "登记的 YAML 不存在或不可读。",
        )
    })?;
    if !file
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= PROXY_SOURCE_LIMIT)
    {
        return Err(ConfigError::new(
            "PROXY_PROFILE_TOO_LARGE",
            "config",
            "YAML 必须是最大 256 KiB 的普通文件。",
        ));
    }
    let mut bytes = Vec::new();
    file.take(PROXY_SOURCE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("无法读取 YAML。"))?;
    if bytes.len() as u64 > PROXY_SOURCE_LIMIT {
        return Err(invalid("YAML 超过读取上限。"));
    }
    Ok((path, bytes))
}
fn insecure(value: &Yaml) -> bool {
    match value {
        Yaml::Mapping(map) => map.iter().any(|(key, value)| {
            let normalized = key
                .as_str()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .replace('_', "-");
            normalized == "skip-cert-verify" && value.as_bool() != Some(false) || insecure(value)
        }),
        Yaml::Sequence(items) => items.iter().any(insecure),
        Yaml::Tagged(tag) => insecure(&tag.value),
        _ => false,
    }
}
fn safe_target(
    name: &str,
    config: &Yaml,
    visiting: &mut HashSet<String>,
    memo: &mut HashMap<String, bool>,
) -> bool {
    if ["DIRECT", "REJECT", "REJECT-DROP", "PASS", "COMPATIBLE"]
        .iter()
        .any(|value| name.eq_ignore_ascii_case(value))
    {
        return false;
    }
    if let Some(safe) = memo.get(name) {
        return *safe;
    }
    if !visiting.insert(name.into()) {
        return false;
    }
    let safe = if let Some(group) = config["proxy-groups"]
        .as_sequence()
        .and_then(|rows| rows.iter().find(|row| row["name"].as_str() == Some(name)))
    {
        (|| {
            let include_all = group["include-all"].as_bool() == Some(true);
            let has_provider = group["use"]
                .as_sequence()
                .is_some_and(|items| !items.is_empty())
                || group["include-all-providers"].as_bool() == Some(true)
                || (include_all
                    && config["proxy-providers"]
                        .as_mapping()
                        .is_some_and(|mapping| !mapping.is_empty()));
            if has_provider {
                return false;
            }
            let mut targets = Vec::new();
            if let Some(members) = group["proxies"].as_sequence() {
                for member in members {
                    let Some(name) = member.as_str() else {
                        return false;
                    };
                    targets.push(name);
                }
            }
            if include_all || group["include-all-proxies"].as_bool() == Some(true) {
                let Some(proxies) = config["proxies"].as_sequence() else {
                    return false;
                };
                for proxy in proxies {
                    let Some(name) = proxy["name"].as_str() else {
                        return false;
                    };
                    targets.push(name);
                }
            }
            !targets.is_empty()
                && targets
                    .into_iter()
                    .all(|name| safe_target(name, config, visiting, memo))
        })()
    } else {
        config["proxies"].as_sequence().is_some_and(|rows| {
            rows.iter().any(|proxy| {
                if proxy["name"].as_str() != Some(name) {
                    return false;
                }
                let Some(kind) = proxy["type"].as_str() else {
                    return false;
                };
                let normalized = kind.trim().to_ascii_lowercase().replace('_', "-");
                !normalized.is_empty()
                    && !["direct", "reject", "reject-drop", "pass", "compatible"]
                        .contains(&normalized.as_str())
            })
        })
    };
    visiting.remove(name);
    memo.insert(name.to_owned(), safe);
    safe
}
fn strip_dns_listener(config: &mut Yaml) {
    let dns_key = Yaml::from("dns");
    let listen_key = Yaml::from("listen");
    if let Some(dns) = config
        .as_mapping_mut()
        .and_then(|mapping| mapping.get_mut(&dns_key))
        .and_then(Yaml::as_mapping_mut)
    {
        dns.remove(&listen_key);
    }
}
pub fn checked_proxy(
    root: &Path,
    _settings: &Settings,
    profile: &ProxyProfile,
) -> Result<CheckedProxy> {
    let (path, bytes) = read_proxy_source(root, profile)?;
    let source_sha256 = hash_bytes(&bytes);
    let mut config: Yaml = serde_yaml_ng::from_slice(&bytes)
        .map_err(|_| invalid("YAML 语法无效，未返回原始配置内容。"))?;
    if !config.is_mapping() {
        return Err(invalid("YAML 顶层必须是对象。"));
    }
    if config["allow-lan"].as_bool() == Some(true)
        || config["allow-lan"].as_str().is_some()
        || config["bind-address"]
            .as_str()
            .is_some_and(|b| !["127.0.0.1", "::1", "localhost"].contains(&b))
        || (config
            .as_mapping()
            .is_some_and(|m| m.contains_key(Yaml::from("tun")))
            && !config["tun"].is_mapping())
        || config["tun"]["enable"].as_bool() == Some(true)
        || config["mode"]
            .as_str()
            .is_some_and(|s| !s.eq_ignore_ascii_case("rule"))
        || config["ipv6"].as_bool() == Some(true)
        || insecure(&config)
    {
        return Err(invalid("拒绝对局域网开放、TUN 接管或跳过证书验证的配置。"));
    }
    let rules = config["rules"]
        .as_sequence()
        .ok_or_else(|| invalid("缺少 rules。"))?;
    if rules.iter().enumerate().any(|(index, rule)| {
        rule.as_str().is_none_or(|text| {
            let mut pieces: Vec<_> = text.split(',').map(str::trim).collect();
            if pieces
                .last()
                .is_some_and(|v| v.eq_ignore_ascii_case("no-resolve"))
            {
                pieces.pop();
            }
            (pieces
                .first()
                .is_some_and(|kind| kind.eq_ignore_ascii_case("MATCH"))
                && index + 1 != rules.len())
                || pieces.last().is_some_and(|target| {
                    ["GLOBAL", "COMPATIBLE"]
                        .iter()
                        .any(|name| target.eq_ignore_ascii_case(name))
                })
        })
    }) {
        return Err(invalid("规则包含未受控的全局旁路或无效目标。"));
    }
    let final_rule = rules
        .last()
        .and_then(Yaml::as_str)
        .ok_or_else(|| invalid("缺少最终 MATCH 规则。"))?;
    let parts: Vec<_> = final_rule.split(',').map(str::trim).collect();
    let mut memo = HashMap::new();
    if parts.len() != 2
        || !parts[0].eq_ignore_ascii_case("MATCH")
        || !safe_target(parts[1], &config, &mut HashSet::new(), &mut memo)
    {
        return Err(invalid(
            "最终 MATCH 必须指向没有 DIRECT 或拒绝回退的已定义出口。",
        ));
    }
    let target = if profile.target_group.is_empty() {
        parts[1]
    } else {
        &profile.target_group
    }
    .to_owned();
    if !safe_target(&target, &config, &mut HashSet::new(), &mut memo) {
        return Err(invalid("目标组未定义、循环引用或包含直连/拒绝回退。"));
    }
    strip_dns_listener(&mut config);
    let map = config.as_mapping_mut().expect("checked mapping");
    map.retain(|key, _| {
        key.as_str().is_none_or(|name| {
            let name = name.to_ascii_lowercase();
            !name.starts_with("external-controller")
                && name != "external-doh-server"
                && name != "secret"
        })
    });
    map.insert(
        Yaml::from("tun"),
        Yaml::Mapping(Mapping::from_iter([(
            Yaml::from("enable"),
            Yaml::from(false),
        )])),
    );
    Ok(CheckedProxy {
        config,
        source_path: path,
        source_sha256,
        bytes,
        target_group: target,
    })
}
pub fn redact_yaml(value: &mut Yaml) {
    const KEYS: &[&str] = &[
        "uuid",
        "password",
        "public-key",
        "short-id",
        "secret",
        "token",
        "private-key",
        "preshared-key",
        "auth",
        "auth-str",
        "authentication",
        "username",
        "server",
        "servername",
        "sni",
        "host",
        "path",
        "url",
        "headers",
        "authorization",
        "cookie",
        "client-fingerprint",
        "certificate",
        "privatekey",
        "alpn",
        "key",
        "ca",
        "ca-str",
        "ip",
        "endpoint",
        "reserved",
        "psk",
    ];
    match value {
        Yaml::Mapping(map) => {
            for (key, value) in map.iter_mut() {
                let key = key
                    .as_str()
                    .unwrap_or_default()
                    .to_ascii_lowercase()
                    .replace('_', "-");
                if KEYS.contains(&key.as_str())
                    || key.contains("password")
                    || key.contains("passphrase")
                    || key.contains("protocol-param")
                    || key.contains("obfs-param")
                    || key.contains("token")
                    || key.contains("secret")
                    || key.ends_with("-key")
                    || key.ends_with("-url")
                {
                    *value = Yaml::from("[REDACTED]");
                } else {
                    redact_yaml(value);
                }
            }
        }
        Yaml::Sequence(items) => items.iter_mut().for_each(redact_yaml),
        Yaml::String(text) if text.contains("://") => *text = "[REDACTED URL]".into(),
        Yaml::Tagged(tag) => redact_yaml(&mut tag.value),
        _ => {}
    }
}
pub fn inspect_proxy(root: &Path, profile: &ProxyProfile) -> Result<serde_json::Value> {
    let (path, bytes) = read_proxy_source(root, profile)?;
    let mut value: Yaml =
        serde_yaml_ng::from_slice(&bytes).map_err(|_| invalid("YAML 语法无效，无法安全预览。"))?;
    redact_yaml(&mut value);
    let content = serde_yaml_ng::to_string(&value).map_err(|_| invalid("无法生成脱敏预览。"))?;
    Ok(
        serde_json::json!({"id":profile.id,"name":profile.name,"config":profile.config,"abs_path":path,"bytes":bytes.len(),"sha256":hash_bytes(&bytes),"redacted_content":content}),
    )
}
