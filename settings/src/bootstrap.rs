//! Official HTTPS runtime component bootstrap, verification, and offline import engine.
//! Zero `unsafe`, strict official HTTPS allowlist, pure-Rust ZIP pre-validation,
//! SHA-256 verification before install, and read-only local offline import.

use crate::{
    ConfigError, Result, Settings, atomic_write, check_firefox_binary_fence, hash_file,
    lexical_owned_path, owned_path, update,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const EMBEDDED_MANIFEST_JSON: &str = include_str!("../../runtime-manifest.json");
const EMBEDDED_HOOK_PROXY_CONFIG: &str =
    include_str!("../../templates/hook/proxy-config.template.json");

pub const ALLOWED_BOOTSTRAP_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "api.github.com",
    "nodejs.org",
    "download.mozilla.org",
    "archive.mozilla.org",
    "releases.mozilla.org",
];
const ALLOWED_OFFICIAL_PAGE_HOSTS: &[&str] = &[
    "github.com",
    "nodejs.org",
    "www.mozilla.org",
    "antigravity.google",
];

pub const MAX_ZIP_ENTRIES: usize = 4096;
pub const MAX_ZIP_UNCOMPRESSED_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB
const MAX_STAGING_FILES: usize = 4096;
const MAX_STAGING_BYTES: u64 = 1024 * 1024 * 1024; // 1 GiB
const MAX_EOCD_SCAN: usize = 65_557; // 65535 comment + 22 fixed EOCD bytes
const MAX_CHECKSUM_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RuntimeManifest {
    pub manifest_version: u32,
    pub components: Vec<ManifestComponent>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ManifestComponent {
    pub id: String,
    pub display_name: String,
    pub pinned_version: String,
    pub license: String,
    pub required: bool,
    pub gated_by_module: Option<String>,
    pub mode: String,
    pub target_slot: String,
    pub entry_rel: String,
    pub archive_kind: String,
    pub archive_entry_match: Option<String>,
    pub download_url: Option<String>,
    pub checksum_url: Option<String>,
    pub official_page: String,
    pub binary_sha256: Option<String>,
    pub archive_sha256: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ZipInspection {
    pub entry_count: usize,
    pub total_uncompressed_bytes: u64,
    pub entries: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct ActiveProcesses {
    pub core_running: bool,
    pub app_running: bool,
    pub firefox_running: bool,
    pub langpack_running: bool,
    pub cli_running: bool,
    pub node_running: bool,
}

impl ActiveProcesses {
    pub fn is_component_in_use(&self, id: &str) -> bool {
        match id {
            "mihomo" => self.core_running,
            "node" => self.langpack_running || self.node_running,
            "langpack" => self.langpack_running,
            "app" | "proxy-hook" => self.app_running,
            "firefox" => self.firefox_running,
            "cli" => self.cli_running,
            _ => false,
        }
    }
}

fn host_blocked(msg: &str) -> ConfigError {
    ConfigError::new("BOOTSTRAP_HOST_BLOCKED", "url", msg)
}

fn archive_unsafe(msg: &str) -> ConfigError {
    ConfigError::new("ARCHIVE_UNSAFE", "archive", msg)
}

fn validate_https_url_against(raw: &str, allowed_hosts: &[&str]) -> Result<String> {
    let url = raw.trim();
    if url.is_empty()
        || url.len() > 1024
        || url.chars().any(|c| c.is_control() || c.is_whitespace())
        || url.contains('@')
    {
        return Err(host_blocked(
            "下载地址为空、包含空白/控制字符或凭据信息，已拒绝。",
        ));
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return Err(host_blocked(
            "下载地址必须使用 HTTPS 协议，已拒绝非加密链接。",
        ));
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return Err(host_blocked("下载地址缺少合法主机名。"));
    }
    let host = match authority.rsplit_once(':') {
        Some((h, port)) => {
            if port != "443" {
                return Err(host_blocked("下载地址仅允许标准 HTTPS 443 端口。"));
            }
            h
        }
        None => authority,
    };
    let lower = host.to_ascii_lowercase();
    if !allowed_hosts.contains(&lower.as_str()) {
        return Err(host_blocked(
            "下载地址不在官方 HTTPS 白名单内，已拒绝第三方镜像。",
        ));
    }
    Ok(url.to_string())
}

pub fn validate_official_https_url(raw: &str) -> Result<String> {
    validate_https_url_against(raw, ALLOWED_BOOTSTRAP_HOSTS)
}

pub fn component_can_download(comp: &ManifestComponent) -> bool {
    comp.mode != "guided_import_only"
        && comp.download_url.is_some()
        && (comp.archive_sha256.is_some() || comp.checksum_url.is_some())
}

fn parse_manifest_str(text: &str) -> Result<RuntimeManifest> {
    let manifest: RuntimeManifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| {
            ConfigError::new(
                "MANIFEST_INVALID",
                "runtime-manifest.json",
                "组件清单 JSON 无效。",
            )
        })?;
    if manifest.manifest_version != 1 {
        return Err(ConfigError::new(
            "MANIFEST_INVALID",
            "manifest_version",
            "不支持的组件清单版本。",
        ));
    }
    let mut seen = HashSet::new();
    for comp in &manifest.components {
        if !crate::id_valid(&comp.id) || !seen.insert(comp.id.as_str()) {
            return Err(ConfigError::new(
                "MANIFEST_INVALID",
                "components",
                "组件 ID 无效或重复。",
            ));
        }
        if let Some(ref url) = comp.download_url {
            validate_official_https_url(url)?;
        }
        if let Some(ref url) = comp.checksum_url {
            validate_official_https_url(url)?;
        }
        if comp.mode != "guided_import_only"
            && comp.download_url.is_some()
            && comp.archive_sha256.is_none()
            && comp.checksum_url.is_none()
        {
            return Err(ConfigError::new(
                "MANIFEST_INVALID",
                &comp.id,
                "支持自动下载的组件必须配置 archive_sha256 或 checksum_url。",
            ));
        }
        validate_https_url_against(&comp.official_page, ALLOWED_OFFICIAL_PAGE_HOSTS)?;
    }
    Ok(manifest)
}

pub fn load_manifest(root: &Path) -> Result<RuntimeManifest> {
    let path = owned_path(root, "runtime-manifest.json")?;
    if crate::profile::reject_reparse(root, &path).is_ok()
        && path.is_file()
        && let Ok(text) = fs::read_to_string(&path)
    {
        return parse_manifest_str(&text);
    }
    parse_manifest_str(EMBEDDED_MANIFEST_JSON)
}

fn find_component<'a>(manifest: &'a RuntimeManifest, id: &str) -> Result<&'a ManifestComponent> {
    manifest
        .components
        .iter()
        .find(|c| c.id == id)
        .ok_or_else(|| ConfigError::new("COMPONENT_UNKNOWN", id, "未知的运行组件标识。"))
}

fn is_module_enabled(settings: &Settings, gated: Option<&str>) -> bool {
    match gated {
        None => true,
        Some("firefox") => settings.modules.firefox,
        Some("langpack") => settings.modules.langpack,
        Some("hotspot") => settings.modules.hotspot,
        Some("usage") => settings.modules.usage,
        Some(_) => false,
    }
}

fn is_component_module_enabled(settings: &Settings, comp: &ManifestComponent) -> bool {
    if !settings.modules.app && matches!(comp.id.as_str(), "app" | "proxy-hook" | "langpack") {
        return false;
    }
    is_module_enabled(settings, comp.gated_by_module.as_deref())
}

fn component_effectively_required(comp: &ManifestComponent, settings: &Settings) -> bool {
    if settings.modules.app {
        comp.required
    } else {
        matches!(comp.id.as_str(), "mihomo" | "cli")
    }
}

fn assert_module_enabled(settings: &Settings, comp: &ManifestComponent) -> Result<()> {
    if !is_component_module_enabled(settings, comp) {
        let module = if !settings.modules.app
            && matches!(comp.id.as_str(), "app" | "proxy-hook" | "langpack")
        {
            "app"
        } else {
            comp.gated_by_module.as_deref().unwrap_or("unknown")
        };
        return Err(ConfigError::new(
            "MODULE_DISABLED",
            &format!("modules.{module}"),
            &format!("组件 {} 所属模块 {module} 未启用。", comp.id),
        ));
    }
    Ok(())
}

pub fn parse_checksum_for_asset(text: &str, filename: &str) -> Option<String> {
    let target = filename.trim().replace('\\', "/");
    let target_base = target
        .rsplit('/')
        .next()
        .unwrap_or(&target)
        .to_ascii_lowercase();
    let target_lower = target.to_ascii_lowercase();
    for line in text.lines() {
        let trimmed = line.trim().trim_start_matches('\u{feff}');
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let (Some(raw_hash), Some(raw_name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if raw_hash.len() != 64 || !raw_hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let name = raw_name
            .trim_start_matches('*')
            .trim_start_matches("./")
            .replace('\\', "/")
            .to_ascii_lowercase();
        let name_base = name.rsplit('/').next().unwrap_or(&name);
        if name == target_lower || name_base == target_base {
            return Some(raw_hash.to_ascii_lowercase());
        }
    }
    None
}

fn filename_from_url(url: &str) -> Option<String> {
    let before_query = url.split(['?', '#']).next().unwrap_or(url);
    let tail = before_query.rsplit('/').next()?;
    if tail.is_empty() || tail.contains("..") {
        return None;
    }
    Some(tail.to_string())
}

const CP437_HIGH: [char; 128] = [
    '\u{00C7}', '\u{00FC}', '\u{00E9}', '\u{00E2}', '\u{00E4}', '\u{00E0}', '\u{00E5}', '\u{00E7}',
    '\u{00EA}', '\u{00EB}', '\u{00E8}', '\u{00EF}', '\u{00EE}', '\u{00EC}', '\u{00C4}', '\u{00C5}',
    '\u{00C9}', '\u{00E6}', '\u{00C6}', '\u{00F4}', '\u{00F6}', '\u{00F2}', '\u{00FB}', '\u{00F9}',
    '\u{00FF}', '\u{00D6}', '\u{00DC}', '\u{00A2}', '\u{00A3}', '\u{00A5}', '\u{20A7}', '\u{0192}',
    '\u{00E1}', '\u{00ED}', '\u{00F3}', '\u{00FA}', '\u{00F1}', '\u{00D1}', '\u{00AA}', '\u{00BA}',
    '\u{00BF}', '\u{2310}', '\u{00AC}', '\u{00BD}', '\u{00BC}', '\u{00A1}', '\u{00AB}', '\u{00BB}',
    '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}', '\u{2561}', '\u{2562}', '\u{2556}',
    '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255D}', '\u{255C}', '\u{255B}', '\u{2510}',
    '\u{2514}', '\u{2534}', '\u{252C}', '\u{251C}', '\u{2500}', '\u{253C}', '\u{255E}', '\u{255F}',
    '\u{255A}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}', '\u{2550}', '\u{256C}', '\u{2567}',
    '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}', '\u{2558}', '\u{2552}', '\u{2553}', '\u{256B}',
    '\u{256A}', '\u{2518}', '\u{250C}', '\u{2588}', '\u{2584}', '\u{258C}', '\u{2590}', '\u{2580}',
    '\u{03B1}', '\u{00DF}', '\u{0393}', '\u{03C0}', '\u{03A3}', '\u{03C3}', '\u{00B5}', '\u{03C4}',
    '\u{03A6}', '\u{0398}', '\u{03A9}', '\u{03B4}', '\u{221E}', '\u{03C6}', '\u{03B5}', '\u{2229}',
    '\u{2261}', '\u{00B1}', '\u{2265}', '\u{2264}', '\u{2320}', '\u{2321}', '\u{00F7}', '\u{2248}',
    '\u{00B0}', '\u{2219}', '\u{00B7}', '\u{221A}', '\u{207F}', '\u{00B2}', '\u{25A0}', '\u{00A0}',
];

fn decode_zip_entry_name(name_bytes: &[u8], utf8_flag: bool) -> Result<String> {
    if let Ok(s) = std::str::from_utf8(name_bytes) {
        return Ok(s.to_string());
    }
    if utf8_flag {
        return Err(archive_unsafe(
            "ZIP 标记为 UTF-8 但文件名包含非法字节序列。",
        ));
    }
    let mut out = String::with_capacity(name_bytes.len());
    for &b in name_bytes {
        if b < 0x20 || b == 0x7f {
            return Err(archive_unsafe("ZIP 非 UTF-8 文件名包含控制字符。"));
        }
        if b < 0x80 {
            out.push(b as char);
        } else {
            out.push(CP437_HIGH[(b - 0x80) as usize]);
        }
    }
    Ok(out)
}

fn read_u16_le(buf: &[u8], off: usize) -> Option<u16> {
    let bytes: [u8; 2] = buf.get(off..off + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(bytes))
}

fn read_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn read_u64_le(buf: &[u8], off: usize) -> Option<u64> {
    let bytes: [u8; 8] = buf.get(off..off + 8)?.try_into().ok()?;
    Some(u64::from_le_bytes(bytes))
}

fn validate_zip_entry_name(name: &str) -> Result<()> {
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err(archive_unsafe("压缩包包含空路径或控制字符。"));
    }
    if name.starts_with('/') || name.starts_with('\\') {
        return Err(archive_unsafe("压缩包包含绝对路径条目。"));
    }
    if name.contains(':') {
        return Err(archive_unsafe("压缩包包含盘符或 NTFS 备用数据流路径。"));
    }
    for segment in name.split(['/', '\\']) {
        if segment == ".." {
            return Err(archive_unsafe("压缩包包含目录穿越（..）条目。"));
        }
        if !segment.is_empty() && (segment.ends_with(' ') || segment.ends_with('.')) {
            return Err(archive_unsafe("压缩包包含末尾带空格或点号的歧义路径。"));
        }
    }
    Ok(())
}

/// Pure-Rust ZIP Central Directory pre-validator run BEFORE any extraction.
pub fn prevalidate_zip(path: &Path) -> Result<ZipInspection> {
    let mut file =
        fs::File::open(path).map_err(|_| archive_unsafe("无法打开 ZIP 压缩包进行安全预检。"))?;
    let file_len = file
        .metadata()
        .map_err(|_| archive_unsafe("无法读取 ZIP 压缩包元数据。"))?
        .len();
    if file_len < 22 {
        return Err(archive_unsafe("文件过小，不是合法的 ZIP 压缩包。"));
    }
    let tail_len = file_len.min(MAX_EOCD_SCAN as u64) as usize;
    let tail_start = file_len - tail_len as u64;
    file.seek(SeekFrom::Start(tail_start))
        .map_err(|_| archive_unsafe("无法定位 ZIP 尾部。"))?;
    let mut tail = vec![0_u8; tail_len];
    file.read_exact(&mut tail)
        .map_err(|_| archive_unsafe("读取 ZIP 尾部失败。"))?;

    let mut eocd_rel = None;
    if tail_len >= 22 {
        for i in (0..=tail_len - 22).rev() {
            if tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06] {
                let comment_len = read_u16_le(&tail, i + 20).unwrap_or(u16::MAX) as usize;
                if i + 22 + comment_len == tail_len {
                    eocd_rel = Some(i);
                    break;
                }
            }
        }
    }
    let eocd_pos = eocd_rel.ok_or_else(|| archive_unsafe("未找到合法的 ZIP EOCD 记录。"))?;
    let eocd = &tail[eocd_pos..];
    let disk_no = read_u16_le(eocd, 4).ok_or_else(|| archive_unsafe("EOCD 字段截断。"))?;
    let cd_disk = read_u16_le(eocd, 6).ok_or_else(|| archive_unsafe("EOCD 字段截断。"))?;
    if disk_no != 0 || cd_disk != 0 {
        return Err(archive_unsafe("不支持分卷 ZIP 压缩包。"));
    }
    let entries_16 = read_u16_le(eocd, 10).ok_or_else(|| archive_unsafe("EOCD 字段截断。"))?;
    let cd_size_32 = read_u32_le(eocd, 12).ok_or_else(|| archive_unsafe("EOCD 字段截断。"))?;
    let cd_offset_32 = read_u32_le(eocd, 16).ok_or_else(|| archive_unsafe("EOCD 字段截断。"))?;

    let (entry_count, cd_size, cd_offset) = if entries_16 == u16::MAX
        || cd_size_32 == u32::MAX
        || cd_offset_32 == u32::MAX
    {
        if eocd_pos < 20 {
            return Err(archive_unsafe("缺少 ZIP64 EOCD 定位器。"));
        }
        let loc = &tail[eocd_pos - 20..eocd_pos];
        if loc[0..4] != [0x50, 0x4b, 0x06, 0x07] {
            return Err(archive_unsafe("ZIP64 EOCD 定位器签名无效。"));
        }
        let z64_offset = read_u64_le(loc, 8).ok_or_else(|| archive_unsafe("ZIP64 偏移截断。"))?;
        if z64_offset.saturating_add(56) > file_len {
            return Err(archive_unsafe("ZIP64 EOCD 记录越界。"));
        }
        file.seek(SeekFrom::Start(z64_offset))
            .map_err(|_| archive_unsafe("无法定位 ZIP64 EOCD 记录。"))?;
        let mut z64 = [0_u8; 56];
        file.read_exact(&mut z64)
            .map_err(|_| archive_unsafe("无法读取 ZIP64 EOCD 记录。"))?;
        if z64[0..4] != [0x50, 0x4b, 0x06, 0x06] {
            return Err(archive_unsafe("ZIP64 EOCD 签名无效。"));
        }
        let count = read_u64_le(&z64, 32).ok_or_else(|| archive_unsafe("ZIP64 条目数截断。"))?;
        let size = read_u64_le(&z64, 40).ok_or_else(|| archive_unsafe("ZIP64 目录长度截断。"))?;
        let offset = read_u64_le(&z64, 48).ok_or_else(|| archive_unsafe("ZIP64 目录偏移截断。"))?;
        (count, size, offset)
    } else {
        (
            u64::from(entries_16),
            u64::from(cd_size_32),
            u64::from(cd_offset_32),
        )
    };

    if entry_count == 0 {
        return Err(archive_unsafe("ZIP 压缩包为空。"));
    }
    if entry_count > MAX_ZIP_ENTRIES as u64 {
        return Err(archive_unsafe(&format!(
            "ZIP 条目数超出上限（最多 {MAX_ZIP_ENTRIES} 个）。"
        )));
    }
    if cd_offset
        .checked_add(cd_size)
        .is_none_or(|end| end > file_len)
        || cd_size > 32 * 1024 * 1024
    {
        return Err(archive_unsafe("ZIP 中央目录范围无效或超出安全上限。"));
    }

    file.seek(SeekFrom::Start(cd_offset))
        .map_err(|_| archive_unsafe("无法定位 ZIP 中央目录。"))?;
    let mut cd = vec![0_u8; cd_size as usize];
    file.read_exact(&mut cd)
        .map_err(|_| archive_unsafe("读取 ZIP 中央目录失败。"))?;

    let mut cursor = 0_usize;
    let mut total_uncompressed = 0_u64;
    let mut entries = Vec::with_capacity(entry_count as usize);

    for _ in 0..entry_count {
        if cursor.saturating_add(46) > cd.len() {
            return Err(archive_unsafe("ZIP 中央目录条目截断。"));
        }
        let header = &cd[cursor..cursor + 46];
        if header[0..4] != [0x50, 0x4b, 0x01, 0x02] {
            return Err(archive_unsafe("ZIP 中央目录条目签名无效。"));
        }
        let version_made_by =
            read_u16_le(header, 4).ok_or_else(|| archive_unsafe("CD 字段截断。"))?;
        let gp_flags = read_u16_le(header, 8).ok_or_else(|| archive_unsafe("CD 字段截断。"))?;
        let comp_size_32 =
            read_u32_le(header, 20).ok_or_else(|| archive_unsafe("CD 字段截断。"))?;
        let uncomp_size_32 =
            read_u32_le(header, 24).ok_or_else(|| archive_unsafe("CD 字段截断。"))?;
        let name_len =
            read_u16_le(header, 28).ok_or_else(|| archive_unsafe("CD 字段截断。"))? as usize;
        let extra_len =
            read_u16_le(header, 30).ok_or_else(|| archive_unsafe("CD 字段截断。"))? as usize;
        let comment_len =
            read_u16_le(header, 32).ok_or_else(|| archive_unsafe("CD 字段截断。"))? as usize;
        let external_attrs =
            read_u32_le(header, 38).ok_or_else(|| archive_unsafe("CD 字段截断。"))?;
        let local_offset_32 =
            read_u32_le(header, 42).ok_or_else(|| archive_unsafe("CD 字段截断。"))?;

        let meta_end = cursor
            .saturating_add(46)
            .saturating_add(name_len)
            .saturating_add(extra_len)
            .saturating_add(comment_len);
        if meta_end > cd.len() {
            return Err(archive_unsafe("ZIP 中央目录变长字段越界。"));
        }

        let name_bytes = &cd[cursor + 46..cursor + 46 + name_len];
        let name = decode_zip_entry_name(name_bytes, (gp_flags & 0x0800) != 0)?;
        validate_zip_entry_name(&name)?;

        // Reject Unix symlinks (S_IFLNK = 0o120000) unconditionally.
        let unix_mode = (external_attrs >> 16) & 0o170000;
        if unix_mode == 0o120000 {
            return Err(archive_unsafe("ZIP 包含符号链接条目，已拒绝解压。"));
        }
        // Reject Windows reparse points (FILE_ATTRIBUTE_REPARSE_POINT = 0x0400).
        let host_os = (version_made_by >> 8) as u8;
        if matches!(host_os, 0 | 10 | 11 | 14) && (external_attrs & 0x0400) != 0 {
            return Err(archive_unsafe(
                "ZIP 包含 Windows 重解析点条目，已拒绝解压。",
            ));
        }

        let mut uncomp_size = u64::from(uncomp_size_32);
        let mut comp_size = u64::from(comp_size_32);
        let mut local_offset = u64::from(local_offset_32);
        if uncomp_size_32 == u32::MAX || comp_size_32 == u32::MAX || local_offset_32 == u32::MAX {
            let extra = &cd[cursor + 46 + name_len..cursor + 46 + name_len + extra_len];
            let mut ep = 0_usize;
            let mut found_zip64 = false;
            while ep.saturating_add(4) <= extra.len() {
                let tag = read_u16_le(extra, ep).unwrap_or(0);
                let sz = read_u16_le(extra, ep + 2).unwrap_or(0) as usize;
                let data_end = ep.saturating_add(4).saturating_add(sz);
                if data_end > extra.len() {
                    return Err(archive_unsafe("ZIP64 扩展字段越界。"));
                }
                if tag == 0x0001 {
                    let payload = &extra[ep + 4..data_end];
                    let mut p = 0_usize;
                    if uncomp_size_32 == u32::MAX {
                        uncomp_size = read_u64_le(payload, p)
                            .ok_or_else(|| archive_unsafe("ZIP64 解压大小截断。"))?;
                        p += 8;
                    }
                    if comp_size_32 == u32::MAX {
                        comp_size = read_u64_le(payload, p)
                            .ok_or_else(|| archive_unsafe("ZIP64 压缩大小截断。"))?;
                        p += 8;
                    }
                    if local_offset_32 == u32::MAX {
                        local_offset = read_u64_le(payload, p)
                            .ok_or_else(|| archive_unsafe("ZIP64 本地文件偏移截断。"))?;
                    }
                    found_zip64 = true;
                    break;
                }
                ep = data_end;
            }
            if !found_zip64 {
                return Err(archive_unsafe("ZIP64 条目缺少扩展大小字段。"));
            }
        }
        if comp_size > MAX_ZIP_UNCOMPRESSED_BYTES {
            return Err(archive_unsafe("ZIP 压缩条目大小超出 1 GiB 安全上限。"));
        }

        // Defense-in-depth parity check: Local File Header signature & filename must match CD.
        if local_offset.saturating_add(30) > cd_offset {
            return Err(archive_unsafe("ZIP 本地文件头偏移越界。"));
        }
        file.seek(SeekFrom::Start(local_offset))
            .map_err(|_| archive_unsafe("无法定位 ZIP 本地文件头。"))?;
        let mut lfh = [0_u8; 30];
        file.read_exact(&mut lfh)
            .map_err(|_| archive_unsafe("读取 ZIP 本地文件头失败。"))?;
        if lfh[0..4] != [0x50, 0x4b, 0x03, 0x04] {
            return Err(archive_unsafe("ZIP 本地文件头签名无效。"));
        }
        let lfh_name_len =
            read_u16_le(&lfh, 26).ok_or_else(|| archive_unsafe("LFH 文件名长度截断。"))? as usize;
        if lfh_name_len != name_len
            || local_offset
                .saturating_add(30)
                .saturating_add(lfh_name_len as u64)
                > cd_offset
        {
            return Err(archive_unsafe("ZIP 本地文件头与中央目录文件名长度不一致。"));
        }
        let mut lfh_name = vec![0_u8; lfh_name_len];
        file.read_exact(&mut lfh_name)
            .map_err(|_| archive_unsafe("读取 ZIP 本地文件名失败。"))?;
        if lfh_name.as_slice() != name_bytes {
            return Err(archive_unsafe(
                "ZIP 本地文件头与中央目录文件名不一致，已拒绝解压。",
            ));
        }

        total_uncompressed = total_uncompressed
            .checked_add(uncomp_size)
            .ok_or_else(|| archive_unsafe("ZIP 解压总大小溢出。"))?;
        if total_uncompressed > MAX_ZIP_UNCOMPRESSED_BYTES {
            return Err(archive_unsafe("ZIP 解压总大小超出 1 GiB 安全上限。"));
        }

        entries.push(name);
        cursor = meta_end;
    }

    if cursor != cd.len() {
        return Err(archive_unsafe("ZIP 中央目录末尾存在未预期数据。"));
    }

    Ok(ZipInspection {
        entry_count: entries.len(),
        total_uncompressed_bytes: total_uncompressed,
        entries,
    })
}

fn verify_tree_safe(root: &Path, dir: &Path) -> Result<(usize, u64)> {
    let mut files = 0_usize;
    let mut bytes = 0_u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        crate::profile::reject_reparse(root, &current)?;
        let iter =
            fs::read_dir(&current).map_err(|_| archive_unsafe("无法遍历暂存目录进行安全复检。"))?;
        for entry in iter {
            let entry = entry.map_err(|_| archive_unsafe("读取暂存目录项失败。"))?;
            let path = entry.path();
            crate::profile::reject_reparse(root, &path)?;
            let meta = fs::symlink_metadata(&path)
                .map_err(|_| archive_unsafe("无法读取暂存文件元数据。"))?;
            if meta.file_type().is_symlink() {
                return Err(archive_unsafe("暂存目录包含符号链接，已拒绝安装。"));
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                files += 1;
                if files > MAX_STAGING_FILES {
                    return Err(archive_unsafe(&format!(
                        "文件数量超出上限（最多 {MAX_STAGING_FILES} 个）。"
                    )));
                }
                bytes = bytes
                    .checked_add(meta.len())
                    .ok_or_else(|| archive_unsafe("文件总大小溢出。"))?;
                if bytes > MAX_STAGING_BYTES {
                    return Err(archive_unsafe("文件总大小超出 1 GiB 安全上限。"));
                }
            }
        }
    }
    Ok((files, bytes))
}

fn copy_tree_readonly_source(
    root: &Path,
    src_dir: &Path,
    dst_dir: &Path,
    files: &mut usize,
    bytes: &mut u64,
) -> Result<()> {
    let src_meta = fs::symlink_metadata(src_dir).map_err(|_| {
        ConfigError::new("IMPORT_SOURCE_INVALID", "source_path", "无法读取源目录。")
    })?;
    if src_meta.file_type().is_symlink() || !src_meta.is_dir() {
        return Err(archive_unsafe("源目录不能是符号链接。"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (src_meta.file_attributes() & 0x0400) != 0 {
            return Err(archive_unsafe("源目录不能是重解析点或目录联接。"));
        }
    }
    fs::create_dir_all(dst_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "staging", "无法创建暂存目录。"))?;
    crate::profile::reject_reparse(root, dst_dir)?;
    let entries = fs::read_dir(src_dir).map_err(|_| {
        ConfigError::new("IMPORT_SOURCE_INVALID", "source_path", "无法读取源目录项。")
    })?;
    for entry in entries {
        let entry = entry.map_err(|_| {
            ConfigError::new("IMPORT_SOURCE_INVALID", "source_path", "读取源目录项失败。")
        })?;
        let sp = entry.path();
        let meta = fs::symlink_metadata(&sp).map_err(|_| {
            ConfigError::new(
                "IMPORT_SOURCE_INVALID",
                "source_path",
                "无法读取源文件元数据。",
            )
        })?;
        if meta.file_type().is_symlink() {
            return Err(archive_unsafe("源目录包含符号链接，已拒绝导入。"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if (meta.file_attributes() & 0x0400) != 0 {
                return Err(archive_unsafe("源目录包含重解析点，已拒绝导入。"));
            }
        }
        let dp = dst_dir.join(entry.file_name());
        if meta.is_dir() {
            copy_tree_readonly_source(root, &sp, &dp, files, bytes)?;
        } else if meta.is_file() {
            *files += 1;
            if *files > MAX_STAGING_FILES {
                return Err(archive_unsafe("导入文件数量超出 4096 上限。"));
            }
            *bytes = bytes
                .checked_add(meta.len())
                .ok_or_else(|| archive_unsafe("导入总大小溢出。"))?;
            if *bytes > MAX_STAGING_BYTES {
                return Err(archive_unsafe("导入总大小超出 1 GiB 上限。"));
            }
            fs::copy(&sp, &dp)
                .map_err(|_| ConfigError::new("FILE_WRITE", "staging", "复制源导入文件失败。"))?;
        }
    }
    Ok(())
}

fn find_content_root(staging: &Path, comp: &ManifestComponent) -> Option<PathBuf> {
    let direct = staging.join(&comp.entry_rel);
    if direct.is_file() {
        return Some(staging.to_path_buf());
    }
    if let Some(ref pattern) = comp.archive_entry_match {
        let lower_pat = pattern.to_ascii_lowercase();
        let mut stack = vec![staging.to_path_buf()];
        while let Some(cur) = stack.pop() {
            let Ok(iter) = fs::read_dir(&cur) else {
                continue;
            };
            for entry in iter.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.is_file() {
                    let fname = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    if fname.contains(&lower_pat) && fname.ends_with(".exe") {
                        let target = staging.join(&comp.entry_rel);
                        if fs::rename(&p, &target).is_ok() || fs::copy(&p, &target).is_ok() {
                            return Some(staging.to_path_buf());
                        }
                    }
                }
            }
        }
    }
    // Check single nested wrapper directory (common in GitHub Release and Firefox zips).
    let entries: Vec<_> = fs::read_dir(staging).ok()?.filter_map(|e| e.ok()).collect();
    if entries.len() == 1 && entries[0].path().is_dir() {
        let inner = entries[0].path();
        if inner.join(&comp.entry_rel).is_file() {
            return Some(inner);
        }
        // Check one level deeper just in case (e.g., core/firefox.exe).
        if let Ok(sub) = fs::read_dir(&inner) {
            for e in sub.flatten() {
                let sp = e.path();
                if sp.is_dir() && sp.join(&comp.entry_rel).is_file() {
                    return Some(sp);
                }
            }
        }
    }
    None
}

fn temp_stamp() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

struct StagingGuard(PathBuf);

impl Drop for StagingGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn atomic_copy_file(root: &Path, src: &Path, dst: &Path) -> Result<()> {
    let parent = dst
        .parent()
        .ok_or_else(|| ConfigError::new("FILE_WRITE", "target", "目标文件缺少父目录。"))?;
    crate::profile::reject_reparse(root, parent)?;
    fs::create_dir_all(parent)
        .map_err(|_| ConfigError::new("FILE_WRITE", "target", "无法建立目标目录。"))?;
    crate::profile::reject_reparse(root, dst)?;
    let bytes = fs::read(src)
        .map_err(|_| ConfigError::new("FILE_READ", "staging", "无法读取暂存文件。"))?;
    atomic_write(dst, &bytes)
}

fn atomic_copy_file_streaming(root: &Path, src: &Path, dst: &Path) -> Result<()> {
    let parent = dst
        .parent()
        .ok_or_else(|| ConfigError::new("FILE_WRITE", "target", "目标文件缺少父目录。"))?;
    crate::profile::reject_reparse(root, parent)?;
    fs::create_dir_all(parent)
        .map_err(|_| ConfigError::new("FILE_WRITE", "target", "无法建立目标目录。"))?;
    crate::profile::reject_reparse(root, dst)?;
    let mut reader = fs::File::open(src)
        .map_err(|_| ConfigError::new("FILE_READ", "staging", "无法打开暂存文件。"))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|_| ConfigError::new("FILE_WRITE", "target", "无法创建目标临时文件。"))?;
    std::io::copy(&mut reader, &mut temp)
        .and_then(|_| temp.as_file().sync_all())
        .map_err(|_| ConfigError::new("FILE_WRITE", "target", "写入目标临时文件失败。"))?;
    temp.persist(dst)
        .map_err(|_| ConfigError::new("FILE_WRITE", "target", "原子替换目标文件失败。"))?;
    Ok(())
}

fn copy_dir_recursive_for_swap(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)
        .map_err(|_| ConfigError::new("FILE_WRITE", "target", "无法创建切换目录。"))?;
    let iter = fs::read_dir(src)
        .map_err(|_| ConfigError::new("FILE_READ", "staging", "无法读取暂存目录。"))?;
    for entry in iter {
        let entry =
            entry.map_err(|_| ConfigError::new("FILE_READ", "staging", "读取暂存项失败。"))?;
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        let meta = fs::symlink_metadata(&sp)
            .map_err(|_| ConfigError::new("FILE_READ", "staging", "读取暂存元数据失败。"))?;
        if meta.is_dir() {
            copy_dir_recursive_for_swap(&sp, &dp)?;
        } else if meta.is_file() {
            fs::copy(&sp, &dp)
                .map_err(|_| ConfigError::new("FILE_WRITE", "target", "复制暂存文件失败。"))?;
        }
    }
    Ok(())
}

struct SlotSwapGuard {
    slot_dir: PathBuf,
    backup_dir: Option<PathBuf>,
    committed: bool,
}

impl SlotSwapGuard {
    fn noop(slot_dir: &Path) -> Self {
        Self {
            slot_dir: slot_dir.to_path_buf(),
            backup_dir: None,
            committed: true,
        }
    }

    fn commit(mut self) {
        self.committed = true;
        if let Some(backup) = self.backup_dir.take() {
            let _ = fs::remove_dir_all(backup);
        }
    }
}

impl Drop for SlotSwapGuard {
    fn drop(&mut self) {
        if !self.committed {
            if let Some(backup) = self.backup_dir.take() {
                if self.slot_dir.exists() {
                    let _ = fs::remove_dir_all(&self.slot_dir);
                }
                let _ = fs::rename(&backup, &self.slot_dir);
            } else if self.slot_dir.exists() {
                let _ = fs::remove_dir_all(&self.slot_dir);
            }
        }
    }
}

fn swap_directory_slot(
    root: &Path,
    content_root: &Path,
    slot_dir: &Path,
    preserve_files: &[&str],
) -> Result<SlotSwapGuard> {
    let parent = slot_dir
        .parent()
        .ok_or_else(|| ConfigError::new("FILE_WRITE", "target", "目标槽位缺少父目录。"))?;
    crate::profile::reject_reparse(root, parent)?;
    fs::create_dir_all(parent)
        .map_err(|_| ConfigError::new("FILE_WRITE", "target", "无法建立目标父目录。"))?;
    crate::profile::reject_reparse(root, slot_dir)?;

    let slot_name = slot_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("slot");
    let stamp = temp_stamp();
    let incoming = parent.join(format!(".{slot_name}.incoming-{stamp}"));
    let backup = parent.join(format!(".{slot_name}.backup-{stamp}"));

    if let Err(err) = copy_dir_recursive_for_swap(content_root, &incoming) {
        let _ = fs::remove_dir_all(&incoming);
        return Err(err);
    }

    // Preserve pre-existing files (e.g. version.dll/config.json when importing app).
    if slot_dir.is_dir() {
        for rel in preserve_files {
            let old_file = slot_dir.join(rel);
            let new_file = incoming.join(rel);
            if old_file.is_file() && !new_file.exists() {
                if let Some(p) = new_file.parent() {
                    let _ = fs::create_dir_all(p);
                }
                let _ = fs::copy(&old_file, &new_file);
            }
        }
    }

    let had_existing = slot_dir.exists();
    if had_existing && fs::rename(slot_dir, &backup).is_err() {
        let _ = fs::remove_dir_all(&incoming);
        return Err(ConfigError::new(
            "COMPONENT_SWAP_FAILED",
            "target_slot",
            "无法备份现有组件目录（可能被进程占用）。",
        ));
    }
    if fs::rename(&incoming, slot_dir).is_err() {
        if had_existing {
            let _ = fs::rename(&backup, slot_dir);
        }
        let _ = fs::remove_dir_all(&incoming);
        return Err(ConfigError::new(
            "COMPONENT_SWAP_FAILED",
            "target_slot",
            "无法将新组件目录切换至目标槽位，已尝试回滚。",
        ));
    }
    Ok(SlotSwapGuard {
        slot_dir: slot_dir.to_path_buf(),
        backup_dir: had_existing.then_some(backup),
        committed: false,
    })
}

fn slot_uses_single_file_install(comp: &ManifestComponent) -> bool {
    matches!(comp.id.as_str(), "mihomo" | "node" | "cli")
}

fn app_dir_from_settings(root: &Path, settings: &Settings) -> Result<PathBuf> {
    let app_exe = owned_path(root, &settings.paths.app)?;
    let dir = app_exe
        .parent()
        .ok_or_else(|| ConfigError::new("APP_PATH", "paths.app", "App 路径缺少父目录。"))?
        .to_path_buf();
    crate::profile::reject_reparse(root, &dir)?;
    Ok(dir)
}

fn render_hook_proxy_config(app_port: u16) -> Result<Value> {
    let mut cfg: Value = serde_json::from_str(EMBEDDED_HOOK_PROXY_CONFIG).map_err(|_| {
        ConfigError::new(
            "HOOK_CONFIG_TEMPLATE",
            "templates/hook/proxy-config.template.json",
            "内嵌代理挂钩模板无效。",
        )
    })?;
    cfg["proxy"]["port"] = json!(app_port);
    if cfg["proxy"]["type"] != "socks5" || cfg["proxy"]["host"] != "127.0.0.1" {
        return Err(ConfigError::new(
            "HOOK_CONFIG_TEMPLATE",
            "proxy",
            "内嵌代理挂钩模板必须锁定回环 SOCKS5。",
        ));
    }
    Ok(cfg)
}

fn deploy_proxy_hook_files(
    root: &Path,
    settings: &Settings,
    hook_slot: &Path,
) -> Result<Vec<String>> {
    let mut deployed = Vec::new();
    let dll_src = hook_slot.join("version.dll");
    if !dll_src.is_file() {
        return Err(ConfigError::new(
            "COMPONENT_MISSING",
            "proxy-hook",
            "proxy-hook 槽位缺少 version.dll。",
        ));
    }
    let rendered = render_hook_proxy_config(settings.proxy.app_port)?;
    let rendered_bytes = serde_json::to_vec_pretty(&rendered)
        .map_err(|_| ConfigError::new("SERIALIZE", "proxy-hook", "无法序列化挂钩配置。"))?;

    let slot_cfg = hook_slot.join("proxy-config.json");
    crate::profile::reject_reparse(root, &slot_cfg)?;
    atomic_write(&slot_cfg, &rendered_bytes)?;
    deployed.push(slot_cfg.to_string_lossy().into_owned());

    let app_dir = app_dir_from_settings(root, settings)?;
    fs::create_dir_all(&app_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "paths.app", "无法建立 runtime/app 目录。"))?;
    let dll_dst = app_dir.join("version.dll");
    atomic_copy_file(root, &dll_src, &dll_dst)?;
    deployed.push(dll_dst.to_string_lossy().into_owned());

    let cfg_dst = app_dir.join("config.json");
    crate::profile::reject_reparse(root, &cfg_dst)?;
    atomic_write(&cfg_dst, &rendered_bytes)?;
    deployed.push(cfg_dst.to_string_lossy().into_owned());
    Ok(deployed)
}

#[cfg(windows)]
fn run_post_install_hook(
    root: &Path,
    settings: &Settings,
    manifest: &RuntimeManifest,
    comp: &ManifestComponent,
    slot_dir: &Path,
) -> Result<Vec<String>> {
    let mut deployed = Vec::new();
    match comp.id.as_str() {
        "firefox" => {
            let exe = check_firefox_binary_fence(
                root,
                &slot_dir.join(&comp.entry_rel).to_string_lossy(),
            )?;
            let policy_path = crate::control::firefox::ensure_firefox_policy(
                root,
                &exe,
                settings.proxy.firefox_port,
            )?;
            deployed.push(policy_path.to_string_lossy().into_owned());
        }
        "proxy-hook" => {
            deployed.extend(deploy_proxy_hook_files(root, settings, slot_dir)?);
        }
        "app" => {
            let app_dir = app_dir_from_settings(root, settings)?;
            let hook_slot_rel = manifest
                .components
                .iter()
                .find(|c| c.id == "proxy-hook")
                .map(|c| c.target_slot.as_str())
                .ok_or_else(|| {
                    ConfigError::new(
                        "MANIFEST_INVALID",
                        "proxy-hook",
                        "组件清单缺少 proxy-hook 槽位定义。",
                    )
                })?;
            let hook_slot = owned_path(root, hook_slot_rel)?;
            if (!app_dir.join("version.dll").is_file() || !app_dir.join("config.json").is_file())
                && hook_slot.join("version.dll").is_file()
            {
                deployed.extend(deploy_proxy_hook_files(root, settings, &hook_slot)?);
            }
        }
        _ => {}
    }
    Ok(deployed)
}

#[cfg(windows)]
fn extract_zip_to_staging(zip_path: &Path, staging_dir: &Path) -> Result<()> {
    let tar = update::system_exe("tar.exe")?;
    let args = vec![
        "-xf".into(),
        zip_path.to_string_lossy().into_owned(),
        "-C".into(),
        staging_dir.to_string_lossy().into_owned(),
    ];
    let output = crate::win32::run_captured(
        &tar,
        &args,
        staging_dir,
        &[],
        std::time::Duration::from_secs(120),
        64 * 1024,
        64 * 1024,
    )?;
    if output.exit_code != Some(0) {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let detail = stderr
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or("tar 解压失败。")
            .chars()
            .take(180)
            .collect::<String>();
        return Err(ConfigError::new(
            "ARCHIVE_EXTRACT_FAILED",
            "archive",
            &format!("解压 ZIP 压缩包失败：{detail}"),
        ));
    }
    Ok(())
}

/// Verifies a downloaded `.part` file against `expected_sha256`. On mismatch,
/// deletes the `.part` file immediately and returns `CHECKSUM_MISMATCH`.
pub fn verify_part_sha256_or_delete(part_path: &Path, expected_sha256: &str) -> Result<String> {
    let actual = hash_file(part_path)?;
    if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
        let _ = fs::remove_file(part_path);
        return Err(ConfigError::new(
            "CHECKSUM_MISMATCH",
            "sha256",
            "下载文件 SHA-256 与官方校验和不一致，已删除临时文件。",
        ));
    }
    Ok(actual)
}

pub fn resolve_expected_archive_sha256(
    comp: &ManifestComponent,
    fetched_checksum_text: Option<&str>,
) -> Result<String> {
    if let Some(ref pinned) = comp.archive_sha256
        && pinned.len() == 64
        && pinned.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Ok(pinned.to_ascii_lowercase());
    }
    if let Some(text) = fetched_checksum_text
        && let Some(url) = comp.download_url.as_deref()
        && let Some(name) = filename_from_url(url)
        && let Some(hash) = parse_checksum_for_asset(text, &name)
    {
        return Ok(hash);
    }
    Err(ConfigError::new(
        "CHECKSUM_UNAVAILABLE",
        &comp.id,
        "缺少权威 SHA-256 校验和，拒绝安装未经校验的远程下载文件；请改用官方页面下载后离线导入。",
    ))
}

pub fn validate_effective_download_url(
    effective_url: &str,
    part_to_delete: Option<&Path>,
) -> Result<String> {
    match validate_official_https_url(effective_url.trim()) {
        Ok(url) => Ok(url),
        Err(_) => {
            if let Some(part) = part_to_delete {
                let _ = fs::remove_file(part);
            }
            Err(host_blocked(
                "重定向后的最终地址不在官方 HTTPS 白名单内，已删除临时文件并拒绝安装。",
            ))
        }
    }
}

#[cfg(windows)]
fn fetch_checksum_text(
    root: &Path,
    state_dir: &Path,
    url: &str,
    route: &update::NetworkRoute,
) -> Result<String> {
    validate_official_https_url(url)?;
    let _proxy_cfg = match route.proxy_url() {
        Some(p) => Some(update::write_curl_proxy_config(state_dir, p)?),
        None => None,
    };
    fs::create_dir_all(state_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "state", "无法建立状态目录。"))?;
    let checksum_tmp = tempfile::NamedTempFile::new_in(state_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "checksum_url", "无法建立校验和临时文件。"))?;
    let curl = update::system_exe("curl.exe")?;
    let mut args = vec![
        "--silent".into(),
        "--show-error".into(),
        "--fail".into(),
        "--location".into(),
        "--proto".into(),
        "=https".into(),
        "--proto-redir".into(),
        "=https".into(),
        "--max-redirs".into(),
        "5".into(),
        "--connect-timeout".into(),
        "10".into(),
        "--max-time".into(),
        "30".into(),
        "-o".into(),
        checksum_tmp.path().to_string_lossy().into_owned(),
        "-w".into(),
        "%{url_effective}".into(),
    ];
    if let Some(ref cfg) = _proxy_cfg {
        args.push("--config".into());
        args.push(cfg.path().to_string_lossy().into_owned());
    }
    args.push(url.to_string());
    let output = crate::win32::run_captured(
        &curl,
        &args,
        root,
        &[],
        std::time::Duration::from_secs(40),
        16 * 1024,
        16 * 1024,
    )?;
    if output.exit_code != Some(0) || output.stdout_truncated {
        return Err(ConfigError::new(
            "CHECKSUM_UNAVAILABLE",
            "checksum_url",
            "无法从官方地址获取校验和文件。",
        ));
    }
    let effective = std::str::from_utf8(&output.stdout).unwrap_or("");
    validate_effective_download_url(effective, Some(checksum_tmp.path()))?;
    let mut file = fs::File::open(checksum_tmp.path()).map_err(|_| {
        ConfigError::new(
            "CHECKSUM_UNAVAILABLE",
            "checksum_url",
            "无法读取校验和临时文件。",
        )
    })?;
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(MAX_CHECKSUM_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| {
            ConfigError::new(
                "CHECKSUM_UNAVAILABLE",
                "checksum_url",
                "读取校验和临时文件失败。",
            )
        })?;
    if bytes.len() as u64 > MAX_CHECKSUM_BYTES {
        return Err(ConfigError::new(
            "CHECKSUM_UNAVAILABLE",
            "checksum_url",
            "官方校验和文件超出大小上限。",
        ));
    }
    std::str::from_utf8(&bytes)
        .map(str::to_string)
        .map_err(|_| {
            ConfigError::new(
                "CHECKSUM_UNAVAILABLE",
                "checksum_url",
                "官方校验和文件不是有效 UTF-8 文本。",
            )
        })
}

#[cfg(windows)]
fn download_file_to_part(
    root: &Path,
    state_dir: &Path,
    url: &str,
    part_path: &Path,
    route: &update::NetworkRoute,
) -> Result<()> {
    validate_official_https_url(url)?;
    let _proxy_cfg = match route.proxy_url() {
        Some(p) => Some(update::write_curl_proxy_config(state_dir, p)?),
        None => None,
    };
    if let Some(parent) = part_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|_| ConfigError::new("FILE_WRITE", "downloads", "无法建立下载缓存目录。"))?;
        crate::profile::reject_reparse(root, parent)?;
    }
    crate::profile::reject_reparse(root, part_path)?;
    let curl = update::system_exe("curl.exe")?;
    let mut args = vec![
        "--silent".into(),
        "--show-error".into(),
        "--fail".into(),
        "--location".into(),
        "--proto".into(),
        "=https".into(),
        "--proto-redir".into(),
        "=https".into(),
        "--max-redirs".into(),
        "5".into(),
        "--retry".into(),
        "3".into(),
        "--retry-delay".into(),
        "2".into(),
        "--continue-at".into(),
        "-".into(),
        "--connect-timeout".into(),
        "15".into(),
        "--max-time".into(),
        "600".into(),
        "-o".into(),
        part_path.to_string_lossy().into_owned(),
        "-w".into(),
        "%{url_effective}".into(),
    ];
    if let Some(ref cfg) = _proxy_cfg {
        args.push("--config".into());
        args.push(cfg.path().to_string_lossy().into_owned());
    }
    args.push(url.to_string());
    let output = crate::win32::run_captured(
        &curl,
        &args,
        root,
        &[],
        std::time::Duration::from_secs(620),
        16 * 1024,
        16 * 1024,
    )?;
    if output.exit_code != Some(0) {
        return Err(ConfigError::new(
            "BOOTSTRAP_DOWNLOAD_FAILED",
            "download",
            "官方组件下载失败，请检查代理或网络设置。",
        ));
    }
    let effective = std::str::from_utf8(&output.stdout).unwrap_or("");
    validate_effective_download_url(effective, Some(part_path))?;
    Ok(())
}

fn check_firefox_policy_readonly(policy_path: &Path, expected_port: u16) -> Result<()> {
    let bytes = fs::read(policy_path).map_err(|_| {
        ConfigError::new(
            "FIREFOX_POLICY",
            "firefox.policy",
            "无法读取 Firefox 策略文件。",
        )
    })?;
    let policy: Value = serde_json::from_slice(&bytes).map_err(|_| {
        ConfigError::new(
            "FIREFOX_POLICY",
            "firefox.policy",
            "Firefox 策略文件 JSON 无效。",
        )
    })?;
    let proxy = &policy["policies"]["Proxy"];
    let prefs = &policy["policies"]["Preferences"];
    let target_socks = format!("127.0.0.1:{expected_port}");
    if proxy["Mode"] != "manual"
        || proxy["SOCKSVersion"] != 5
        || proxy["SOCKSProxy"] != target_socks
        || proxy["UseProxyForDNS"] != true
        || prefs["network.proxy.failover_direct"]["Value"] != false
        || prefs["network.proxy.allow_hijacking_localhost"]["Value"] != false
        || prefs["network.proxy.no_proxies_on"]["Value"] != "localhost, 127.0.0.1"
        || prefs["media.peerconnection.enabled"]["Value"] != false
        || prefs["network.dns.disableIPv6"]["Value"] != true
    {
        return Err(ConfigError::new(
            "FIREFOX_POLICY",
            "firefox.policy",
            "Firefox 的 SOCKS5、端口、禁止直连或防泄露策略与当前配置不符。",
        ));
    }
    Ok(())
}

fn resolve_installed_entry_path(
    root: &Path,
    settings: &Settings,
    comp: &ManifestComponent,
) -> Option<PathBuf> {
    let slot_entry = owned_path(root, &comp.target_slot)
        .ok()
        .map(|slot| slot.join(&comp.entry_rel));
    if let Some(ref ep) = slot_entry
        && crate::profile::reject_reparse(root, ep).is_ok()
        && ep.is_file()
    {
        return slot_entry;
    }
    let fallback = match comp.id.as_str() {
        "mihomo" => owned_path(root, &settings.paths.mihomo).ok(),
        "node" => owned_path(root, &settings.paths.node).ok(),
        "app" => owned_path(root, &settings.paths.app).ok(),
        "cli" => owned_path(root, &settings.paths.cli).ok(),
        "firefox" => owned_path(root, &settings.paths.firefox).ok(),
        "langpack" => owned_path(root, &settings.langpack.directory)
            .ok()
            .map(|dir| dir.join(&comp.entry_rel)),
        "proxy-hook" => app_dir_from_settings(root, settings)
            .ok()
            .map(|dir| dir.join("version.dll")),
        _ => None,
    };
    if let Some(ref ep) = fallback
        && crate::profile::reject_reparse(root, ep).is_ok()
        && ep.is_file()
    {
        return fallback;
    }
    slot_entry
}

fn inspect_component_state(
    root: &Path,
    settings: &Settings,
    comp: &ManifestComponent,
) -> (Value, Vec<Value>) {
    let mut issues = Vec::new();
    let module_enabled = is_component_module_enabled(settings, comp);
    let required_effective = component_effectively_required(comp, settings);
    let can_download = component_can_download(comp);
    let entry_path = resolve_installed_entry_path(root, settings, comp);
    let mut installed = false;
    let mut actual_sha256: Option<String> = None;
    let mut checksum_matched: Option<bool> = None;
    let mut status = if !module_enabled {
        "disabled_by_module"
    } else {
        "missing"
    };

    if let Some(ref ep) = entry_path
        && crate::profile::reject_reparse(root, ep).is_ok()
        && ep.is_file()
    {
        installed = true;
        if let Ok(hash) = hash_file(ep) {
            if let Some(ref expected) = comp.binary_sha256 {
                checksum_matched = Some(hash.eq_ignore_ascii_case(expected));
            }
            actual_sha256 = Some(hash);
        }
        status = if checksum_matched == Some(false) {
            "checksum_mismatch"
        } else {
            "installed"
        };

        if comp.id == "firefox" {
            if let Err(err) = check_firefox_binary_fence(root, &ep.to_string_lossy()) {
                status = "fence_violation";
                issues.push(json!({"id": comp.id, "code": err.code, "message": err.message}));
            } else if module_enabled {
                let policy = ep
                    .parent()
                    .map(|d| d.join("distribution").join("policies.json"));
                if policy.as_ref().is_none_or(|p| !p.is_file()) {
                    status = "policy_missing";
                    issues.push(json!({
                        "id": comp.id,
                        "code": "FIREFOX_POLICY_MISSING",
                        "message": "缺少 runtime/firefox/distribution/policies.json。"
                    }));
                } else if let Some(ref policy_path) = policy
                    && let Err(err) =
                        check_firefox_policy_readonly(policy_path, settings.proxy.firefox_port)
                {
                    status = "policy_invalid";
                    issues.push(json!({"id": comp.id, "code": err.code, "message": err.message}));
                }
            }
        }
        if comp.id == "proxy-hook"
            && let Ok(app_dir) = app_dir_from_settings(root, settings)
        {
            let dll = app_dir.join("version.dll");
            let cfg = app_dir.join("config.json");
            if !dll.is_file() || !cfg.is_file() {
                status = "hook_not_staged";
                issues.push(json!({
                    "id": comp.id,
                    "code": "HOOK_NOT_STAGED",
                    "message": "proxy-hook 尚未部署至 runtime/app/（缺少 version.dll 或 config.json）。"
                }));
            } else if let Ok(text) = fs::read(&cfg)
                && let Ok(val) = serde_json::from_slice::<Value>(&text)
            {
                if val["proxy"]["type"] != "socks5"
                    || val["proxy"]["host"] != "127.0.0.1"
                    || val["proxy"]["port"].as_u64() != Some(u64::from(settings.proxy.app_port))
                {
                    status = "hook_config_mismatch";
                    issues.push(json!({
                        "id": comp.id,
                        "code": "HOOK_CONFIG_MISMATCH",
                        "message": "runtime/app/config.json 代理端口或模式与当前配置不一致。"
                    }));
                }
            } else {
                status = "hook_config_mismatch";
                issues.push(json!({
                    "id": comp.id,
                    "code": "APP_CONFIG",
                    "message": "无法解析 runtime/app/config.json。"
                }));
            }
        }
        if checksum_matched == Some(false) {
            issues.push(json!({
                "id": comp.id,
                "code": "CHECKSUM_MISMATCH",
                "message": "组件 SHA-256 与清单固定基准不一致。"
            }));
        }
    } else if !module_enabled {
        status = "disabled_by_module";
    } else if required_effective {
        issues.push(json!({
            "id": comp.id,
            "code": "COMPONENT_MISSING",
            "message": format!("缺少必需组件 {}。", comp.id)
        }));
    }

    let row = json!({
        "id": comp.id,
        "display_name": comp.display_name,
        "pinned_version": comp.pinned_version,
        "license": comp.license,
        "required": required_effective,
        "gated_by_module": comp.gated_by_module,
        "module_enabled": module_enabled,
        "mode": comp.mode,
        "target_slot": comp.target_slot,
        "entry_rel": comp.entry_rel,
        "official_page": comp.official_page,
        "download_url": comp.download_url,
        "can_download": can_download,
        "installed": installed,
        "installed_path": if installed {
            entry_path.map(|p| p.to_string_lossy().into_owned())
        } else {
            None
        },
        "actual_sha256": actual_sha256,
        "expected_sha256": comp.binary_sha256,
        "checksum_matched": checksum_matched,
        "status": status
    });
    (row, issues)
}

pub fn get_runtime_components(root: &Path, settings: &Settings) -> Result<Value> {
    let manifest = load_manifest(root)?;
    let mut rows = Vec::with_capacity(manifest.components.len());
    let mut missing_required = Vec::new();
    for comp in &manifest.components {
        let (row, _) = inspect_component_state(root, settings, comp);
        if component_effectively_required(comp, settings) && row["installed"] != true {
            missing_required.push(comp.id.clone());
        }
        rows.push(row);
    }
    Ok(json!({
        "manifest_version": manifest.manifest_version,
        "components": rows,
        "ready_for_launch": missing_required.is_empty(),
        "missing_required": missing_required
    }))
}

pub fn verify_runtime_components(
    root: &Path,
    settings: &Settings,
    filter_id: Option<&str>,
) -> Result<Value> {
    let manifest = load_manifest(root)?;
    let selected: Vec<&ManifestComponent> = if let Some(id) = filter_id {
        vec![find_component(&manifest, id)?]
    } else {
        manifest.components.iter().collect()
    };
    let mut rows = Vec::with_capacity(selected.len());
    let mut all_issues = Vec::new();
    let mut all_required_ready = true;
    for comp in selected {
        let (row, mut issues) = inspect_component_state(root, settings, comp);
        if component_effectively_required(comp, settings) && row["status"] != "installed" {
            all_required_ready = false;
        }
        rows.push(row);
        all_issues.append(&mut issues);
    }
    Ok(json!({
        "manifest_version": manifest.manifest_version,
        "components": rows,
        "all_required_ready": all_required_ready,
        "issues": all_issues
    }))
}

#[cfg(windows)]
pub fn install_runtime_component(
    root: &Path,
    settings: &Settings,
    id: &str,
    core_socks_proxy: Option<String>,
    active: &ActiveProcesses,
) -> Result<Value> {
    let manifest = load_manifest(root)?;
    let comp = find_component(&manifest, id)?;
    assert_module_enabled(settings, comp)?;
    if comp.mode == "guided_import_only" {
        let msg = if comp.license.contains("Proprietary") {
            "该组件为专有许可程序，仅支持从官方页面下载后通过离线导入安装。"
        } else {
            "该组件当前采用官方页引导下载后离线导入安装，请前往官方页面获取安装包并通过离线导入完成部署。"
        };
        return Err(ConfigError::new("BOOTSTRAP_IMPORT_ONLY", &comp.id, msg));
    }
    if active.is_component_in_use(&comp.id) {
        return Err(ConfigError::new(
            "COMPONENT_IN_USE",
            &comp.id,
            "目标组件正在运行，请先正常停止对应进程后再安装。",
        ));
    }
    let download_url = comp.download_url.as_deref().ok_or_else(|| {
        ConfigError::new(
            "BOOTSTRAP_IMPORT_ONLY",
            &comp.id,
            "该组件未配置自动下载地址，请使用离线导入。",
        )
    })?;
    validate_official_https_url(download_url)?;
    if let Some(ref csum_url) = comp.checksum_url {
        validate_official_https_url(csum_url)?;
    }

    let route = update::resolve_network_route(
        &settings.bootstrap.network_mode,
        &settings.bootstrap.proxy_url,
        core_socks_proxy,
        "BOOTSTRAP_PROXY_REQUIRED",
    )?;
    let state_dir = owned_path(root, &settings.paths.state)?;
    crate::profile::reject_reparse(root, &state_dir)?;

    let fetched_checksum = match comp.checksum_url.as_deref() {
        Some(url) if comp.archive_sha256.is_none() => {
            Some(fetch_checksum_text(root, &state_dir, url, &route)?)
        }
        _ => None,
    };
    let expected_archive_sha = resolve_expected_archive_sha256(comp, fetched_checksum.as_deref())?;

    let downloads_dir = state_dir.join("downloads");
    fs::create_dir_all(&downloads_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "downloads", "无法建立下载缓存目录。"))?;
    crate::profile::reject_reparse(root, &downloads_dir)?;
    let part_path = downloads_dir.join(format!("{}.part", comp.id));

    download_file_to_part(root, &state_dir, download_url, &part_path, &route)?;
    verify_part_sha256_or_delete(&part_path, &expected_archive_sha)?;

    let staging_dir = state_dir
        .join("staging")
        .join(format!("{}-{}", comp.id, temp_stamp()));
    fs::create_dir_all(&staging_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "staging", "无法建立暂存目录。"))?;
    let _guard = StagingGuard(staging_dir.clone());

    let slot_dir = owned_path(root, &comp.target_slot)?;
    crate::profile::reject_reparse(root, &slot_dir)?;

    let mut swap_guard = SlotSwapGuard::noop(&slot_dir);
    let installed_entry = if comp.archive_kind == "zip" {
        if let Err(err) = prevalidate_zip(&part_path) {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }
        if let Err(err) = extract_zip_to_staging(&part_path, &staging_dir) {
            let _ = fs::remove_file(&part_path);
            return Err(err);
        }
        verify_tree_safe(root, &staging_dir)?;
        let content_root = find_content_root(&staging_dir, comp).ok_or_else(|| {
            let _ = fs::remove_file(&part_path);
            ConfigError::new(
                "COMPONENT_ENTRY_MISSING",
                &comp.id,
                &format!("压缩包中未找到入口文件 {}。", comp.entry_rel),
            )
        })?;
        let staged_entry = content_root.join(&comp.entry_rel);
        if let Some(ref expected_bin) = comp.binary_sha256 {
            let actual_bin = hash_file(&staged_entry)?;
            if !actual_bin.eq_ignore_ascii_case(expected_bin) {
                let _ = fs::remove_file(&part_path);
                return Err(ConfigError::new(
                    "CHECKSUM_MISMATCH",
                    &comp.id,
                    "解压后的主程序 SHA-256 与清单固定值不一致，已中止安装。",
                ));
            }
        }
        let target_entry = slot_dir.join(&comp.entry_rel);
        if slot_uses_single_file_install(comp) {
            atomic_copy_file_streaming(root, &staged_entry, &target_entry)?;
        } else {
            let preserve: &[&str] = if comp.id == "app" {
                &["version.dll", "config.json"]
            } else {
                &[]
            };
            swap_guard = swap_directory_slot(root, &content_root, &slot_dir, preserve)?;
        }
        target_entry
    } else if comp.archive_kind == "file" {
        let target_entry = slot_dir.join(&comp.entry_rel);
        atomic_copy_file_streaming(root, &part_path, &target_entry)?;
        target_entry
    } else {
        let _ = fs::remove_file(&part_path);
        return Err(ConfigError::new(
            "MANIFEST_INVALID",
            &comp.id,
            "不支持的组件包类型。",
        ));
    };

    let _ = fs::remove_file(&part_path);
    let deployed_files = run_post_install_hook(root, settings, &manifest, comp, &slot_dir)?;
    let actual_sha256 = hash_file(&installed_entry)?;
    swap_guard.commit();
    let checksum_matched = comp
        .binary_sha256
        .as_deref()
        .map(|expected| actual_sha256.eq_ignore_ascii_case(expected));

    Ok(json!({
        "id": comp.id,
        "installed": true,
        "target_slot": comp.target_slot,
        "entry_path": installed_entry.to_string_lossy(),
        "actual_sha256": actual_sha256,
        "expected_sha256": comp.binary_sha256,
        "checksum_matched": checksum_matched,
        "deployed_files": deployed_files,
        "warnings": []
    }))
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn normalize_path_for_containment(path: &Path) -> PathBuf {
    let mut existing = path;
    let mut suffix = Vec::new();
    while fs::symlink_metadata(existing).is_err() {
        let Some(parent) = existing.parent() else {
            return strip_verbatim_prefix(path.to_path_buf());
        };
        if let Some(name) = existing.file_name() {
            suffix.push(name.to_os_string());
        }
        existing = parent;
    }
    let mut resolved = fs::canonicalize(existing).unwrap_or_else(|_| existing.to_path_buf());
    for part in suffix.iter().rev() {
        resolved.push(part);
    }
    strip_verbatim_prefix(resolved)
}

fn is_path_inside_dir(child: &Path, parent: &Path) -> bool {
    let c = normalize_path_for_containment(child)
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    let p = normalize_path_for_containment(parent)
        .to_string_lossy()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_ascii_lowercase();
    c == p || c.starts_with(&format!("{p}/"))
}

#[cfg(windows)]
pub fn import_runtime_component(
    root: &Path,
    settings: &Settings,
    id: &str,
    source_path: &str,
    active: &ActiveProcesses,
) -> Result<Value> {
    let manifest = load_manifest(root)?;
    let comp = find_component(&manifest, id)?;
    assert_module_enabled(settings, comp)?;
    if active.is_component_in_use(&comp.id) {
        return Err(ConfigError::new(
            "COMPONENT_IN_USE",
            &comp.id,
            "目标组件正在运行，请先正常停止对应进程后再导入。",
        ));
    }
    let trimmed_src = source_path.trim();
    if !crate::safe_string(trimmed_src) {
        return Err(ConfigError::new(
            "IMPORT_SOURCE_INVALID",
            "source_path",
            "导入路径包含不允许的字符。",
        ));
    }
    let src_input = PathBuf::from(trimmed_src);
    let src_meta = fs::symlink_metadata(&src_input).map_err(|_| {
        ConfigError::new(
            "IMPORT_SOURCE_INVALID",
            "source_path",
            "指定的导入源路径不存在或不可读。",
        )
    })?;
    if src_meta.file_type().is_symlink() {
        return Err(archive_unsafe("导入源不能是符号链接。"));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if (src_meta.file_attributes() & 0x0400) != 0 {
            return Err(archive_unsafe("导入源不能是重解析点或目录联接。"));
        }
    }
    let src_canon = fs::canonicalize(&src_input).map_err(|_| {
        ConfigError::new(
            "IMPORT_SOURCE_INVALID",
            "source_path",
            "无法解析导入源真实路径。",
        )
    })?;

    // Check target fence before touching target slot.
    let slot_lexical = lexical_owned_path(root, &comp.target_slot)?;
    crate::profile::reject_reparse(root, &slot_lexical)?;
    let slot_dir = owned_path(root, &comp.target_slot)?;
    crate::profile::reject_reparse(root, &slot_dir)?;
    if comp.id == "firefox" {
        check_firefox_binary_fence(root, &slot_dir.join(&comp.entry_rel).to_string_lossy())?;
    }
    if is_path_inside_dir(&src_canon, &slot_dir) || is_path_inside_dir(&slot_dir, &src_canon) {
        return Err(ConfigError::new(
            "IMPORT_SOURCE_INVALID",
            "source_path",
            "导入源不能位于目标组件槽位内部或包含目标槽位。",
        ));
    }

    let state_dir = owned_path(root, &settings.paths.state)?;
    crate::profile::reject_reparse(root, &state_dir)?;
    let staging_dir =
        state_dir
            .join("staging")
            .join(format!("{}-import-{}", comp.id, temp_stamp()));
    fs::create_dir_all(&staging_dir)
        .map_err(|_| ConfigError::new("FILE_WRITE", "staging", "无法建立导入暂存目录。"))?;
    let _guard = StagingGuard(staging_dir.clone());

    let content_root = if src_meta.is_dir() {
        let mut files = 0_usize;
        let mut bytes = 0_u64;
        copy_tree_readonly_source(root, &src_canon, &staging_dir, &mut files, &mut bytes)?;
        verify_tree_safe(root, &staging_dir)?;
        find_content_root(&staging_dir, comp).ok_or_else(|| {
            ConfigError::new(
                "COMPONENT_ENTRY_MISSING",
                &comp.id,
                &format!("源目录中未找到入口文件 {}。", comp.entry_rel),
            )
        })?
    } else if src_meta.is_file() {
        let is_zip = src_canon
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
        if is_zip {
            prevalidate_zip(&src_canon)?;
            extract_zip_to_staging(&src_canon, &staging_dir)?;
            verify_tree_safe(root, &staging_dir)?;
            find_content_root(&staging_dir, comp).ok_or_else(|| {
                ConfigError::new(
                    "COMPONENT_ENTRY_MISSING",
                    &comp.id,
                    &format!("ZIP 压缩包中未找到入口文件 {}。", comp.entry_rel),
                )
            })?
        } else {
            // Single-file binary import (e.g., node.exe, agy.exe, mihomo.exe, version.dll).
            if comp.entry_rel.contains('/') {
                return Err(ConfigError::new(
                    "IMPORT_SOURCE_INVALID",
                    "source_path",
                    "该组件需导入 ZIP 压缩包或完整目录。",
                ));
            }
            let expected_ext = Path::new(&comp.entry_rel)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            let actual_ext = src_canon.extension().and_then(|e| e.to_str()).unwrap_or("");
            if !expected_ext.is_empty() && !actual_ext.eq_ignore_ascii_case(expected_ext) {
                return Err(ConfigError::new(
                    "IMPORT_SOURCE_INVALID",
                    "source_path",
                    &format!("导入文件扩展名须为 .{expected_ext}。"),
                ));
            }
            if src_meta.len() > MAX_STAGING_BYTES {
                return Err(archive_unsafe("导入文件大小超出 1 GiB 上限。"));
            }
            let staged_target = staging_dir.join(&comp.entry_rel);
            fs::copy(&src_canon, &staged_target)
                .map_err(|_| ConfigError::new("FILE_WRITE", "staging", "复制导入文件失败。"))?;
            staging_dir.clone()
        }
    } else {
        return Err(ConfigError::new(
            "IMPORT_SOURCE_INVALID",
            "source_path",
            "导入源必须是文件或目录。",
        ));
    };

    let staged_entry = content_root.join(&comp.entry_rel);
    if !staged_entry.is_file() {
        return Err(ConfigError::new(
            "COMPONENT_ENTRY_MISSING",
            &comp.id,
            &format!("未找到入口文件 {}。", comp.entry_rel),
        ));
    }

    let installed_entry = slot_dir.join(&comp.entry_rel);
    let swap_guard = if slot_uses_single_file_install(comp) {
        atomic_copy_file_streaming(root, &staged_entry, &installed_entry)?;
        SlotSwapGuard::noop(&slot_dir)
    } else {
        let preserve: &[&str] = if comp.id == "app" {
            &["version.dll", "config.json"]
        } else {
            &[]
        };
        swap_directory_slot(root, &content_root, &slot_dir, preserve)?
    };

    let deployed_files = run_post_install_hook(root, settings, &manifest, comp, &slot_dir)?;
    let actual_sha256 = hash_file(&installed_entry)?;
    swap_guard.commit();
    let checksum_matched = comp
        .binary_sha256
        .as_deref()
        .map(|expected| actual_sha256.eq_ignore_ascii_case(expected));
    let mut warnings = Vec::new();
    if checksum_matched == Some(false) {
        warnings.push(json!({
            "code": "CHECKSUM_DIFFERS_FROM_PINNED",
            "message": format!(
                "已导入 {}，但文件 SHA-256 与清单固定版本 {} 不同（若为官方新版可继续核验使用）。",
                comp.id, comp.pinned_version
            )
        }));
    }

    Ok(json!({
        "id": comp.id,
        "installed": true,
        "target_slot": comp.target_slot,
        "entry_path": installed_entry.to_string_lossy(),
        "actual_sha256": actual_sha256,
        "expected_sha256": comp.binary_sha256,
        "checksum_matched": checksum_matched,
        "deployed_files": deployed_files,
        "warnings": warnings
    }))
}

#[cfg(test)]
mod r03_slot_swap_tests {
    use super::*;

    #[test]
    fn slot_swap_guard_removes_newly_created_slot_on_uncommitted_drop() {
        let dir = tempfile::tempdir().unwrap();
        let slot_dir = dir.path().join("new-slot");
        fs::create_dir_all(&slot_dir).unwrap();
        fs::write(slot_dir.join("marker.txt"), b"partial").unwrap();

        {
            let _guard = SlotSwapGuard {
                slot_dir: slot_dir.clone(),
                backup_dir: None,
                committed: false,
            };
        }
        assert!(
            !slot_dir.exists(),
            "uncommitted SlotSwapGuard without backup must remove newly created slot_dir"
        );
    }

    #[test]
    fn slot_swap_guard_noop_preserves_slot_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let slot_dir = dir.path().join("existing-slot");
        fs::create_dir_all(&slot_dir).unwrap();
        fs::write(slot_dir.join("marker.txt"), b"keep").unwrap();

        {
            let _guard = SlotSwapGuard::noop(&slot_dir);
        }
        assert!(slot_dir.join("marker.txt").is_file());
    }
}
