use crate::{ConfigError, IntegrityMode, Result, Settings, absolute, hash_file, owned_path};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
#[derive(Debug, Serialize)]
pub struct FileDifference {
    pub path: PathBuf,
    pub scope: String,
    pub mode: IntegrityMode,
    pub missing: bool,
    pub changed: bool,
    pub recorded_sha256: String,
    pub current_sha256: String,
}
pub fn component_files(root: &Path, settings: &Settings) -> Result<Vec<PathBuf>> {
    let app = owned_path(root, &settings.paths.app)?;
    let dir = app
        .parent()
        .ok_or_else(|| ConfigError::new("APP_PATH", "paths.app", "App 路径无效。"))?;
    let mut files = vec![
        dir.join("version.dll"),
        dir.join("config.json"),
        app.clone(),
        dir.join("resources/app.asar"),
    ];
    if settings.modules.langpack && settings.langpack.enabled {
        files.push(owned_path(root, &settings.paths.node)?);
        let langpack = owned_path(root, &settings.langpack.directory)?;
        for p in [
            "src/injector.js",
            "src/paths.mjs",
            "dict/base.zh-CN.json",
            "dict/config.json",
        ] {
            files.push(langpack.join(p));
        }
    }
    Ok(files)
}
pub fn read_trust(root: &Path) -> Result<Value> {
    let path = root.join(".local/file-trust.json");
    if !path.exists() {
        return Ok(json!({"schema_version":1,"files":{}}));
    }
    let text = fs::read(path)
        .map_err(|_| ConfigError::new("TRUST_INVALID", "trust", "无法读取信任清单。"))?;
    let value: Value = serde_json::from_slice(&text)
        .map_err(|_| ConfigError::new("TRUST_INVALID", "trust", "信任清单 JSON 损坏。"))?;
    if value["schema_version"] != 1 || !value["files"].is_object() {
        return Err(ConfigError::new(
            "TRUST_INVALID",
            "trust",
            "信任清单结构无效。",
        ));
    }
    Ok(value)
}
pub fn scan_integrity(
    root: &Path,
    settings: &Settings,
    scope: &str,
) -> Result<Vec<FileDifference>> {
    let trust = read_trust(root)?;
    let mut files = Vec::new();
    if ["routes", "all"].contains(&scope) {
        let paths: Vec<_> = if settings.proxy.profiles.is_empty() {
            settings.routes.iter().map(|r| r.config.as_str()).collect()
        } else {
            settings
                .proxy
                .profiles
                .iter()
                .map(|p| p.config.as_str())
                .collect()
        };
        for config in paths {
            files.push((absolute(root, config)?, "routes", settings.integrity.routes));
        }
    }
    if ["components", "all"].contains(&scope) {
        for file in component_files(root, settings)? {
            files.push((file, "components", settings.integrity.components));
        }
    }
    if !["routes", "components", "all"].contains(&scope) {
        return Err(ConfigError::new(
            "TRUST_SCOPE",
            "scope",
            "范围必须为 routes、components 或 all。",
        ));
    }
    files
        .into_iter()
        .map(|(path, scope, mode)| {
            let missing = !path.is_file();
            let current = if missing {
                String::new()
            } else {
                hash_file(&path)?
            };
            let old = trust["files"][path.to_string_lossy().as_ref()]["sha256"]
                .as_str()
                .unwrap_or_default()
                .to_owned();
            Ok(FileDifference {
                changed: old != current || old.is_empty(),
                path,
                scope: scope.into(),
                mode,
                missing,
                recorded_sha256: old,
                current_sha256: current,
            })
        })
        .collect()
}
/// Only called after the controller has completed required structural/static checks.
/// This does not assert any actual egress or protocol coverage.
pub fn prepared_trust(root: &Path, differences: &[FileDifference]) -> Result<Value> {
    let mut value = read_trust(root)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| ConfigError::new("CLOCK_INVALID", "time", "系统时间无效。"))?
        .as_secs();
    for file in differences {
        if file.missing {
            return Err(ConfigError::new(
                "COMPONENT_MISSING",
                "file",
                "缺失文件不能被信任。",
            ));
        }
        value["files"][file.path.to_string_lossy().as_ref()] = json!({"sha256":file.current_sha256,"evidence":"static_checked","network_verified":false,"updated_unix":now});
    }
    Ok(value)
}
