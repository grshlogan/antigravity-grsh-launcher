use crate::{
    ConfigError, Profile, Result, Settings, absolute, id_valid, lexical_owned_path, owned_path,
    parse,
};
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{ArrayOfTables, DocumentMut, Item, Table, TableLike, Value};

#[derive(Debug, Serialize)]
pub struct ProfileRenamePlan {
    pub document: String,
    pub source_path: PathBuf,
    pub target_path: PathBuf,
    pub old_id: String,
}
#[derive(Debug, Serialize)]
pub struct ProfileHealth {
    pub exists: bool,
    pub owner_valid: bool,
    pub issue_code: String,
    pub issue_message: String,
}

/// Check every lexical ancestor before canonicalization, so a junction is never hidden.
pub(crate) fn reject_reparse(root: &Path, path: &Path) -> Result<()> {
    let root = absolute(root, ".")?;
    let path = lexical_owned_path(&root, &path.to_string_lossy())?;
    for ancestor in path.ancestors().take_while(|ancestor| {
        #[cfg(windows)]
        {
            !crate::win32::same_path(ancestor, &root)
        }
        #[cfg(not(windows))]
        {
            *ancestor != root
        }
    }) {
        let metadata = match fs::symlink_metadata(ancestor) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                return Err(ConfigError::new(
                    "PROFILE_NOT_OWNED",
                    "path",
                    "无法核对目录归属。",
                ));
            }
        };
        let reparse = metadata.file_type().is_symlink();
        #[cfg(windows)]
        let reparse = {
            use std::os::windows::fs::MetadataExt;
            reparse || metadata.file_attributes() & 0x400 != 0
        };
        if reparse {
            return Err(ConfigError::new(
                "PROFILE_NOT_OWNED",
                "path",
                "目录或归属标记不能经过符号链接或目录联接。",
            ));
        }
    }
    Ok(())
}
pub(crate) fn check_profile_owner(root: &Path, path: &Path) -> Result<()> {
    reject_reparse(root, path)?;
    owned_path(root, &path.to_string_lossy())?;
    if !path.is_dir() {
        return Err(ConfigError::new(
            "PROFILE_DIR_MISSING",
            "path",
            "配置目录不存在。可删除登记或重定向到本项目目录。",
        ));
    }
    let marker = path.join(".ag-profile-owner.json");
    reject_reparse(root, &marker)?;
    if !marker.is_file() {
        return Err(ConfigError::new(
            "PROFILE_OWNER_MISSING",
            "path",
            "配置目录缺少项目归属标记。",
        ));
    }
    let value = fs::read(&marker)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    let expected = absolute(root, ".")?;
    if !value
        .as_ref()
        .and_then(|value| value["project_root"].as_str())
        .is_some_and(|owner| {
            owner
                .replace('/', "\\")
                .eq_ignore_ascii_case(&expected.to_string_lossy().replace('/', "\\"))
        })
    {
        return Err(ConfigError::new(
            "PROFILE_NOT_OWNED",
            "path",
            "配置目录归属标记损坏或不属于本项目。",
        ));
    }
    Ok(())
}
pub fn profile_health(root: &Path, profile: &Profile) -> ProfileHealth {
    let path = lexical_owned_path(root, &profile.path);
    let exists = path.as_ref().is_ok_and(|p| p.is_dir());
    match path.and_then(|p| check_profile_owner(root, &p)) {
        Ok(()) => ProfileHealth {
            exists,
            owner_valid: true,
            issue_code: String::new(),
            issue_message: String::new(),
        },
        Err(error) => ProfileHealth {
            exists,
            owner_valid: false,
            issue_code: if ["PROFILE_DIR_MISSING", "PROFILE_OWNER_MISSING"]
                .contains(&error.code.as_str())
            {
                error.code
            } else {
                "PROFILE_NOT_OWNED".into()
            },
            issue_message: error.message,
        },
    }
}
pub(crate) fn profile_settings(root: &Path) -> Result<Settings> {
    let text = fs::read_to_string(root.join("config.toml"))
        .map_err(|_| ConfigError::new("CONFIG_MISSING", "config.toml", "无法读取配置文件。"))?;
    let settings = parse(&text)?;
    settings.validate(root)?;
    Ok(settings)
}
pub(crate) fn set_string(table: &mut dyn TableLike, key: &str, replacement: &str) {
    if let Some(value) = table.get_mut(key).and_then(Item::as_value_mut) {
        let decor = value.decor().clone();
        *value = Value::from(replacement);
        *value.decor_mut() = decor;
    } else {
        table.insert(key, Item::Value(Value::from(replacement)));
    }
}
fn set_profile(table: &mut dyn TableLike, profile: &Profile) {
    for (key, value) in [
        ("id", &profile.id),
        ("name", &profile.name),
        ("path", &profile.path),
    ] {
        set_string(table, key, value);
    }
}
/// Reuse existing table/value nodes, keeping comments, formatting and unrelated [gui] fields.
pub(crate) fn profile_document(
    root: &Path,
    settings: &Settings,
    rename: Option<(&str, &str)>,
) -> Result<String> {
    settings.validate(root)?;
    let text = fs::read_to_string(root.join("config.toml"))
        .map_err(|_| ConfigError::new("CONFIG_MISSING", "config.toml", "无法读取配置文件。"))?;
    let mut doc = text
        .trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
        .map_err(|_| ConfigError::new("CONFIG_PARSE", "config.toml", "请先修复 TOML 语法。"))?;
    if doc.get("firefox").is_none() {
        doc["firefox"] = Item::Table(Table::new());
    }
    let firefox = doc["firefox"]
        .as_table_like_mut()
        .ok_or_else(|| ConfigError::new("CONFIG_INVALID", "firefox", "目录登记格式无效。"))?;
    let original_id = |id: &str| {
        rename
            .filter(|(_, new)| *new == id)
            .map(|(old, _)| old.to_owned())
            .unwrap_or_else(|| id.to_owned())
    };
    let replacement = match firefox.get("profiles") {
        Some(Item::ArrayOfTables(old)) => {
            let mut tables = ArrayOfTables::new();
            for profile in &settings.firefox.profiles {
                let id = original_id(&profile.id);
                let mut table = old
                    .iter()
                    .find(|t| t.get("id").and_then(Item::as_str) == Some(id.as_str()))
                    .cloned()
                    .unwrap_or_default();
                set_profile(&mut table, profile);
                tables.push(table);
            }
            if tables.is_empty() {
                Item::Value(Value::Array(toml_edit::Array::new()))
            } else {
                Item::ArrayOfTables(tables)
            }
        }
        old => {
            let mut array = old.and_then(Item::as_array).cloned().unwrap_or_default();
            let old = array.clone();
            array.clear();
            for profile in &settings.firefox.profiles {
                let id = original_id(&profile.id);
                let mut value = old
                    .iter()
                    .find(|v| {
                        v.as_inline_table()
                            .and_then(|t| t.get("id"))
                            .and_then(Value::as_str)
                            == Some(id.as_str())
                    })
                    .cloned()
                    .unwrap_or_else(|| Value::InlineTable(toml_edit::InlineTable::new()));
                let table = value.as_inline_table_mut().ok_or_else(|| {
                    ConfigError::new("CONFIG_INVALID", "firefox.profiles", "目录登记不是内联表。")
                })?;
                set_profile(table, profile);
                array.push_formatted(value);
            }
            Item::Value(Value::Array(array))
        }
    };
    firefox.insert("profiles", replacement);
    set_string(
        firefox,
        "selected_profile",
        &settings.firefox.selected_profile,
    );
    let result = doc.to_string();
    parse(&result)?.validate(root)?;
    Ok(result)
}
pub fn prepare_profile_rename(
    root: &Path,
    old_id: &str,
    new_name: &str,
) -> Result<ProfileRenamePlan> {
    if !id_valid(new_name) {
        return Err(ConfigError::new(
            "PROFILE_ID",
            "new_name",
            "新名称须为 1–64 位 ASCII 字母、数字、下划线或连字符，且不能是 Windows 设备名。",
        ));
    }
    let mut settings = profile_settings(root)?;
    let index = settings
        .firefox
        .profiles
        .iter()
        .position(|p| p.id.eq_ignore_ascii_case(old_id))
        .ok_or_else(|| ConfigError::new("PROFILE_MISSING", "id", "待改名目录未登记。"))?;
    let profile = settings.firefox.profiles[index].clone();
    if profile.id.eq_ignore_ascii_case(new_name) {
        return Err(ConfigError::new(
            "PROFILE_UNCHANGED",
            "new_name",
            "新名称与原 ID 相同，或只改变了大小写。",
        ));
    }
    if settings
        .firefox
        .profiles
        .iter()
        .any(|p| p.id.eq_ignore_ascii_case(new_name))
    {
        return Err(ConfigError::new(
            "PROFILE_DUPLICATE",
            "new_name",
            "新名称已被其他目录占用。",
        ));
    }
    let source_path = lexical_owned_path(root, &profile.path)?;
    let target_path = source_path.with_file_name(new_name);
    check_profile_owner(root, &source_path)?;
    reject_reparse(root, &target_path)?;
    owned_path(root, &target_path.to_string_lossy())?;
    if target_path.exists() {
        return Err(ConfigError::new(
            "PROFILE_EXISTS",
            "new_name",
            "目标目录已经存在。",
        ));
    }
    let separator = if profile.path.contains('\\') && !profile.path.contains('/') {
        "\\"
    } else {
        "/"
    };
    settings.firefox.profiles[index] = Profile {
        id: new_name.into(),
        name: new_name.into(),
        path: Path::new(&profile.path)
            .with_file_name(new_name)
            .to_string_lossy()
            .replace(['/', '\\'], separator),
    };
    if settings.firefox.selected_profile == profile.id {
        settings.firefox.selected_profile = new_name.into();
    }
    let document = profile_document(root, &settings, Some((&profile.id, new_name)))?;
    Ok(ProfileRenamePlan {
        document,
        source_path,
        target_path,
        old_id: profile.id,
    })
}
