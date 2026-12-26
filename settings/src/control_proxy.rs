use super::{
    io::FileBackup,
    runtime::{Context, Kind},
};
use crate::{ConfigError, ProxyProfile, Result, RouteBinding, checked_proxy, owned_path};
use serde_json::{Value, json};
use std::fs;

fn normalized_proxy_config(value: &str) -> String {
    value
        .replace('\\', "/")
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect::<Vec<_>>()
        .join("/")
}

impl Context {
    pub fn proxy_profile(&self, id: &str) -> Result<ProxyProfile> {
        self.effective
            .proxy
            .profiles
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| ConfigError::new("PROXY_PROFILE_MISSING", "id", "代理配置未登记。"))
    }
    pub fn proxy_route(&self, profile: &ProxyProfile) -> Result<RouteBinding> {
        let old = self.effective.routes.iter().find(|r| r.id == profile.id);
        Ok(RouteBinding {
            id: profile.id.clone(),
            label: profile.name.clone(),
            config: owned_path(&self.root, &profile.config)?
                .to_string_lossy()
                .into_owned(),
            first_hop: old.map(|r| r.first_hop.clone()).unwrap_or_default(),
            second_hop: old.map(|r| r.second_hop.clone()).unwrap_or_default(),
            proxy_name: old.map(|r| r.proxy_name.clone()).unwrap_or_default(),
            expected_exit: String::new(),
        })
    }
    pub fn proxy_profiles(&self) -> Value {
        let active = self
            .recorded_by_pid(Kind::Core)
            .and_then(|p| self.active_route(Some(&p)));
        self.proxy_profiles_with_active(active.as_ref())
    }
    pub fn proxy_profiles_with_active(&self, active: Option<&Value>) -> Value {
        let profiles: Vec<_> = self.effective.proxy.profiles.iter().map(|profile| {
            let checked = checked_proxy(&self.root, &self.effective, profile);
            let exists = crate::config::proxy_relative_path(&self.root, &profile.config, true).is_ok_and(|p| p.is_file());
            json!({"id":profile.id,"name":profile.name,"config":profile.config,"target_group":profile.target_group,"exists":exists,"valid":checked.is_ok(),"issue_code":checked.as_ref().err().map(|e|e.code.as_str()).unwrap_or_default(),"issue_message":checked.as_ref().err().map(|e|e.message.as_str()).unwrap_or_default(),"selected":profile.id==self.effective.proxy.selected_profile,"active":active.as_ref().is_some_and(|a|a["id"]==profile.id),"source_sha256":checked.as_ref().map(|c|c.source_sha256.as_str()).unwrap_or_default()})
        }).collect();
        let mut unregistered = Vec::new();
        if let Ok(dir) = crate::config::proxy_relative_path(
            &self.root,
            &self.effective.proxy.profiles_dir,
            false,
        ) && crate::profile::reject_reparse(&self.root, &dir).is_ok()
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.flatten() {
                let p = entry.path();
                if !entry.file_type().is_ok_and(|t| t.is_file())
                    || !p.extension().is_some_and(|e| {
                        e.eq_ignore_ascii_case("yaml") || e.eq_ignore_ascii_case("yml")
                    })
                {
                    continue;
                }
                if let Ok(relative) = crate::config::relative_to_root(&self.root, &p) {
                    let name = relative.to_string_lossy().replace('\\', "/");
                    if !self.effective.proxy.profiles.iter().any(|r| {
                        normalized_proxy_config(&r.config)
                            .eq_ignore_ascii_case(&normalized_proxy_config(&name))
                    }) {
                        unregistered.push(name);
                    }
                }
            }
        }
        unregistered.sort();
        json!({"profiles":profiles,"unregistered_files":unregistered})
    }
    fn save_proxy_profiles(&self, profiles: &[ProxyProfile], selected: &str) -> Result<()> {
        let path = self.root.join("config.toml");
        crate::profile::reject_reparse(&self.root, &path)?;
        let document = crate::store::proxy_document(&self.root, profiles, selected)?;
        crate::atomic_write(&path, document.as_bytes())
    }
    pub fn register_proxy(&mut self, profile: ProxyProfile) -> Result<()> {
        self.assert_settings(true)?;
        let mut profiles = self.effective.proxy.profiles.clone();
        if profiles.iter().any(|p| {
            p.id.eq_ignore_ascii_case(&profile.id)
                || p.config
                    .replace('\\', "/")
                    .eq_ignore_ascii_case(&profile.config.replace('\\', "/"))
        }) {
            return Err(ConfigError::new(
                "PROXY_PROFILE_DUPLICATE",
                "id",
                "ID 或 YAML 路径已登记。",
            ));
        }
        let mut candidate = self.effective.clone();
        candidate.proxy.profiles.push(profile.clone());
        candidate.validate(&self.root)?;
        checked_proxy(&self.root, &candidate, &profile)?;
        profiles.push(profile);
        self.save_proxy_profiles(&profiles, &self.effective.proxy.selected_profile)
    }
    pub fn rename_proxy(&mut self, id: &str, name: &str) -> Result<()> {
        self.assert_settings(true)?;
        let mut profiles = self.effective.proxy.profiles.clone();
        let profile = profiles
            .iter_mut()
            .find(|p| p.id == id)
            .ok_or_else(|| ConfigError::new("PROXY_PROFILE_MISSING", "id", "代理配置未登记。"))?;
        profile.name = name.into();
        self.save_proxy_profiles(&profiles, &self.effective.proxy.selected_profile)
    }
    pub fn delete_proxy(&mut self, id: &str, delete_file: bool) -> Result<()> {
        self.assert_settings(true)?;
        let profile = self.proxy_profile(id)?;
        if let Some(core) = self.recorded_by_pid(Kind::Core) {
            let active = self.active_route(Some(&core));
            let recorded_id = self
                .identity(Kind::Core)
                .and_then(|record| record["route_id"].as_str().map(str::to_owned));
            if recorded_id.as_deref() == Some(id)
                || active.as_ref().is_some_and(|route| route["id"] == id)
            {
                return Err(ConfigError::new(
                    "PROXY_PROFILE_IN_USE",
                    "id",
                    "运行中的代理配置不能删除。",
                ));
            }
            if active.is_none() {
                return Err(ConfigError::new(
                    "ROUTE_UNKNOWN",
                    "proxy",
                    "无法核对运行配置，未删除任何登记或源文件。",
                ));
            }
        }
        let profiles: Vec<_> = self
            .effective
            .proxy
            .profiles
            .iter()
            .filter(|p| p.id != id)
            .cloned()
            .collect();
        let selected = if self.effective.proxy.selected_profile == id {
            profiles
                .iter()
                .find(|p| checked_proxy(&self.root, &self.effective, p).is_ok())
                .map(|p| p.id.clone())
                .unwrap_or_default()
        } else {
            self.effective.proxy.selected_profile.clone()
        };
        let config = FileBackup::capture(&self.root.join("config.toml"))?;
        let path = if delete_file {
            Some(crate::read_proxy_source(&self.root, &profile)?.0)
        } else {
            None
        };
        self.save_proxy_profiles(&profiles, &selected)?;
        if let Some(path) = path
            && let Err(_error) = fs::remove_file(&path)
        {
            config.restore()?;
            return Err(ConfigError::new(
                "PROXY_PROFILE_DELETE",
                "config",
                "删除源文件失败，登记已恢复。",
            ));
        }
        Ok(())
    }
    pub fn select_proxy(&mut self, id: &str) -> Result<()> {
        self.assert_settings(false)?;
        let profile = self.proxy_profile(id)?;
        self.assert_no_proxy_consumers()?;
        let route = self.proxy_route(&profile)?;
        let built = self.static_route(&route)?;
        let descriptor = self.descriptor(&route)?;
        let processes = self.project_processes()?;
        let core = self.recorded(Kind::Core, &processes);
        let old_route = self.active_route(core.as_ref());
        if core.is_some() && old_route.is_none() {
            return Err(ConfigError::new(
                "ROUTE_UNKNOWN",
                "proxy",
                "无法核对原运行配置，未切换。",
            ));
        }
        if core.is_none() {
            self.assert_core_idle()?;
        }
        let config = FileBackup::capture(&self.root.join("config.toml"))?;
        let snapshot = FileBackup::capture(&self.local("runtime-settings.json")?)?;
        let old_effective = self.effective.clone();
        let old_revision = self.revision.clone();
        let old_identity = self.identity(Kind::Core);
        if core.is_some() {
            self.stop_proxy()?;
        }
        let result = (|| {
            self.save_proxy_profiles(&self.effective.proxy.profiles, id)?;
            let saved = crate::load(&self.root)?;
            self.effective = saved.settings;
            self.revision = saved.revision;
            if core.is_some() {
                self.spawn_core(&built, &descriptor, true)?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            self.effective = old_effective;
            self.revision = old_revision;
            let restored = config
                .restore()
                .and_then(|()| snapshot.restore())
                .and_then(|()| {
                    if let (Some(identity), Some(route)) = (old_identity, old_route) {
                        self.spawn_core(&identity, &route, false)?;
                    }
                    Ok(())
                });
            if restored.is_ok() {
                self.warnings.push(json!({"code":"ROUTE_ROLLED_BACK","message":"新配置启动失败，已恢复原选择与原运行副本。"}));
            } else {
                self.warn_on_error("ROUTE_ROLLBACK_FAILED", restored);
            }
            return Err(error);
        }
        Ok(())
    }
    fn assert_no_proxy_consumers(&self) -> Result<()> {
        if self.proxy_hotspot_in_use()? {
            return Err(ConfigError::new(
                "HOTSPOT_IN_USE",
                "hotspot",
                "请先停止代理模式热点。",
            ));
        }
        let processes = self.project_processes()?;
        if !self.all_app(&processes).is_empty() || !self.all_firefox(&processes).is_empty() {
            return Err(ConfigError::new(
                "APPLICATIONS_RUNNING",
                "proxy",
                "请先正常关闭项目 App 和 Firefox。",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod path_tests {
    use super::*;

    #[test]
    fn proxy_paths_ignore_redundant_dot_components() {
        assert_eq!(
            normalized_proxy_config("./proxy//work.yaml"),
            "proxy/work.yaml"
        );
        assert!(
            normalized_proxy_config("./proxy/work.yaml")
                .eq_ignore_ascii_case(&normalized_proxy_config("proxy/WORK.yaml"))
        );
    }
}
