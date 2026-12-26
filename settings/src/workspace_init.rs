//! Out-of-the-box empty-folder workspace initialization (`--init` / `InitializeWorkspace`)
//! and embedded project-owned MIT runtime script extraction with SHA-256 verification.

use crate::{ConfigError, Result, atomic_write, control_lock, hash_bytes, hash_file, owned_path};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

pub const EMBEDDED_SCRIPTS_SCHEMA_VERSION: u32 = 1;
pub const EMBEDDED_MANIFEST_REL: &str = "embedded-scripts-manifest.json";
const EMBEDDED_CONFIG_EXAMPLE: &str = include_str!("../../config.example.toml");

pub struct EmbeddedScript {
    pub rel_path: &'static str,
    pub bytes: &'static [u8],
}

/// Project-owned MIT runtime scripts embedded directly into the launcher binary.
pub const EMBEDDED_RUNTIME_SCRIPTS: &[EmbeddedScript] = &[
    EmbeddedScript {
        rel_path: "script/firewall.ps1",
        bytes: include_bytes!("../../script/firewall.ps1"),
    },
    EmbeddedScript {
        rel_path: "script/langpack-host.mjs",
        bytes: include_bytes!("../../script/langpack-host.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/cache.mjs",
        bytes: include_bytes!("../../script/usage/cache.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/cli.mjs",
        bytes: include_bytes!("../../script/usage/cli.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/compaction.mjs",
        bytes: include_bytes!("../../script/usage/compaction.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/context.mjs",
        bytes: include_bytes!("../../script/usage/context.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/fingerprint.mjs",
        bytes: include_bytes!("../../script/usage/fingerprint.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/index.mjs",
        bytes: include_bytes!("../../script/usage/index.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/models.mjs",
        bytes: include_bytes!("../../script/usage/models.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/overlay.js",
        bytes: include_bytes!("../../script/usage/overlay.js"),
    },
    EmbeddedScript {
        rel_path: "script/usage/overlay_fast.mjs",
        bytes: include_bytes!("../../script/usage/overlay_fast.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/proto.mjs",
        bytes: include_bytes!("../../script/usage/proto.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/sessions.mjs",
        bytes: include_bytes!("../../script/usage/sessions.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/speed.mjs",
        bytes: include_bytes!("../../script/usage/speed.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/store.mjs",
        bytes: include_bytes!("../../script/usage/store.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/subagents.mjs",
        bytes: include_bytes!("../../script/usage/subagents.mjs"),
    },
    EmbeddedScript {
        rel_path: "script/usage/tools.mjs",
        bytes: include_bytes!("../../script/usage/tools.mjs"),
    },
];

const ALLOWED_EXISTING_ENTRIES: &[&str] = &[
    "antigravity-control.exe",
    "ag-cli.exe",
    "antigravity-control.pdb",
    "ag-cli.pdb",
    "runtime-manifest.json",
    "config.example.toml",
    "readme.md",
    "license",
    "config.toml",
    ".local",
    "runtime",
    "data",
    "logs",
    "script",
    "templates",
];

const WORKSPACE_DIRS: &[&str] = &[
    "runtime",
    "runtime/bin",
    "runtime/app",
    "runtime/cli",
    "runtime/firefox",
    "runtime/components",
    "data",
    "data/state",
    "data/state/proxy",
    "data/proxy",
    "data/usage",
    "data/firefox-profiles/default",
    "logs",
];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct InitWorkspaceOptions {
    pub overwrite_scripts: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InitWorkspaceReport {
    pub root: PathBuf,
    pub created_config: bool,
    pub created_dirs: Vec<String>,
    pub extracted_scripts: Vec<String>,
    pub up_to_date_scripts: Vec<String>,
    pub skipped_scripts: Vec<String>,
    pub verified_count: usize,
    pub manifest_path: String,
    pub bundle_hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct EmbeddedScriptsManifest {
    schema_version: u32,
    bundle_hash: String,
    files: BTreeMap<String, String>,
}

pub fn compute_embedded_bundle_hash() -> String {
    let mut joined = String::new();
    for entry in EMBEDDED_RUNTIME_SCRIPTS {
        joined.push_str(entry.rel_path);
        joined.push(':');
        joined.push_str(&hash_bytes(entry.bytes));
        joined.push('\n');
    }
    hash_bytes(joined.as_bytes())
}

fn norm_cmp(path: &Path) -> String {
    let s = path.to_string_lossy();
    let stripped = s
        .strip_prefix(r"\\?\UNC\")
        .map(|tail| format!(r"\\{tail}"))
        .or_else(|| s.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| s.into_owned());
    stripped
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn is_reparse_or_symlink(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (meta.file_attributes() & 0x0400) != 0 {
            return true;
        }
    }
    false
}

fn is_fs_root(path: &Path) -> bool {
    let mut saw_root = false;
    let mut has_normal = false;
    for comp in path.components() {
        match comp {
            Component::Prefix(_) | Component::RootDir => saw_root = true,
            Component::Normal(_) => has_normal = true,
            _ => {}
        }
    }
    saw_root && !has_normal
}

fn is_same_or_under(candidate: &Path, protected: &Path) -> bool {
    let c = norm_cmp(candidate);
    let p = norm_cmp(protected);
    if p.is_empty() {
        return false;
    }
    c == p || c.starts_with(&format!("{p}\\"))
}

fn lexical_abs(dir: &Path) -> Result<PathBuf> {
    let raw = dir.to_string_lossy();
    if raw.trim().is_empty() || raw.chars().any(char::is_control) {
        return Err(ConfigError::new(
            "INIT_UNSAFE_DIR",
            "root",
            "初始化目标路径为空或包含控制字符。",
        ));
    }
    let abs = std::path::absolute(dir)
        .map_err(|_| ConfigError::new("INIT_UNSAFE_DIR", "root", "无法解析初始化目标绝对路径。"))?;
    let mut normalized = PathBuf::new();
    for part in abs.components() {
        match part {
            Component::ParentDir => {
                if !normalized.pop() {
                    return Err(ConfigError::new(
                        "INIT_UNSAFE_DIR",
                        "root",
                        "初始化目标路径越过根目录。",
                    ));
                }
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    Ok(normalized)
}

fn strip_extended_prefix(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(tail) = s.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{tail}"))
    } else if let Some(tail) = s.strip_prefix(r"\\?\") {
        PathBuf::from(tail)
    } else {
        path
    }
}

fn canonicalize_deepest_ancestor(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut tail = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            return path.to_path_buf();
        };
        tail.push(name.to_os_string());
        let Some(parent) = existing.parent() else {
            return path.to_path_buf();
        };
        existing = parent.to_path_buf();
    }
    let Ok(canon) = fs::canonicalize(&existing) else {
        return path.to_path_buf();
    };
    let mut rebuilt = strip_extended_prefix(canon);
    for seg in tail.into_iter().rev() {
        rebuilt.push(seg);
    }
    rebuilt
}

fn protected_variants(path: &Path) -> Vec<PathBuf> {
    let mut out = vec![path.to_path_buf()];
    let canon = canonicalize_deepest_ancestor(path);
    if norm_cmp(&canon) != norm_cmp(path) {
        out.push(canon);
    }
    out
}

/// Strict safety check ensuring `--init` never writes into OS roots, system folders,
/// user shell roots, reparse chains, or folders containing unrelated files.
pub fn check_init_target_safety(dir: &Path) -> Result<PathBuf> {
    let lexical = lexical_abs(dir)?;
    for part in lexical.components() {
        if let Component::Normal(seg) = part {
            let s = seg.to_string_lossy();
            if s.ends_with('.') || s.ends_with(' ') {
                return Err(ConfigError::new(
                    "INIT_UNSAFE_DIR",
                    "root",
                    "初始化目标路径包含尾随点或尾随空格，已拒绝操作。",
                ));
            }
        }
    }
    for ancestor in lexical.ancestors() {
        if is_reparse_or_symlink(ancestor) {
            return Err(ConfigError::new(
                "PATH_REPARSE",
                "root",
                "初始化目标目录或其父目录不能经过符号链接或目录联接。",
            ));
        }
    }
    let canonical = canonicalize_deepest_ancestor(&lexical);
    let candidate_paths = if norm_cmp(&canonical) == norm_cmp(&lexical) {
        vec![lexical.clone()]
    } else {
        vec![lexical.clone(), canonical]
    };
    if candidate_paths.iter().any(|c| is_fs_root(c)) {
        return Err(ConfigError::new(
            "INIT_UNSAFE_DIR",
            "root",
            "禁止在磁盘根目录直接初始化工作区，请使用独立空文件夹。",
        ));
    }
    for env_key in [
        "SystemRoot",
        "WINDIR",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramData",
    ] {
        if let Some(val) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
            let protected = protected_variants(Path::new(&val));
            if candidate_paths
                .iter()
                .any(|cand| protected.iter().any(|p| is_same_or_under(cand, p)))
            {
                return Err(ConfigError::new(
                    "INIT_UNSAFE_DIR",
                    "root",
                    "禁止在系统目录或其子目录初始化工作区。",
                ));
            }
        }
    }
    let mut exact_protected = Vec::new();
    for env_key in ["USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP"] {
        if let Some(val) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
            let p = PathBuf::from(val);
            if env_key == "USERPROFILE" {
                for sub in ["Desktop", "Documents", "Downloads"] {
                    exact_protected.extend(protected_variants(&p.join(sub)));
                }
            }
            exact_protected.extend(protected_variants(&p));
        }
    }
    if candidate_paths.iter().any(|cand| {
        let cand_norm = norm_cmp(cand);
        exact_protected.iter().any(|p| norm_cmp(p) == cand_norm)
    }) {
        return Err(ConfigError::new(
            "INIT_UNSAFE_DIR",
            "root",
            "禁止在用户主目录、桌面、文档、下载或临时根目录直接初始化，请新建子文件夹。",
        ));
    }
    if lexical.exists() {
        if !lexical.is_dir() {
            return Err(ConfigError::new(
                "INIT_UNSAFE_DIR",
                "root",
                "初始化目标已存在但不是目录。",
            ));
        }
        let entries = fs::read_dir(&lexical)
            .map_err(|_| ConfigError::new("INIT_UNSAFE_DIR", "root", "无法读取目标目录内容。"))?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !ALLOWED_EXISTING_ENTRIES.contains(&name.as_str()) {
                return Err(ConfigError::new(
                    "INIT_DIR_NOT_EMPTY",
                    "root",
                    "目标目录包含非启动器文件；请移至独立空文件夹后再初始化。",
                ));
            }
        }
    }
    Ok(lexical)
}

/// Initializes an empty or launcher-only folder into a complete ready-to-configure workspace.
pub fn initialize_workspace(
    target: &Path,
    opts: InitWorkspaceOptions,
) -> Result<InitWorkspaceReport> {
    let root = check_init_target_safety(target)?;
    fs::create_dir_all(&root)
        .map_err(|_| ConfigError::new("FILE_WRITE", "root", "无法创建工作区根目录。"))?;
    crate::profile::reject_reparse(&root, &root.join(".local").join("control.lock"))?;
    let _guard = control_lock(&root, 2000)?;

    let mut created_dirs = Vec::new();
    for rel in WORKSPACE_DIRS {
        let dir = owned_path(&root, rel)?;
        crate::profile::reject_reparse(&root, &dir)?;
        if !dir.exists() {
            fs::create_dir_all(&dir)
                .map_err(|_| ConfigError::new("FILE_WRITE", rel, "无法创建工作区标准目录结构。"))?;
            created_dirs.push((*rel).to_string());
        }
        crate::profile::reject_reparse(&root, &dir)?;
    }

    let config_path = root.join("config.toml");
    crate::profile::reject_reparse(&root, &config_path)?;
    let created_config = if !config_path.exists() {
        atomic_write(&config_path, EMBEDDED_CONFIG_EXAMPLE.as_bytes())?;
        true
    } else {
        false
    };
    let resolved = crate::load(&root)?;

    let state_dir = owned_path(&root, &resolved.settings.paths.state)?;
    crate::profile::reject_reparse(&root, &state_dir)?;
    fs::create_dir_all(&state_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "paths.state", "无法创建状态目录。"))?;
    let manifest_path = state_dir.join(EMBEDDED_MANIFEST_REL);
    crate::profile::reject_reparse(&root, &manifest_path)?;

    let prev_manifest: EmbeddedScriptsManifest = fs::read_to_string(&manifest_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();

    let bundle_hash = compute_embedded_bundle_hash();
    let mut new_files = BTreeMap::new();
    let mut extracted_scripts = Vec::new();
    let mut up_to_date_scripts = Vec::new();
    let mut skipped_scripts = Vec::new();
    let mut verified_count = 0usize;

    for script in EMBEDDED_RUNTIME_SCRIPTS {
        let dest = owned_path(&root, script.rel_path)?;
        crate::profile::reject_reparse(&root, &dest)?;
        let expected_sha = hash_bytes(script.bytes);

        if !dest.exists() {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|_| {
                    ConfigError::new("FILE_WRITE", script.rel_path, "无法创建内嵌脚本目录。")
                })?;
                crate::profile::reject_reparse(&root, parent)?;
            }
            atomic_write(&dest, script.bytes)?;
            let actual = hash_file(&dest)?;
            if actual != expected_sha {
                return Err(ConfigError::new(
                    "CHECKSUM_MISMATCH",
                    script.rel_path,
                    "内嵌脚本落盘后 SHA-256 校验不一致。",
                ));
            }
            new_files.insert(script.rel_path.to_string(), expected_sha);
            extracted_scripts.push(script.rel_path.to_string());
            verified_count += 1;
            continue;
        }

        let current_sha = hash_file(&dest)?;
        if current_sha == expected_sha {
            new_files.insert(script.rel_path.to_string(), expected_sha);
            up_to_date_scripts.push(script.rel_path.to_string());
            verified_count += 1;
            continue;
        }

        let was_unmodified_managed = prev_manifest
            .files
            .get(script.rel_path)
            .is_some_and(|recorded| recorded == &current_sha);
        if opts.overwrite_scripts || was_unmodified_managed {
            if let Some(parent) = dest.parent() {
                fs::create_dir_all(parent).map_err(|_| {
                    ConfigError::new("FILE_WRITE", script.rel_path, "无法创建内嵌脚本目录。")
                })?;
                crate::profile::reject_reparse(&root, parent)?;
            }
            atomic_write(&dest, script.bytes)?;
            let actual = hash_file(&dest)?;
            if actual != expected_sha {
                return Err(ConfigError::new(
                    "CHECKSUM_MISMATCH",
                    script.rel_path,
                    "内嵌脚本更新后 SHA-256 校验不一致。",
                ));
            }
            new_files.insert(script.rel_path.to_string(), expected_sha);
            extracted_scripts.push(script.rel_path.to_string());
            verified_count += 1;
        } else {
            // Preserve user-modified script untouched.
            if let Some(prev) = prev_manifest.files.get(script.rel_path) {
                new_files.insert(script.rel_path.to_string(), prev.clone());
            }
            skipped_scripts.push(script.rel_path.to_string());
        }
    }

    let manifest = EmbeddedScriptsManifest {
        schema_version: EMBEDDED_SCRIPTS_SCHEMA_VERSION,
        bundle_hash: bundle_hash.clone(),
        files: new_files,
    };
    let manifest_bytes = serde_json::to_vec_pretty(&manifest)
        .map_err(|_| ConfigError::new("FILE_WRITE", "manifest", "无法序列化脚本校验清单。"))?;
    atomic_write(&manifest_path, &manifest_bytes)?;

    let manifest_rel = format!(
        "{}/{EMBEDDED_MANIFEST_REL}",
        resolved.settings.paths.state.replace('\\', "/")
    );
    Ok(InitWorkspaceReport {
        root,
        created_config,
        created_dirs,
        extracted_scripts,
        up_to_date_scripts,
        skipped_scripts,
        verified_count,
        manifest_path: manifest_rel,
        bundle_hash,
    })
}
