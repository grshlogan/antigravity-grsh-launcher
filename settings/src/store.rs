use crate::{ConfigError, Result, Settings, absolute, parse};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};
use toml_edit::{DocumentMut, Item};

pub fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn hash_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut file = File::open(path)
        .map_err(|_| ConfigError::new("FILE_MISSING", "file", "需要的文件不存在或不可读。"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0_u8; 65536];
    loop {
        let n = file
            .read(&mut buffer)
            .map_err(|_| ConfigError::new("FILE_READ", "file", "读取文件失败。"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buffer[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let dir = path
        .parent()
        .ok_or_else(|| ConfigError::new("FILE_WRITE", "path", "缺少父目录。"))?;
    fs::create_dir_all(dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "path", "无法建立目标目录。"))?;
    let mut file = tempfile::NamedTempFile::new_in(dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "path", "无法建立临时文件。"))?;
    file.write_all(bytes)
        .and_then(|()| file.as_file().sync_all())
        .map_err(|_| ConfigError::new("FILE_WRITE", "path", "无法写入临时文件。"))?;
    file.persist(path)
        .map_err(|_| ConfigError::new("FILE_WRITE", "path", "原子替换失败，原文件保留。"))?;
    Ok(())
}
pub fn control_lock(root: &Path, timeout_ms: u64) -> Result<File> {
    let dir = root.join(".local");
    fs::create_dir_all(&dir)
        .map_err(|_| ConfigError::new("CONTROL_BUSY", ".local", "无法访问控制锁目录。"))?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.share_mode(0);
        }
        if let Ok(file) = options.open(dir.join("control.lock"))
            && file.try_lock().is_ok()
        {
            return Ok(file);
        }
        if Instant::now() >= deadline {
            return Err(ConfigError::new(
                "CONTROL_BUSY",
                "control.lock",
                "另一项设置或启停操作正在执行。",
            ));
        }
        thread::sleep(Duration::from_millis(50));
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ResolvedSettings {
    pub settings: Settings,
    pub revision: String,
    pub config_path: PathBuf,
}
pub fn load(root: &Path) -> Result<ResolvedSettings> {
    let path = root.join("config.toml");
    let text = fs::read_to_string(&path).map_err(|_| {
        ConfigError::new(
            "CONFIG_MISSING",
            "config.toml",
            "未找到或无法读取配置文件；运行 init 迁移默认设置。",
        )
    })?;
    let mut settings = parse(&text)?;
    legacy_proxy_settings(root, &text, &mut settings)?;
    crate::ui_prefs::apply_legacy_panel_theme(root, &text, &mut settings);
    let settings = settings.resolved(root)?;
    Ok(ResolvedSettings {
        settings,
        revision: hash_bytes(text.as_bytes()),
        config_path: path,
    })
}
pub fn runtime_settings(root: &Path) -> Result<ResolvedSettings> {
    match load_runtime_snapshot(root)? {
        Some(value) => Ok(value),
        None => load(root),
    }
}
pub(crate) fn load_runtime_snapshot(root: &Path) -> Result<Option<ResolvedSettings>> {
    let path = root.join(".local/runtime-settings.json");
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => {
            return Err(ConfigError::new(
                "RUNTIME_READ",
                "runtime-settings",
                "启动快照不可读；未回退到请求配置。",
            ));
        }
    };
    let value: ResolvedSettings = serde_json::from_str(&text)
        .map_err(|_| ConfigError::new("RUNTIME_IDENTITY", "runtime-settings", "启动快照损坏。"))?;
    // Stopping uses the original identity, not the latest profile registration.
    for path in [
        &value.settings.paths.mihomo,
        &value.settings.paths.firefox,
        &value.settings.paths.app,
        &value.settings.paths.cli,
        &value.settings.paths.node,
        &value.settings.paths.state,
        &value.settings.paths.runtime,
        &value.settings.paths.logs,
        &value.settings.portable.home_dir,
    ] {
        crate::owned_path(root, path)?;
    }
    let ports = [
        value.settings.proxy.firefox_port,
        value.settings.proxy.app_port,
        value.settings.proxy.controller_port,
    ];
    if ports.iter().any(|p| *p < 1024)
        || ports
            .into_iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != 3
    {
        return Err(ConfigError::new(
            "RUNTIME_IDENTITY",
            "proxy",
            "启动快照端口无效。",
        ));
    }
    Ok(Some(value))
}
pub fn editing_document(root: &Path, key: &str, value: &Value) -> Result<String> {
    let text = fs::read_to_string(root.join("config.toml"))
        .map_err(|_| ConfigError::new("CONFIG_MISSING", "config.toml", "找不到配置文件。"))?;
    let mut doc = text
        .trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
        .map_err(|_| ConfigError::new("CONFIG_PARSE", "config.toml", "请先修复 TOML 语法。"))?;
    let parts = key.split('.').collect::<Vec<_>>();
    if parts
        .iter()
        .any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
        || ![
            "paths",
            "portable",
            "modules",
            "hotspot",
            "proxy",
            "monitor",
            "lifecycle",
            "langpack",
            "integrity",
            "firefox",
            "usage",
            "update",
            "bootstrap",
            "ui",
            "routes",
        ]
        .contains(&parts[0])
    {
        return Err(ConfigError::new("CONFIG_KEY", key, "不支持的设置键。"));
    }
    let mut node = doc.as_item_mut();
    for part in &parts[..parts.len() - 1] {
        if !node.is_table_like() {
            return Err(ConfigError::new(
                "CONFIG_KEY",
                key,
                "设置键不能穿过标量或数组。",
            ));
        }
        if node.get(part).is_none() {
            node[part] = Item::Table(toml_edit::Table::new());
        }
        node = &mut node[part];
    }
    if !node.is_table_like() {
        return Err(ConfigError::new(
            "CONFIG_KEY",
            key,
            "设置键不能穿过标量或数组。",
        ));
    }
    let wrapped = format!("value = {}", json_to_toml(value)?);
    let mut fragment = wrapped
        .parse::<DocumentMut>()
        .map_err(|_| ConfigError::new("CONFIG_VALUE", key, "无法转换为 TOML 值。"))?;
    let replacement = fragment
        .remove("value")
        .ok_or_else(|| ConfigError::new("CONFIG_VALUE", key, "缺少值。"))?;
    let last = parts[parts.len() - 1];
    let decor = node
        .get(last)
        .and_then(Item::as_value)
        .map(|v| v.decor().clone());
    node[last] = replacement;
    if let (Some(decor), Some(value)) = (decor, node[last].as_value_mut()) {
        *value.decor_mut() = decor;
    }
    let output = doc.to_string();
    parse(&output)?.validate(root)?;
    Ok(output)
}
fn json_to_toml(value: &Value) -> Result<String> {
    match value {
        Value::String(s) => Ok(serde_json::to_string(s)
            .map_err(|_| ConfigError::new("CONFIG_VALUE", "value", "无效字符串。"))?),
        Value::Number(n) => Ok(n.to_string()),
        Value::Bool(b) => Ok(b.to_string()),
        Value::Array(items) => Ok(format!(
            "[{}]",
            items
                .iter()
                .map(json_to_toml)
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        )),
        Value::Object(map) => Ok(format!(
            "{{ {} }}",
            map.iter()
                .map(|(k, v)| Ok(format!(
                    "{} = {}",
                    serde_json::to_string(k).unwrap_or_default(),
                    json_to_toml(v)?
                )))
                .collect::<Result<Vec<_>>>()?
                .join(", ")
        )),
        Value::Null => Err(ConfigError::new(
            "CONFIG_VALUE",
            "value",
            "TOML 不支持 null；使用明确的空字符串或空数组。",
        )),
    }
}
/// Migration only: legacy files cease to be the active source after initialization.
pub fn initialize(root: &Path) -> Result<ResolvedSettings> {
    let _guard = control_lock(root, 2000)?;
    if root.join("config.toml").exists() {
        let text = fs::read_to_string(root.join("config.toml"))
            .map_err(|_| ConfigError::new("CONFIG_MISSING", "config", "无法读取设置。"))?;
        let mut settings = parse(&text)?;
        if legacy_proxy_settings(root, &text, &mut settings)? {
            let document = proxy_document(
                root,
                &settings.proxy.profiles,
                &settings.proxy.selected_profile,
            )?;
            atomic_write(&root.join("config.toml"), document.as_bytes())?;
        }
        return load(root);
    }
    let mut settings = Settings::default();
    let catalog_path = root.join(".local/route-catalog.json");
    let catalog = fs::read_to_string(&catalog_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    if let Some(routes) = catalog.as_ref().and_then(|c| c["routes"].as_array()) {
        settings.routes = routes
            .iter()
            .map(|r| crate::RouteBinding {
                id: r["id"].as_str().unwrap_or_default().into(),
                first_hop: r["first_hop"].as_str().unwrap_or_default().into(),
                second_hop: r["second_hop"].as_str().unwrap_or_default().into(),
                label: r["label"].as_str().unwrap_or_default().into(),
                config: r["config"].as_str().unwrap_or_default().replace('\\', "/"),
                proxy_name: r["proxy_name"].as_str().unwrap_or_default().into(),
                expected_exit: r["expected_exit"].as_str().unwrap_or_default().into(),
            })
            .collect();
    }
    settings.proxy.profiles = legacy_profiles(root, &settings.routes)?;
    settings.proxy.selected_profile = legacy_selected(root, &settings)?.unwrap_or_default();
    settings.validate(root)?;
    let text = toml::to_string_pretty(&settings)
        .map_err(|_| ConfigError::new("CONFIG_SERIALIZE", "config.toml", "无法生成设置。"))?;
    let header = "# 本机设置。端口、路径和 profile 下次启动生效；轮询和网络超时重新读取。\n# 文件变化默认提示，不代表网络已验收。完整说明见 文档/运维/设置与配置目录.md。\n";
    let mut trust = json!({"schema_version":1,"files":{}});
    if let Some(routes) = catalog.as_ref().and_then(|c| c["routes"].as_array()) {
        for r in routes {
            if let (Some(config), Some(hash)) = (r["config"].as_str(), r["sha256"].as_str()) {
                let path = absolute(root, config)?.to_string_lossy().into_owned();
                trust["files"][path] =
                    json!({"sha256":hash,"evidence":"legacy_record","network_verified":false});
            }
        }
    }
    let manifest = root.join(".local/component-manifest.json");
    if let Some(files) = fs::read_to_string(&manifest)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v["files"].as_array().cloned())
    {
        for file in files {
            if let (Some(p), Some(h)) = (file["path"].as_str(), file["sha256"].as_str()) {
                let path = absolute(root, p)?.to_string_lossy().into_owned();
                trust["files"][path] =
                    json!({"sha256":h,"evidence":"legacy_record","network_verified":false});
            }
        }
    }
    atomic_write(
        &root.join(".local/file-trust.json"),
        &serde_json::to_vec_pretty(&trust)
            .map_err(|_| ConfigError::new("CONFIG_SERIALIZE", "trust", "无法迁移信任记录。"))?,
    )?;
    atomic_write(
        &root.join("config.toml"),
        format!("{header}{text}").as_bytes(),
    )?;
    // Legacy route selection is read during migration; new writes use proxy.selected_profile.
    load(root)
}

fn legacy_profiles(
    root: &Path,
    routes: &[crate::RouteBinding],
) -> Result<Vec<crate::ProxyProfile>> {
    routes
        .iter()
        .map(|route| {
            let absolute = crate::owned_path(root, &route.config)?;
            let base = crate::absolute(root, ".")?;
            let config = crate::config::relative_to_root(&base, &absolute)?
                .to_string_lossy()
                .replace('\\', "/");
            Ok(crate::ProxyProfile {
                id: route.id.clone(),
                name: route.label.clone(),
                config,
                target_group: "PROXY".into(),
            })
        })
        .collect()
}
fn legacy_selected(root: &Path, settings: &Settings) -> Result<Option<String>> {
    let local = root.join(".local/route-selection.json");
    let fallback = crate::owned_path(root, &settings.paths.state)?.join("route-selection.json");
    let path = if local.exists() { local } else { fallback };
    if !path.exists() {
        return Ok(settings.proxy.profiles.first().map(|p| p.id.clone()));
    }
    let value: Value = fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .ok_or_else(|| {
            ConfigError::new(
                "ROUTE_SELECTION",
                "route-selection",
                "旧选择损坏；未自动换出口。",
            )
        })?;
    settings
        .routes
        .iter()
        .find(|r| {
            value["schema_version"] == 1
                && value["first_hop"] == r.first_hop
                && value["second_hop"] == r.second_hop
        })
        .map(|r| Some(r.id.clone()))
        .ok_or_else(|| {
            ConfigError::new(
                "ROUTE_SELECTION",
                "route-selection",
                "旧选择没有匹配的已登记路线。",
            )
        })
}
pub(crate) fn legacy_proxy_settings(
    root: &Path,
    text: &str,
    settings: &mut Settings,
) -> Result<bool> {
    let doc = text
        .trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
        .map_err(|_| ConfigError::new("CONFIG_PARSE", "config", "配置语法错误。"))?;
    if doc.get("proxy").and_then(|v| v.get("profiles")).is_some() || doc.get("routes").is_none() {
        return Ok(false);
    }
    settings.proxy.profiles = legacy_profiles(root, &settings.routes)?;
    settings.proxy.selected_profile = legacy_selected(root, settings)?.unwrap_or_default();
    Ok(true)
}
pub(crate) fn proxy_document(
    root: &Path,
    profiles: &[crate::ProxyProfile],
    selected: &str,
) -> Result<String> {
    let text = fs::read_to_string(root.join("config.toml"))
        .map_err(|_| ConfigError::new("CONFIG_MISSING", "config", "无法读取设置。"))?;
    let mut doc = text
        .trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
        .map_err(|_| ConfigError::new("CONFIG_PARSE", "config", "配置语法错误。"))?;
    if doc.get("proxy").is_none() {
        doc["proxy"] = Item::Table(toml_edit::Table::new());
    }
    if !doc["proxy"].is_table_like() {
        return Err(ConfigError::new(
            "CONFIG_PARSE",
            "proxy",
            "proxy 必须是表。",
        ));
    }
    let apply = |table: &mut dyn toml_edit::TableLike, profile: &crate::ProxyProfile| {
        for (key, value) in [
            ("id", &profile.id),
            ("name", &profile.name),
            ("config", &profile.config),
            ("target_group", &profile.target_group),
        ] {
            crate::profile::set_string(table, key, value);
        }
    };
    let replacement = match doc["proxy"].get("profiles") {
        Some(Item::ArrayOfTables(old)) => {
            let mut tables = toml_edit::ArrayOfTables::new();
            for profile in profiles {
                let mut table = old
                    .iter()
                    .find(|t| t.get("id").and_then(Item::as_str) == Some(profile.id.as_str()))
                    .cloned()
                    .unwrap_or_default();
                apply(&mut table, profile);
                tables.push(table);
            }
            if tables.is_empty() {
                toml_edit::value(toml_edit::Array::new())
            } else {
                Item::ArrayOfTables(tables)
            }
        }
        old => {
            let mut array = old.and_then(Item::as_array).cloned().unwrap_or_default();
            let original = array.clone();
            array.clear();
            for profile in profiles {
                let mut value = original
                    .iter()
                    .find(|v| {
                        v.as_inline_table()
                            .and_then(|t| t.get("id"))
                            .and_then(toml_edit::Value::as_str)
                            == Some(profile.id.as_str())
                    })
                    .cloned()
                    .unwrap_or_else(
                        || toml_edit::Value::InlineTable(toml_edit::InlineTable::new()),
                    );
                let table = value.as_inline_table_mut().ok_or_else(|| {
                    ConfigError::new("CONFIG_INVALID", "proxy.profiles", "代理登记格式无效。")
                })?;
                apply(table, profile);
                array.push_formatted(value);
            }
            Item::Value(toml_edit::Value::Array(array))
        }
    };
    let table = doc["proxy"]
        .as_table_like_mut()
        .expect("checked proxy table");
    table.insert("profiles", replacement);
    crate::profile::set_string(table, "selected_profile", selected);
    let out = doc.to_string();
    parse(&out)?.validate(root)?;
    Ok(out)
}
