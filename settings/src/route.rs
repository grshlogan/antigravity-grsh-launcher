use crate::{ConfigError, Result, RouteBinding, Settings, atomic_write, hash_file, owned_path};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Private runtime data and the fingerprint of exactly the source bytes checked.
/// Never print `config` or raw parser errors; it can contain credentials.
pub struct CheckedRoute {
    pub config: Value,
    pub source_path: PathBuf,
    pub source_sha256: String,
}
pub fn checked_route(
    root: &Path,
    settings: &Settings,
    route: &RouteBinding,
) -> Result<CheckedRoute> {
    let base = crate::absolute(root, ".")?;
    let path = owned_path(root, &route.config)?;
    let relative = crate::config::relative_to_root(&base, &path)?
        .to_string_lossy()
        .replace('\\', "/");
    let profile = settings
        .proxy
        .profiles
        .iter()
        .find(|p| p.id == route.id)
        .cloned()
        .unwrap_or(crate::ProxyProfile {
            id: route.id.clone(),
            name: route.label.clone(),
            config: relative,
            target_group: "PROXY".into(),
        });
    let checked = crate::checked_proxy(root, settings, &profile).map_err(|mut error| {
        error.code = if error.code == "PROXY_PROFILE_MISSING" {
            "ROUTE_MISSING"
        } else {
            "ROUTE_UNSAFE"
        }
        .into();
        error
    })?;
    let source_path = checked.source_path;
    let source_sha256 = checked.source_sha256;
    let mut value = serde_json::to_value(checked.config)
        .map_err(|_| ConfigError::new("ROUTE_PARSE", "config", "无法规范化 YAML。"))?;
    if let Some(dns) = value.get_mut("dns").and_then(Value::as_object_mut) {
        dns.remove("listen");
    }
    let bad = |field: &str| ConfigError::new("ROUTE_UNSAFE", field, "代理配置结构无效。");
    // Runtime overrides are local-only. Source bytes (including credentials) remain untouched.
    for key in [
        "port",
        "socks-port",
        "mixed-port",
        "redir-port",
        "tproxy-port",
    ] {
        value[key] = json!(0);
    }
    value["mode"] = json!("rule");
    value["allow-lan"] = json!(false);
    value["bind-address"] = json!("127.0.0.1");
    value["ipv6"] = json!(false);
    value["tun"]["enable"] = json!(false);
    value["listeners"] = json!([
        {"name":"firefox","type":"socks","listen":"127.0.0.1","port":settings.proxy.firefox_port,"udp":true},
        {"name":"antigravity","type":"socks","listen":"127.0.0.1","port":settings.proxy.app_port,"udp":true}
    ]);
    let object = value.as_object_mut().ok_or_else(|| bad("route"))?;
    for key in [
        "external-controller",
        "external-controller-pipe",
        "external-controller-unix",
        "external-controller-tls",
        "external-doh-server",
        "secret",
    ] {
        object.remove(key);
    }
    Ok(CheckedRoute {
        config: value,
        source_path,
        source_sha256,
    })
}
pub fn build_route(root: &Path, settings: &Settings, route: &RouteBinding) -> Result<Value> {
    let checked = checked_route(root, settings, route)?;
    let bytes = serde_json::to_vec(&checked.config)
        .map_err(|_| ConfigError::new("ROUTE_WRITE", &route.id, "无法生成运行配置。"))?;
    let digest = crate::hash_bytes(&bytes);
    let path = owned_path(root, &settings.paths.runtime)?
        .join("configs")
        .join(format!("{}-{}.json", route.id, &digest[..16]));
    if !path.is_file() {
        atomic_write(&path, &bytes)?;
    }
    if hash_file(&path)? != digest {
        return Err(ConfigError::new(
            "RUNTIME_CHANGED",
            "route",
            "已有运行副本与预期内容不符；未覆盖它。",
        ));
    }
    Ok(
        json!({"config_path":path,"source_path":checked.source_path,"source_sha256":checked.source_sha256,"runtime_sha256":digest,"route":route,"direct_fallback_absent":true,"tun_disabled":true}),
    )
}
pub fn check_app(root: &Path, settings: &Settings) -> Result<()> {
    let app = owned_path(root, &settings.paths.app)?;
    let directory = app
        .parent()
        .ok_or_else(|| ConfigError::new("APP_PATH", "paths.app", "App 路径无父目录。"))?;
    for path in [
        app.clone(),
        directory.join("version.dll"),
        directory.join("config.json"),
    ] {
        if !path.is_file() {
            return Err(ConfigError::new(
                "COMPONENT_MISSING",
                "app",
                "App 或必要代理组件缺失。",
            ));
        }
    }
    let text = fs::read(directory.join("config.json"))
        .map_err(|_| ConfigError::new("APP_CONFIG", "app/config.json", "无法读取代理组件配置。"))?;
    let value: Value = serde_json::from_slice(&text)
        .map_err(|_| ConfigError::new("APP_CONFIG", "app/config.json", "代理组件 JSON 无效。"))?;
    let rules = &value["proxy_rules"];
    let routing = &rules["routing"];
    let direct_rules_safe = routing["rules"].as_array().is_some_and(|entries| {
        entries.iter().all(|r| {
            r["action"].as_str() != Some("direct")
                || (r["ip_cidrs_v4"] == json!(["127.0.0.0/8"])
                    && r.as_object().is_some_and(|m| {
                        m.keys()
                            .all(|k| ["name", "action", "ip_cidrs_v4"].contains(&k.as_str()))
                    }))
        })
    });
    if value["proxy"]["host"].as_str() != Some("127.0.0.1")
        || value["proxy"]["type"].as_str() != Some("socks5")
        || value["proxy"]["port"]
            .as_u64()
            .is_none_or(|p| p == 0 || p > 65535)
        || rules["dns_mode"].as_str() != Some("proxy")
        || rules["ipv6_mode"].as_str() != Some("block")
        || rules["udp_fallback"].as_str() != Some("block")
        || rules["allowed_ports"] != json!([])
        || routing["enabled"].as_bool() != Some(true)
        || routing["default_action"].as_str() != Some("proxy")
        || routing["use_default_private"].as_bool() != Some(false)
        || !direct_rules_safe
        || value["ui"]["client_hook"].as_bool() != Some(false)
    {
        return Err(ConfigError::new(
            "APP_CONFIG_UNSAFE",
            "app/config.json",
            "代理组件须使用本机 SOCKS5、代理 DNS、阻断 IPv6 和 UDP 直连；仅允许本机回环例外。",
        ));
    }
    Ok(())
}
