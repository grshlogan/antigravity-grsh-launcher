use super::{
    io::{self, FileBackup},
    runtime::Context,
};
use crate::profile::{check_profile_owner, profile_document, profile_settings, reject_reparse};
use crate::win32;
use crate::{
    ConfigError, Profile, Result, Settings, atomic_write, check_firefox_profile_fence, id_valid,
    lexical_owned_path, owned_path, prepare_profile_rename,
};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn failure(code: &str, rollback_ok: bool) -> ConfigError {
    ConfigError::new(
        code,
        "firefox.profiles",
        if rollback_ok {
            "目录操作失败，已恢复原配置、标记和历史记录。"
        } else {
            "目录操作失败且恢复未全部完成；已保留现有数据，请勿重复操作，先检查本地记录。"
        },
    )
}
fn restore(backups: &[FileBackup]) -> bool {
    let mut ok = true;
    for backup in backups.iter().rev() {
        ok &= backup.restore().is_ok();
    }
    ok
}
fn index(settings: &Settings, id: &str) -> Result<usize> {
    settings
        .firefox
        .profiles
        .iter()
        .position(|p| p.id.eq_ignore_ascii_case(id))
        .ok_or_else(|| ConfigError::new("PROFILE_MISSING", "id", "配置目录未登记。"))
}
fn equal_path(a: &Path, b: &Path) -> bool {
    win32::same_path(a, b)
}
fn tree_no_reparse(root: &Path, path: &Path) -> Result<()> {
    reject_reparse(root, path)?;
    if path.is_dir() {
        for entry in fs::read_dir(path)
            .map_err(|_| ConfigError::new("PROFILE_NOT_OWNED", "path", "无法检查待删除目录。"))?
        {
            let entry = entry.map_err(|_| {
                ConfigError::new("PROFILE_NOT_OWNED", "path", "无法检查待删除目录。")
            })?;
            tree_no_reparse(root, &entry.path())?;
        }
    }
    Ok(())
}
impl Context {
    fn profile_guard(&self) -> Result<()> {
        self.assert_settings(true)?;
        self.assert_no_firefox()
    }
    fn history(&self) -> Result<Vec<Value>> {
        let path = self.local("firefox-profiles.json")?;
        reject_reparse(&self.root, &path)?;
        if !path.exists() {
            return Ok(Vec::new());
        }
        io::read_json_required(&path)?
            .as_array()
            .cloned()
            .ok_or_else(|| {
                ConfigError::new(
                    "PROFILE_HISTORY",
                    "firefox.profiles",
                    "目录历史记录损坏，未覆盖原记录。",
                )
            })
    }
    fn update_history(
        &self,
        old_id: &str,
        old_path: Option<&Path>,
        replacement: Option<&Profile>,
    ) -> Result<Value> {
        let mut history = self.history()?;
        history.retain(|row| {
            !row["profile_id"]
                .as_str()
                .is_some_and(|id| id.eq_ignore_ascii_case(old_id))
                && !old_path
                    .zip(row["profile_path"].as_str())
                    .is_some_and(|(path, stored)| equal_path(path, Path::new(stored)))
        });
        if let Some(profile) = replacement {
            history.push(json!({"profile_id":profile.id,"profile_path":lexical_owned_path(&self.root,&profile.path)?,"exe":self.effective.paths.firefox}));
        }
        Ok(json!(history))
    }
    fn marker(&self, path: &Path, id: &str) -> Result<Value> {
        reject_reparse(&self.root, path)?;
        let mut value = io::read_json(&path.join(".ag-profile-owner.json"))
            .unwrap_or_else(|| json!({"schema_version":1}));
        if !value.is_object() {
            return Err(ConfigError::new(
                "PROFILE_NOT_OWNED",
                "path",
                "归属标记不是对象。",
            ));
        }
        value["project_root"] = json!(self.root);
        value["profile_id"] = json!(id);
        Ok(value)
    }
    fn commit_profile(
        &self,
        document: &str,
        marker: Option<(&Path, &Value)>,
        history: &Value,
    ) -> Result<()> {
        let config = self.root.join("config.toml");
        let history_path = self.local("firefox-profiles.json")?;
        reject_reparse(&self.root, &config)?;
        reject_reparse(&self.root, &history_path)?;
        let mut backups = vec![
            FileBackup::capture(&config)?,
            FileBackup::capture(&history_path)?,
        ];
        if let Some((path, _)) = marker {
            reject_reparse(&self.root, path)?;
            backups.push(FileBackup::capture(path)?);
        }
        self.assert_no_firefox()?;
        let result = (|| {
            if let Some((path, value)) = marker {
                io::write_json(path, value)?;
            }
            atomic_write(&config, document.as_bytes())?;
            io::write_json(&history_path, history)?;
            Ok(())
        })();
        if result.is_err() {
            return Err(failure("PROFILE_UPDATE_FAILED", restore(&backups)));
        }
        result
    }
    pub fn select_profile(&self, id: &str) -> Result<()> {
        self.profile_guard()?;
        let mut settings = profile_settings(&self.root)?;
        let i = index(&settings, id)?;
        settings.firefox.selected_profile = settings.firefox.profiles[i].id.clone();
        let document = profile_document(&self.root, &settings, None)?;
        self.commit_profile(&document, None, &json!(self.history()?))
    }
    pub fn add_profile(&mut self, id: &str, path: &str, name: &str, create: bool) -> Result<()> {
        self.profile_guard()?;
        if !id_valid(id) {
            return Err(ConfigError::new(
                "PROFILE_ID",
                "id",
                "目录 ID 须为安全的 ASCII 名称，且不能是 Windows 设备名。",
            ));
        }
        let mut settings = profile_settings(&self.root)?;
        if settings
            .firefox
            .profiles
            .iter()
            .any(|p| p.id.eq_ignore_ascii_case(id))
        {
            return Err(ConfigError::new(
                "PROFILE_DUPLICATE",
                "id",
                "目录 ID 已存在。",
            ));
        }
        let stored = if path.is_empty() {
            Path::new(&settings.firefox.new_profiles_dir)
                .join(id)
                .to_string_lossy()
                .replace('\\', "/")
        } else {
            path.into()
        };
        let target = lexical_owned_path(&self.root, &stored)?;
        reject_reparse(&self.root, &target)?;
        check_firefox_profile_fence(&self.root, &stored, "path", false)?;
        owned_path(&self.root, &stored)?;
        let stored = if create {
            crate::config::relative_to_root(&self.root, &target)?
                .to_string_lossy()
                .replace('\\', "/")
        } else {
            stored
        };
        if settings
            .firefox
            .profiles
            .iter()
            .any(|p| lexical_owned_path(&self.root, &p.path).is_ok_and(|p| equal_path(&p, &target)))
        {
            return Err(ConfigError::new(
                "PROFILE_DUPLICATE",
                "path",
                "该目录已经登记。",
            ));
        }
        if create && target.exists() {
            return Err(ConfigError::new(
                "PROFILE_EXISTS",
                "path",
                "待创建目录已经存在，未覆盖。",
            ));
        }
        if !create && !target.is_dir() {
            return Err(ConfigError::new(
                "PROFILE_DIR_MISSING",
                "path",
                "待登记目录不存在。",
            ));
        }
        if !create
            && fs::read_dir(&target)
                .map_err(|_| ConfigError::new("PROFILE_NOT_OWNED", "path", "无法读取目录。"))?
                .next()
                .is_some()
        {
            check_profile_owner(&self.root, &target)?;
        }
        let profile = Profile {
            id: id.into(),
            name: if name.is_empty() {
                id.into()
            } else {
                name.into()
            },
            path: stored,
        };
        if settings.firefox.profiles.is_empty() {
            settings.firefox.selected_profile = id.into();
        }
        settings.firefox.profiles.push(profile.clone());
        settings.validate(&self.root)?;
        let document = profile_document(&self.root, &settings, None)?;
        let history = self.update_history(id, None, Some(&profile))?;
        self.assert_no_firefox()?;
        let mut created = Vec::new();
        let result = (|| {
            if create {
                let missing: Vec<_> = target
                    .ancestors()
                    .take_while(|p| !p.exists())
                    .map(Path::to_path_buf)
                    .collect();
                for directory in missing.into_iter().rev() {
                    fs::create_dir(&directory).map_err(|_| {
                        ConfigError::new("PROFILE_CREATE_FAILED", "path", "无法创建目录。")
                    })?;
                    created.push(directory);
                }
            }
            let marker_path = target.join(".ag-profile-owner.json");
            self.marker(&target, id).and_then(|marker| {
                self.commit_profile(&document, Some((&marker_path, &marker)), &history)
            })
        })();
        if result.is_err() {
            for directory in created.iter().rev() {
                let cleanup = match fs::remove_dir(directory) {
                    Ok(()) => Ok(()),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    Err(_) => Err(ConfigError::new(
                        "PROFILE_CLEANUP",
                        "path",
                        "新建目录未完全清理；保留非空或不可删除的数据，请检查后重试。",
                    )),
                };
                self.warn_on_error("PROFILE_CLEANUP", cleanup);
            }
        }
        result
    }
    pub fn rename_profile(&self, id: &str, name: &str) -> Result<()> {
        self.profile_guard()?;
        let plan = prepare_profile_rename(&self.root, id, name)?;
        let updated = crate::parse(&plan.document)?
            .firefox
            .profiles
            .into_iter()
            .find(|p| p.id == name)
            .ok_or_else(|| {
                ConfigError::new("PROFILE_RENAME_FAILED", "id", "改名计划缺少目标目录。")
            })?;
        let history = self.update_history(&plan.old_id, Some(&plan.source_path), Some(&updated))?;
        let history_path = self.local("firefox-profiles.json")?;
        let config = self.root.join("config.toml");
        reject_reparse(&self.root, &history_path)?;
        reject_reparse(&self.root, &config)?;
        let backups = vec![
            FileBackup::capture(&config)?,
            FileBackup::capture(&history_path)?,
        ];
        let source_marker = plan.source_path.join(".ag-profile-owner.json");
        let marker_backup = FileBackup::capture(&source_marker)?;
        let marker = self.marker(&plan.source_path, name)?;
        self.assert_no_firefox()?;
        check_profile_owner(&self.root, &plan.source_path)?;
        reject_reparse(&self.root, &plan.target_path)?;
        fs::rename(&plan.source_path, &plan.target_path)
            .map_err(|_| failure("PROFILE_RENAME_FAILED", true))?;
        let result: Result<()> = (|| {
            io::write_json(&plan.target_path.join(".ag-profile-owner.json"), &marker)?;
            atomic_write(&config, plan.document.as_bytes())?;
            io::write_json(&history_path, &history)?;
            Ok(())
        })();
        if result.is_err() {
            let mut ok = restore(&backups);
            ok &= fs::rename(&plan.target_path, &plan.source_path).is_ok();
            if plan.source_path.is_dir() {
                ok &= marker_backup.restore().is_ok();
            } else {
                ok = false;
            }
            return Err(failure("PROFILE_RENAME_FAILED", ok));
        }
        Ok(())
    }
    pub fn relocate_profile(&self, id: &str, path: &str) -> Result<()> {
        self.profile_guard()?;
        let mut settings = profile_settings(&self.root)?;
        let i = index(&settings, id)?;
        let old = settings.firefox.profiles[i].clone();
        let target = lexical_owned_path(&self.root, path)?;
        reject_reparse(&self.root, &target)?;
        check_firefox_profile_fence(&self.root, path, "path", false)?;
        let target = owned_path(&self.root, path)?;
        if !target.is_dir() {
            return Err(ConfigError::new(
                "PROFILE_DIR_MISSING",
                "path",
                "重定向目标必须是已经存在的目录。",
            ));
        }
        if settings
            .firefox
            .profiles
            .iter()
            .any(|p| lexical_owned_path(&self.root, &p.path).is_ok_and(|p| equal_path(&p, &target)))
        {
            return Err(ConfigError::new(
                "PROFILE_DUPLICATE",
                "path",
                "目标已被登记或与原目录相同。",
            ));
        }
        if fs::read_dir(&target)
            .map_err(|_| ConfigError::new("PROFILE_NOT_OWNED", "path", "无法读取目标目录。"))?
            .next()
            .is_some()
        {
            check_profile_owner(&self.root, &target)?;
        }
        let stored: PathBuf = if Path::new(&old.path).is_absolute() {
            target.clone()
        } else {
            crate::config::relative_to_root(&self.root, &target)?
        };
        let separator = if old.path.contains('\\') && !old.path.contains('/') {
            "\\"
        } else {
            "/"
        };
        settings.firefox.profiles[i].path =
            stored.to_string_lossy().replace(['/', '\\'], separator);
        let profile = &settings.firefox.profiles[i];
        let document = profile_document(&self.root, &settings, None)?;
        let history = self.update_history(
            &old.id,
            Some(&lexical_owned_path(&self.root, &old.path)?),
            Some(profile),
        )?;
        let marker_path = target.join(".ag-profile-owner.json");
        let marker = self.marker(&target, &old.id)?;
        self.commit_profile(&document, Some((&marker_path, &marker)), &history)
    }
    pub fn delete_profile(&self, id: &str, delete_files: bool) -> Result<()> {
        self.profile_guard()?;
        let mut settings = profile_settings(&self.root)?;
        let i = index(&settings, id)?;
        let old = settings.firefox.profiles.remove(i);
        let source = lexical_owned_path(&self.root, &old.path)?;
        if settings.firefox.selected_profile == old.id {
            settings.firefox.selected_profile = settings
                .firefox
                .profiles
                .iter()
                .find(|p| crate::profile_health(&self.root, p).owner_valid)
                .or_else(|| settings.firefox.profiles.first())
                .map(|p| p.id.clone())
                .unwrap_or_default();
        }
        let document = profile_document(&self.root, &settings, None)?;
        let history = self.update_history(&old.id, Some(&source), None)?;
        let mut staged = None;
        if delete_files && fs::symlink_metadata(&source).is_ok() {
            check_profile_owner(&self.root, &source)?;
            tree_no_reparse(&self.root, &source)?;
            let prefix = format!("{}\\", source.display())
                .replace('/', "\\")
                .to_lowercase();
            if settings.firefox.profiles.iter().any(|p| {
                lexical_owned_path(&self.root, &p.path).is_ok_and(|p| {
                    p.to_string_lossy()
                        .replace('/', "\\")
                        .to_lowercase()
                        .starts_with(&prefix)
                })
            }) {
                return Err(ConfigError::new(
                    "PROFILE_OVERLAP",
                    "path",
                    "不能删除包含其他已登记目录的父目录。",
                ));
            }
            self.assert_no_firefox()?;
            let parent = source
                .parent()
                .ok_or_else(|| ConfigError::new("PROFILE_NOT_OWNED", "path", "目录缺少父目录。"))?;
            let holding = tempfile::Builder::new()
                .prefix(".ag-delete-")
                .tempdir_in(parent)
                .map_err(|_| {
                    ConfigError::new("PROFILE_DELETE_FAILED", "path", "无法建立删除暂存区。")
                })?
                .keep();
            let destination = holding.join("profile");
            if fs::rename(&source, &destination).is_err() {
                let _ = fs::remove_dir(&holding);
                return Err(failure("PROFILE_DELETE_FAILED", true));
            }
            staged = Some((holding, destination));
        }
        if let Err(error) = self.commit_profile(&document, None, &history) {
            if let Some((holding, destination)) = &staged {
                if fs::rename(destination, &source).is_err() {
                    return Err(failure("PROFILE_DELETE_FAILED", false));
                }
                let _ = fs::remove_dir(holding);
            }
            return Err(error);
        }
        if let Some((holding, destination)) = staged {
            fs::remove_dir_all(&destination).and_then(|()|fs::remove_dir(&holding)).map_err(|_|ConfigError::new("PROFILE_DELETE_FAILED","path","登记已删除，但带归属标记的删除暂存区未完全清理；请检查后续清理，不要重复删除。"))?;
        }
        Ok(())
    }
}
