#[path = "../fixtures/旧路由.rs"]
mod legacy;
use ag_settings::{
    Settings,
    control::{ControlResponse, execute_action},
};
use serde_json::{Value, json};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::{
    cell::RefCell,
    collections::BTreeSet,
    fs,
    net::TcpListener,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
    thread,
    time::{Duration, Instant},
};

struct Binaries {
    _directory: tempfile::TempDir,
    exe: PathBuf,
    dll: PathBuf,
}
fn binaries() -> &'static Binaries {
    static BINARIES: OnceLock<Binaries> = OnceLock::new();
    BINARIES.get_or_init(|| {
        let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let directory = tempfile::Builder::new().prefix("ag-native-build-").tempdir().unwrap();
        let dll = directory.path().join("version.dll");
        let source: toml::Value = toml::from_str(&fs::read_to_string(manifest.join("Cargo.toml")).unwrap()).unwrap();
        let windows = serde_json::to_value(&source["target"]["cfg(windows)"]["dependencies"]["windows-sys"]).unwrap();
        let project = json!({"package":{"name":"ag-control-fixture","version":"0.0.0","edition":"2024"},"workspace":{},"bin":[{"name":"ag_control_fixture","path":manifest.join("tests/fixtures/受控进程.rs")}],"dependencies":{"ag-settings":{"path":manifest},"serde_json":"1","windows-sys":windows}});
        let project = toml::Value::try_from(project).unwrap();
        let fixture_manifest = directory.path().join("Cargo.toml");
        fs::write(&fixture_manifest,toml::to_string_pretty(&project).unwrap()).unwrap();
        let result = Command::new("cargo").args(["rustc","--offline","--message-format=json","--manifest-path"]).arg(&fixture_manifest).arg("--target-dir").arg(directory.path().join("target")).args(["--bin","ag_control_fixture","--","--cfg","test"]).creation_flags(0x08000000).output().expect("compile native fixture");
        fs::write(directory.path().join("compile-exe.log"),&result.stderr).unwrap();
        assert!(result.status.success(),"fixture compiler: {}",String::from_utf8_lossy(&result.stderr));
        let exe = String::from_utf8_lossy(&result.stdout).lines().filter_map(|line|serde_json::from_str::<Value>(line).ok()).find_map(|v|v["executable"].as_str().map(PathBuf::from)).expect("Cargo fixture executable");
        let result = Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-name",
                "ag_fixture_hook",
                "--crate-type",
                "cdylib",
            ])
            .arg(manifest.join("tests/fixtures/代理钩子.rs"))
            .arg("-o")
            .arg(&dll)
            .creation_flags(0x08000000)
            .output()
            .expect("compile inert DLL");
        fs::write(directory.path().join("compile-dll.log"), &result.stderr).unwrap();
        assert!(
            result.status.success(),
            "DLL compiler: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        Binaries {
            _directory: directory,
            exe,
            dll,
        }
    })
}
pub struct Fixture {
    directory: tempfile::TempDir,
    pub seen: RefCell<BTreeSet<String>>,
}
impl Fixture {
    pub fn new() -> Self {
        let directory = tempfile::Builder::new()
            .prefix("ag-中文 native-")
            .tempdir()
            .unwrap();
        let f = Self {
            directory,
            seen: RefCell::new(BTreeSet::new()),
        };
        fs::write(f.root().join(".fixture-root"), "isolated").unwrap();
        let bin = binaries();
        for target in [
            "runtime/bin/mihomo.exe",
            "runtime/bin/node.exe",
            "runtime/app/Antigravity.exe",
            "runtime/firefox/firefox.exe",
        ] {
            let target = f.root().join(target);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::copy(&bin.exe, target).unwrap();
        }
        fs::copy(&bin.dll, f.root().join("runtime/app/version.dll")).unwrap();
        for name in [
            "runtime/app/resources/app.asar",
            "script/langpack-host.mjs",
            "runtime/components/langpack/v1.13.0/src/injector.js",
            "runtime/components/langpack/v1.13.0/src/paths.mjs",
            "runtime/components/langpack/v1.13.0/dict/base.zh-CN.json",
            "runtime/components/langpack/v1.13.0/dict/config.json",
        ] {
            let path = f.root().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "isolated test component").unwrap();
        }
        let sockets: Vec<_> = (0..3)
            .map(|_| TcpListener::bind(("127.0.0.1", 0)).unwrap())
            .collect();
        let ports: Vec<_> = sockets
            .iter()
            .map(|s| s.local_addr().unwrap().port())
            .collect();
        let mut settings = legacy::settings();
        settings.modules.firefox = true;
        settings.proxy.firefox_port = ports[0];
        settings.proxy.app_port = ports[1];
        settings.proxy.controller_port = ports[2];
        settings.lifecycle.start_timeout_ms = 2000;
        settings.lifecycle.stop_timeout_ms = 1000;
        settings.lifecycle.retry_interval_ms = 50;
        settings.lifecycle.retries = 3;
        settings.lifecycle.lock_timeout_ms = 100;
        settings.monitor.connect_timeout_ms = 100;
        settings.monitor.request_timeout_ms = 200;
        settings.langpack.stop_timeout_ms = 1000;
        settings.routes[0].label = "家庭中文路线".into();
        settings.routes[0].proxy_name = "FIRST".into();
        settings.routes[1].label = "中文直出路线".into();
        settings.routes[1].proxy_name = "SECOND".into();
        settings.proxy.profiles = settings
            .routes
            .iter()
            .map(|r| ag_settings::ProxyProfile {
                id: r.id.clone(),
                name: r.label.clone(),
                config: r.config.clone(),
                target_group: "PROXY".into(),
            })
            .collect();
        settings.proxy.selected_profile = "home".into();
        settings.validate(f.root()).expect("fixture settings");
        f.save(&settings);
        drop(sockets);
        f.json(
            ".local/route-selection.json",
            json!({"schema_version":1,"first_hop":"xhttp-reality-vless","second_hop":"ss2022"}),
        );
        f.json(".local/firefox-profiles.json", json!([]));
        f.owned("data/firefox-profiles/default", "default");
        for route in &settings.routes {
            f.json(&route.config,json!({"ipv6":false,"tun":{"enable":false},"rules":["MATCH,PROXY"],"proxies":[{"name":route.proxy_name,"type":"vless","network":"xhttp","tls":true}],"proxy-groups":[{"name":"PROXY","type":"select","proxies":[route.proxy_name]}],"listeners":[{"name":"old","type":"socks","listen":"127.0.0.1","port":7990}]}));
        }
        f.json("runtime/app/config.json",json!({"proxy":{"type":"socks5","host":"127.0.0.1","port":ports[1]},"proxy_rules":{"dns_mode":"proxy","ipv6_mode":"block","udp_fallback":"block","allowed_ports":[],"routing":{"enabled":true,"default_action":"proxy","use_default_private":false,"rules":[{"name":"loopback","action":"direct","ip_cidrs_v4":["127.0.0.0/8"]}]}},"ui":{"client_hook":false}}));
        f.json("runtime/firefox/distribution/policies.json",json!({"policies":{"Proxy":{"Mode":"manual","SOCKSProxy":format!("127.0.0.1:{}",ports[0]),"SOCKSVersion":5,"UseProxyForDNS":true},"Preferences":{"network.proxy.failover_direct":{"Value":false},"network.proxy.allow_hijacking_localhost":{"Value":false},"network.proxy.no_proxies_on":{"Value":"localhost, 127.0.0.1"},"media.peerconnection.enabled":{"Value":false},"network.dns.disableIPv6":{"Value":true}}}}));
        f
    }
    pub fn root(&self) -> &Path {
        self.directory.path()
    }
    pub fn json(&self, path: &str, value: Value) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, value.to_string()).unwrap();
    }
    pub fn read(&self, path: &str) -> Value {
        serde_json::from_slice(&fs::read(self.root().join(path)).unwrap()).unwrap()
    }
    pub fn bytes(&self, path: &str) -> Vec<u8> {
        fs::read(self.root().join(path)).unwrap()
    }
    pub fn settings(&self) -> Settings {
        ag_settings::parse(&fs::read_to_string(self.root().join("config.toml")).unwrap()).unwrap()
    }
    pub fn save(&self, settings: &Settings) {
        let text = toml::to_string_pretty(settings).unwrap();
        fs::write(
            self.root().join("config.toml"),
            format!("# 保留根注释\n{text}\n[gui]\ntheme='深色' # 保留界面设置\n"),
        )
        .unwrap();
    }
    pub fn owned(&self, path: &str, id: &str) {
        fs::create_dir_all(self.root().join(path)).unwrap();
        self.json(
            &format!("{path}/.ag-profile-owner.json"),
            json!({"project_root":ag_settings::absolute(self.root(),".").unwrap(),"profile_id":id}),
        );
    }
    pub fn call(&self, action: &str, payload: Value) -> ControlResponse {
        self.seen.borrow_mut().insert(action.into());
        execute_action(self.root(), action, payload)
    }
    pub fn ok(&self, action: &str, payload: Value) -> ControlResponse {
        let response = self.call(action, payload);
        assert!(response.ok, "{action}: {:?}", response.error);
        response
    }
    pub fn error(&self, action: &str, payload: Value, code: &str) {
        let response = self.call(action, payload);
        assert!(!response.ok, "{action} unexpectedly passed");
        assert_eq!(response.error.unwrap().code, code, "{action}");
    }
    pub fn status(&self) -> Value {
        self.ok("Status", json!({})).status.unwrap()
    }
    pub fn wait_status(&self, key: &str, value: Value) {
        let until = Instant::now() + Duration::from_secs(3);
        loop {
            if self.status()[key] == value {
                return;
            }
            assert!(
                Instant::now() < until,
                "status {key} did not become {value}"
            );
            thread::sleep(Duration::from_millis(30));
        }
    }
    pub fn clean(&self) {
        self.ok("StopAll", json!({}));
        let s = self.status();
        assert_eq!(s["proxy_running"], false);
        assert_eq!(s["firefox_running"], false);
        assert_eq!(s["app_running"], false);
    }
    pub fn wait_file(&self, path: &str) {
        let until = Instant::now() + Duration::from_secs(3);
        while !self.root().join(path).is_file() {
            assert!(
                Instant::now() < until,
                "fixture file did not appear: {path}"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
    #[allow(unsafe_code)]
    pub fn assert_exited(&self, pid: u32) {
        use windows_sys::Win32::{
            Foundation::CloseHandle,
            System::Threading::{
                GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        };
        // SAFETY: read-only query of the PID obtained from this fixture's newly written identity.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return;
        }
        let until = Instant::now() + Duration::from_secs(3);
        let exited = loop {
            let mut code = 0;
            // SAFETY: output pointer is live; this test retains the queried handle until CloseHandle.
            if unsafe { GetExitCodeProcess(handle, &mut code) } != 0 && code != 259 {
                break true;
            }
            if Instant::now() >= until {
                break false;
            }
            thread::sleep(Duration::from_millis(10));
        };
        // SAFETY: close our single owned query handle, regardless of the assertion outcome.
        unsafe {
            CloseHandle(handle);
        }
        assert!(exited, "new fixture child {pid} was not cleaned up");
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        // A fixture-only sentinel lets even a deliberately unrecorded/blocked fake process exit.
        let _ = fs::remove_file(self.root().join("fixture-ignore-close"));
        let _ = fs::write(
            self.root().join("fixture.shutdown"),
            "stop only this fixture",
        );
        let _ = execute_action(self.root(), "StopAll", json!({}));
        thread::sleep(Duration::from_millis(100));
    }
}
