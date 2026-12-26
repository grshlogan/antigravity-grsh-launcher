use std::{env, fs, path::PathBuf, process::Command};

fn resource_compiler() -> PathBuf {
    if let Some(path) = env::var_os("RC") {
        return PathBuf::from(path);
    }
    let mut kits = Vec::new();
    if let Some(root) = env::var_os("WindowsSdkDir") {
        kits.push(PathBuf::from(root).join("bin"));
    }
    if let Some(root) = env::var_os("ProgramFiles(x86)") {
        kits.push(PathBuf::from(root).join("Windows Kits/10/bin"));
    }
    for kit in kits {
        let mut versions = fs::read_dir(kit)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .collect::<Vec<_>>();
        versions.sort();
        if let Some(path) = versions
            .into_iter()
            .rev()
            .map(|path| path.join("x64/rc.exe"))
            .find(|path| path.is_file())
        {
            return path;
        }
    }
    PathBuf::from("rc.exe")
}

fn main() {
    println!("cargo:rerun-if-changed=assets/panel.ico");
    println!("cargo:rerun-if-changed=assets/panel.png");
    println!("cargo:rerun-if-env-changed=RC");
    println!("cargo:rerun-if-env-changed=WindowsSdkDir");
    if env::var("TARGET").is_ok_and(|target| target.ends_with("windows-msvc")) {
        let output = PathBuf::from(env::var_os("OUT_DIR").expect("OUT_DIR is set by Cargo"));
        let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("manifest directory"));
        let icon = root
            .join("assets/panel.ico")
            .display()
            .to_string()
            .replace('\\', "/");
        let rc = output.join("panel.rc");
        let res = output.join("panel.res");
        fs::write(
            &rc,
            format!(
                r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION 0,8,2,0
PRODUCTVERSION 0,8,2,0
FILETYPE 1
BEGIN
 BLOCK "StringFileInfo"
 BEGIN
  BLOCK "040904b0"
  BEGIN
   VALUE "FileDescription", "Antigravity isolated network panel\0"
   VALUE "FileVersion", "0.8.2\0"
   VALUE "ProductName", "Antigravity Control\0"
   VALUE "ProductVersion", "0.8.2\0"
  END
 END
 BLOCK "VarFileInfo"
 BEGIN
  VALUE "Translation", 0x409, 1200
 END
END
"#
            ),
        )
        .expect("write Windows icon and version resource");
        let status = Command::new(resource_compiler())
            .arg("/nologo")
            .arg(format!("/fo{}", res.display()))
            .arg(&rc)
            .status()
            .expect("Windows SDK resource compiler is required (or set RC)");
        assert!(status.success(), "Windows resource compilation failed");
        println!(
            "cargo:rustc-link-arg-bin=antigravity-panel={}",
            res.display()
        );
        // GPUI deep element trees and debug layout frames can exceed the Windows MSVC
        // default 1 MiB main-thread stack; reserve 8 MiB to match macOS/Linux headroom.
        println!("cargo:rustc-link-arg-bin=antigravity-panel=/STACK:8388608");
    }
}
