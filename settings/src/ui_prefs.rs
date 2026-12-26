//! Unified `[ui]` user preferences persisted in `config.toml` without triggering `pending_restart`.
//! Includes one-time read fallback from legacy `panel-theme.json` when `[ui].theme` is absent.

use crate::{ConfigError, Result, Settings, atomic_write, hash_bytes, owned_path};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashSet},
    fs,
    path::Path,
};
use toml_edit::{DocumentMut, Item, Table, TableLike};

pub const DEFAULT_CONTEXT_CHART_CAP_TOKENS: u64 = 550_000;

fn default_theme() -> String {
    "dark".into()
}
fn default_protocol_filter() -> String {
    "all".into()
}
fn default_usage_range() -> String {
    "7d".into()
}
fn default_sessions_range() -> String {
    "all".into()
}
fn default_lifecycle_state() -> String {
    "all".into()
}
fn default_speed_mode() -> String {
    "e2e".into()
}
fn default_detail_tab() -> String {
    "turns".into()
}
fn default_timeline_filter() -> String {
    "all".into()
}
fn default_true() -> bool {
    true
}
fn default_chart_cap() -> u64 {
    DEFAULT_CONTEXT_CHART_CAP_TOKENS
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct UiPreferences {
    // Global Panel & Connections
    #[serde(default = "default_theme")]
    pub theme: String,
    #[serde(default = "default_protocol_filter")]
    pub protocol_filter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_height: Option<u32>,
    #[serde(default)]
    pub remember_last_page: bool,
    #[serde(default)]
    pub last_page: String,
    #[serde(default)]
    pub lifecycle_expanded: bool,
    #[serde(default)]
    pub langpack_expanded: bool,

    // Usage Overview
    #[serde(default = "default_usage_range")]
    pub usage_range: String,
    #[serde(default)]
    pub usage_account_id: String,
    #[serde(default)]
    pub usage_model: String,
    #[serde(default)]
    pub usage_workspace: String,
    #[serde(default = "default_lifecycle_state")]
    pub usage_lifecycle_state: String,
    #[serde(default)]
    pub usage_tag: String,
    #[serde(default)]
    pub usage_include_excluded: bool,
    #[serde(default = "default_speed_mode")]
    pub usage_speed_mode: String,
    #[serde(default)]
    pub overview_filters_open: bool,
    #[serde(default)]
    pub overview_expand_context: bool,
    #[serde(default)]
    pub overview_expand_cache: bool,
    #[serde(default)]
    pub overview_expand_models: bool,

    // Usage Sessions
    #[serde(default)]
    pub sessions_filters_open: bool,
    #[serde(default = "default_sessions_range")]
    pub sessions_range: String,
    #[serde(default = "default_detail_tab")]
    pub sessions_detail_tab: String,
    #[serde(default = "default_timeline_filter")]
    pub timeline_event_filter: String,
    #[serde(default)]
    pub collapsed_projects: Vec<String>,
    #[serde(default = "default_true")]
    pub assign_cascade_subagents: bool,
    #[serde(default)]
    pub annotation_cascade_subagents: bool,
    #[serde(default = "default_chart_cap")]
    pub context_chart_cap_tokens: u64,

    // Accounts & Quota
    #[serde(default)]
    pub selected_calibration_formula: BTreeMap<String, String>,
    #[serde(default)]
    pub accounts_expand_snapshots: bool,
    #[serde(default)]
    pub accounts_expand_capsule: bool,
    #[serde(default)]
    pub accounts_expand_maintenance: bool,
}

impl Default for UiPreferences {
    fn default() -> Self {
        Self {
            theme: default_theme(),
            protocol_filter: default_protocol_filter(),
            window_width: None,
            window_height: None,
            remember_last_page: false,
            last_page: String::new(),
            lifecycle_expanded: false,
            langpack_expanded: false,
            usage_range: default_usage_range(),
            usage_account_id: String::new(),
            usage_model: String::new(),
            usage_workspace: String::new(),
            usage_lifecycle_state: default_lifecycle_state(),
            usage_tag: String::new(),
            usage_include_excluded: false,
            usage_speed_mode: default_speed_mode(),
            overview_filters_open: false,
            overview_expand_context: false,
            overview_expand_cache: false,
            overview_expand_models: false,
            sessions_filters_open: false,
            sessions_range: default_sessions_range(),
            sessions_detail_tab: default_detail_tab(),
            timeline_event_filter: default_timeline_filter(),
            collapsed_projects: Vec::new(),
            assign_cascade_subagents: true,
            annotation_cascade_subagents: false,
            context_chart_cap_tokens: DEFAULT_CONTEXT_CHART_CAP_TOKENS,
            selected_calibration_formula: BTreeMap::new(),
            accounts_expand_snapshots: false,
            accounts_expand_capsule: false,
            accounts_expand_maintenance: false,
        }
    }
}

fn check_len_no_ctrl(field: &str, value: &str, max_chars: usize, allow_empty: bool) -> Result<()> {
    if !allow_empty && value.is_empty() {
        return Err(ConfigError::new("CONFIG_INVALID", field, "字段不能为空。"));
    }
    if value.chars().count() > max_chars || value.chars().any(char::is_control) {
        return Err(ConfigError::new(
            "CONFIG_INVALID",
            field,
            &format!("字段长度须不超过 {max_chars} 字符且不能包含控制字符。"),
        ));
    }
    Ok(())
}

impl UiPreferences {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.theme.as_str(), "light" | "dark") {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.theme",
                "界面主题仅支持 light 或 dark。",
            ));
        }
        if !matches!(self.protocol_filter.as_str(), "all" | "tcp" | "udp") {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.protocol_filter",
                "协议筛选仅支持 all、tcp 或 udp。",
            ));
        }
        if let Some(w) = self.window_width
            && !(640..=7680).contains(&w)
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.window_width",
                "窗口宽度须在 640–7680 之间。",
            ));
        }
        if let Some(h) = self.window_height
            && !(480..=4320).contains(&h)
        {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.window_height",
                "窗口高度须在 480–4320 之间。",
            ));
        }
        check_len_no_ctrl("ui.last_page", &self.last_page, 64, true)?;
        if !matches!(
            self.usage_range.as_str(),
            "today" | "24h" | "7d" | "30d" | "all"
        ) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.usage_range",
                "用量总览时间范围仅支持 today、24h、7d、30d 或 all。",
            ));
        }
        check_len_no_ctrl("ui.usage_account_id", &self.usage_account_id, 64, true)?;
        check_len_no_ctrl("ui.usage_model", &self.usage_model, 128, true)?;
        check_len_no_ctrl("ui.usage_workspace", &self.usage_workspace, 128, true)?;
        if !matches!(
            self.usage_lifecycle_state.as_str(),
            "all" | "active" | "idle" | "killed" | "archived_by_host" | "deleted_by_host"
        ) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.usage_lifecycle_state",
                "生命周期筛选值无效。",
            ));
        }
        check_len_no_ctrl("ui.usage_tag", &self.usage_tag, 64, true)?;
        if !matches!(self.usage_speed_mode.as_str(), "e2e" | "decode") {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.usage_speed_mode",
                "速度口径仅支持 e2e 或 decode。",
            ));
        }
        if !matches!(
            self.sessions_range.as_str(),
            "today" | "24h" | "7d" | "30d" | "all"
        ) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.sessions_range",
                "对话记录时间范围仅支持 today、24h、7d、30d 或 all。",
            ));
        }
        if !matches!(
            self.sessions_detail_tab.as_str(),
            "turns" | "lifecycle" | "subagents" | "hogs"
        ) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.sessions_detail_tab",
                "会话明细标签仅支持 turns、lifecycle、subagents 或 hogs。",
            ));
        }
        check_len_no_ctrl(
            "ui.timeline_event_filter",
            &self.timeline_event_filter,
            32,
            false,
        )?;
        if self.collapsed_projects.len() > 256 {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.collapsed_projects",
                "折叠项目数量不能超过 256。",
            ));
        }
        for project in &self.collapsed_projects {
            check_len_no_ctrl("ui.collapsed_projects", project, 128, false)?;
        }
        if !(10_000..=10_000_000).contains(&self.context_chart_cap_tokens) {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.context_chart_cap_tokens",
                "上下文图表上限须在 10,000–10,000,000 之间。",
            ));
        }
        if self.selected_calibration_formula.len() > 128 {
            return Err(ConfigError::new(
                "CONFIG_INVALID",
                "ui.selected_calibration_formula",
                "标定公式偏好数量不能超过 128。",
            ));
        }
        for (acc_id, formula) in &self.selected_calibration_formula {
            check_len_no_ctrl("ui.selected_calibration_formula", acc_id, 64, false)?;
            if !matches!(
                formula.as_str(),
                "manual_reference" | "solo_window_calibrated"
            ) {
                return Err(ConfigError::new(
                    "CONFIG_INVALID",
                    "ui.selected_calibration_formula",
                    "标定公式仅支持 manual_reference 或 solo_window_calibrated。",
                ));
            }
        }
        Ok(())
    }

    /// Gracefully clears stale account references so deleted accounts never break UI state.
    pub fn sanitize_stale_refs(&mut self, valid_account_ids: &HashSet<String>) {
        if !self.usage_account_id.is_empty()
            && self.usage_account_id != "unattributed"
            && !valid_account_ids.contains(&self.usage_account_id)
        {
            self.usage_account_id.clear();
        }
        self.selected_calibration_formula
            .retain(|k, _| valid_account_ids.contains(k));
    }
}

fn deserialize_double_option_u32<'de, D>(
    deserializer: D,
) -> std::result::Result<Option<Option<u32>>, D::Error>
where
    D: Deserializer<'de>,
{
    Option::<u32>::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct UiPreferencesPatch {
    pub theme: Option<String>,
    pub protocol_filter: Option<String>,
    #[serde(default, deserialize_with = "deserialize_double_option_u32")]
    pub window_width: Option<Option<u32>>,
    #[serde(default, deserialize_with = "deserialize_double_option_u32")]
    pub window_height: Option<Option<u32>>,
    pub remember_last_page: Option<bool>,
    pub last_page: Option<String>,
    pub lifecycle_expanded: Option<bool>,
    pub langpack_expanded: Option<bool>,
    pub usage_range: Option<String>,
    pub usage_account_id: Option<String>,
    pub usage_model: Option<String>,
    pub usage_workspace: Option<String>,
    pub usage_lifecycle_state: Option<String>,
    pub usage_tag: Option<String>,
    pub usage_include_excluded: Option<bool>,
    pub usage_speed_mode: Option<String>,
    pub overview_filters_open: Option<bool>,
    pub overview_expand_context: Option<bool>,
    pub overview_expand_cache: Option<bool>,
    pub overview_expand_models: Option<bool>,
    pub sessions_filters_open: Option<bool>,
    pub sessions_range: Option<String>,
    pub sessions_detail_tab: Option<String>,
    pub timeline_event_filter: Option<String>,
    pub collapsed_projects: Option<Vec<String>>,
    pub assign_cascade_subagents: Option<bool>,
    pub annotation_cascade_subagents: Option<bool>,
    pub context_chart_cap_tokens: Option<u64>,
    pub selected_calibration_formula: Option<BTreeMap<String, String>>,
    pub accounts_expand_snapshots: Option<bool>,
    pub accounts_expand_capsule: Option<bool>,
    pub accounts_expand_maintenance: Option<bool>,
}

fn dedupe_vec(items: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

#[derive(Deserialize)]
struct LegacyPanelTheme {
    mode: String,
}

/// One-time read fallback from legacy `panel-theme.json` when `[ui].theme` is absent in `config.toml`.
pub fn apply_legacy_panel_theme(root: &Path, raw_toml: &str, settings: &mut Settings) {
    let _ = apply_legacy_panel_theme_inner(root, raw_toml, settings);
}

fn apply_legacy_panel_theme_inner(root: &Path, raw_toml: &str, settings: &mut Settings) -> bool {
    let Ok(doc) = raw_toml
        .trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
    else {
        return false;
    };
    if doc.get("ui").and_then(|u| u.get("theme")).is_some() {
        return false;
    }
    let primary = owned_path(root, &settings.paths.state)
        .ok()
        .map(|p| p.join("panel-theme.json"));
    let legacy = owned_path(root, "proxy/runtime/state/panel-theme.json").ok();
    for candidate in [primary, legacy].into_iter().flatten() {
        if crate::profile::reject_reparse(root, &candidate).is_err() || !candidate.is_file() {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&candidate) else {
            continue;
        };
        let Ok(pref) = serde_json::from_str::<LegacyPanelTheme>(raw.trim_start_matches('\u{feff}'))
        else {
            continue;
        };
        if pref.mode.eq_ignore_ascii_case("light") {
            settings.ui.theme = "light".into();
            return true;
        }
        if pref.mode.eq_ignore_ascii_case("dark") {
            settings.ui.theme = "dark".into();
            return true;
        }
    }
    false
}

fn set_item_preserving_decor(table: &mut dyn TableLike, key: &str, item: Item) {
    let decor = table
        .get(key)
        .and_then(Item::as_value)
        .map(|v| v.decor().clone());
    table.insert(key, item);
    if let (Some(decor), Some(val)) = (decor, table.get_mut(key).and_then(Item::as_value_mut)) {
        *val.decor_mut() = decor;
    }
}

fn set_str(table: &mut dyn TableLike, key: &str, value: &str) {
    set_item_preserving_decor(table, key, toml_edit::value(value));
}

fn set_bool(table: &mut dyn TableLike, key: &str, value: bool) {
    set_item_preserving_decor(table, key, toml_edit::value(value));
}

fn set_int(table: &mut dyn TableLike, key: &str, value: i64) {
    set_item_preserving_decor(table, key, toml_edit::value(value));
}

fn set_str_array(table: &mut dyn TableLike, key: &str, items: &[String]) {
    let mut arr = toml_edit::Array::new();
    for item in items {
        arr.push(item.as_str());
    }
    set_item_preserving_decor(table, key, Item::Value(toml_edit::Value::Array(arr)));
}

/// Applies `patch` onto `[ui]` inside `config.toml` while preserving comments, formatting,
/// and every other section (including `[gui]`). Performs atomic write after full validation.
pub fn save_ui_preferences(
    root: &Path,
    patch: UiPreferencesPatch,
) -> Result<(UiPreferences, String)> {
    let path = root.join("config.toml");
    crate::profile::reject_reparse(root, &path)?;
    let text = fs::read_to_string(&path)
        .map_err(|_| ConfigError::new("CONFIG_MISSING", "config.toml", "找不到配置文件。"))?;
    let mut settings = crate::parse(&text)?;
    let migrated_legacy_theme = apply_legacy_panel_theme_inner(root, &text, &mut settings);
    let mut ui = settings.ui;

    if let Some(v) = &patch.theme {
        ui.theme = v.clone();
    }
    if let Some(v) = &patch.protocol_filter {
        ui.protocol_filter = v.clone();
    }
    if let Some(v) = patch.window_width {
        ui.window_width = v;
    }
    if let Some(v) = patch.window_height {
        ui.window_height = v;
    }
    if let Some(v) = patch.remember_last_page {
        ui.remember_last_page = v;
    }
    if let Some(v) = &patch.last_page {
        ui.last_page = v.clone();
    }
    if let Some(v) = patch.lifecycle_expanded {
        ui.lifecycle_expanded = v;
    }
    if let Some(v) = patch.langpack_expanded {
        ui.langpack_expanded = v;
    }
    if let Some(v) = &patch.usage_range {
        ui.usage_range = v.clone();
    }
    if let Some(v) = &patch.usage_account_id {
        ui.usage_account_id = v.clone();
    }
    if let Some(v) = &patch.usage_model {
        ui.usage_model = v.clone();
    }
    if let Some(v) = &patch.usage_workspace {
        ui.usage_workspace = v.clone();
    }
    if let Some(v) = &patch.usage_lifecycle_state {
        ui.usage_lifecycle_state = v.clone();
    }
    if let Some(v) = &patch.usage_tag {
        ui.usage_tag = v.clone();
    }
    if let Some(v) = patch.usage_include_excluded {
        ui.usage_include_excluded = v;
    }
    if let Some(v) = &patch.usage_speed_mode {
        ui.usage_speed_mode = v.clone();
    }
    if let Some(v) = patch.overview_filters_open {
        ui.overview_filters_open = v;
    }
    if let Some(v) = patch.overview_expand_context {
        ui.overview_expand_context = v;
    }
    if let Some(v) = patch.overview_expand_cache {
        ui.overview_expand_cache = v;
    }
    if let Some(v) = patch.overview_expand_models {
        ui.overview_expand_models = v;
    }
    if let Some(v) = patch.sessions_filters_open {
        ui.sessions_filters_open = v;
    }
    if let Some(v) = &patch.sessions_range {
        ui.sessions_range = v.clone();
    }
    if let Some(v) = &patch.sessions_detail_tab {
        ui.sessions_detail_tab = v.clone();
    }
    if let Some(v) = &patch.timeline_event_filter {
        ui.timeline_event_filter = v.clone();
    }
    if let Some(v) = &patch.collapsed_projects {
        ui.collapsed_projects = dedupe_vec(v.clone());
    }
    if let Some(v) = patch.assign_cascade_subagents {
        ui.assign_cascade_subagents = v;
    }
    if let Some(v) = patch.annotation_cascade_subagents {
        ui.annotation_cascade_subagents = v;
    }
    if let Some(v) = patch.context_chart_cap_tokens {
        ui.context_chart_cap_tokens = v;
    }
    if let Some(v) = &patch.selected_calibration_formula {
        ui.selected_calibration_formula = v.clone();
    }
    if let Some(v) = patch.accounts_expand_snapshots {
        ui.accounts_expand_snapshots = v;
    }
    if let Some(v) = patch.accounts_expand_capsule {
        ui.accounts_expand_capsule = v;
    }
    if let Some(v) = patch.accounts_expand_maintenance {
        ui.accounts_expand_maintenance = v;
    }

    ui.validate()?;

    let mut doc = text
        .trim_start_matches('\u{feff}')
        .parse::<DocumentMut>()
        .map_err(|_| ConfigError::new("CONFIG_PARSE", "config.toml", "请先修复 TOML 语法。"))?;
    if doc.get("ui").is_none() {
        let mut table = Table::new();
        table.set_implicit(false);
        doc["ui"] = Item::Table(table);
    }
    if !doc["ui"].is_table_like() {
        return Err(ConfigError::new("CONFIG_PARSE", "ui", "ui 必须是表。"));
    }
    let table = doc["ui"].as_table_like_mut().expect("checked ui table");

    if patch.theme.is_some() || (migrated_legacy_theme && table.get("theme").is_none()) {
        set_str(table, "theme", &ui.theme);
    }
    if patch.protocol_filter.is_some() {
        set_str(table, "protocol_filter", &ui.protocol_filter);
    }
    if patch.window_width.is_some() {
        match ui.window_width {
            Some(w) => set_int(table, "window_width", i64::from(w)),
            None => {
                table.remove("window_width");
            }
        }
    }
    if patch.window_height.is_some() {
        match ui.window_height {
            Some(h) => set_int(table, "window_height", i64::from(h)),
            None => {
                table.remove("window_height");
            }
        }
    }
    if patch.remember_last_page.is_some() {
        set_bool(table, "remember_last_page", ui.remember_last_page);
    }
    if patch.last_page.is_some() {
        set_str(table, "last_page", &ui.last_page);
    }
    if patch.lifecycle_expanded.is_some() {
        set_bool(table, "lifecycle_expanded", ui.lifecycle_expanded);
    }
    if patch.langpack_expanded.is_some() {
        set_bool(table, "langpack_expanded", ui.langpack_expanded);
    }
    if patch.usage_range.is_some() {
        set_str(table, "usage_range", &ui.usage_range);
    }
    if patch.usage_account_id.is_some() {
        set_str(table, "usage_account_id", &ui.usage_account_id);
    }
    if patch.usage_model.is_some() {
        set_str(table, "usage_model", &ui.usage_model);
    }
    if patch.usage_workspace.is_some() {
        set_str(table, "usage_workspace", &ui.usage_workspace);
    }
    if patch.usage_lifecycle_state.is_some() {
        set_str(table, "usage_lifecycle_state", &ui.usage_lifecycle_state);
    }
    if patch.usage_tag.is_some() {
        set_str(table, "usage_tag", &ui.usage_tag);
    }
    if patch.usage_include_excluded.is_some() {
        set_bool(table, "usage_include_excluded", ui.usage_include_excluded);
    }
    if patch.usage_speed_mode.is_some() {
        set_str(table, "usage_speed_mode", &ui.usage_speed_mode);
    }
    if patch.overview_filters_open.is_some() {
        set_bool(table, "overview_filters_open", ui.overview_filters_open);
    }
    if patch.overview_expand_context.is_some() {
        set_bool(table, "overview_expand_context", ui.overview_expand_context);
    }
    if patch.overview_expand_cache.is_some() {
        set_bool(table, "overview_expand_cache", ui.overview_expand_cache);
    }
    if patch.overview_expand_models.is_some() {
        set_bool(table, "overview_expand_models", ui.overview_expand_models);
    }
    if patch.sessions_filters_open.is_some() {
        set_bool(table, "sessions_filters_open", ui.sessions_filters_open);
    }
    if patch.sessions_range.is_some() {
        set_str(table, "sessions_range", &ui.sessions_range);
    }
    if patch.sessions_detail_tab.is_some() {
        set_str(table, "sessions_detail_tab", &ui.sessions_detail_tab);
    }
    if patch.timeline_event_filter.is_some() {
        set_str(table, "timeline_event_filter", &ui.timeline_event_filter);
    }
    if patch.collapsed_projects.is_some() {
        set_str_array(table, "collapsed_projects", &ui.collapsed_projects);
    }
    if patch.assign_cascade_subagents.is_some() {
        set_bool(
            table,
            "assign_cascade_subagents",
            ui.assign_cascade_subagents,
        );
    }
    if patch.annotation_cascade_subagents.is_some() {
        set_bool(
            table,
            "annotation_cascade_subagents",
            ui.annotation_cascade_subagents,
        );
    }
    if patch.context_chart_cap_tokens.is_some() {
        set_int(
            table,
            "context_chart_cap_tokens",
            ui.context_chart_cap_tokens as i64,
        );
    }
    if patch.selected_calibration_formula.is_some() {
        let mut sub = Table::new();
        for (k, v) in &ui.selected_calibration_formula {
            sub.insert(k, toml_edit::value(v.as_str()));
        }
        table.insert("selected_calibration_formula", Item::Table(sub));
    }
    if patch.accounts_expand_snapshots.is_some() {
        set_bool(
            table,
            "accounts_expand_snapshots",
            ui.accounts_expand_snapshots,
        );
    }
    if patch.accounts_expand_capsule.is_some() {
        set_bool(table, "accounts_expand_capsule", ui.accounts_expand_capsule);
    }
    if patch.accounts_expand_maintenance.is_some() {
        set_bool(
            table,
            "accounts_expand_maintenance",
            ui.accounts_expand_maintenance,
        );
    }

    let output = doc.to_string();
    crate::parse(&output)?.validate(root)?;
    atomic_write(&path, output.as_bytes())?;
    Ok((ui, hash_bytes(output.as_bytes())))
}

/// Parses raw JSON request value into `UiPreferencesPatch` (also useful for CLI/GUI callers).
pub fn parse_ui_preferences_patch(value: Value) -> Result<UiPreferencesPatch> {
    serde_json::from_value(value).map_err(|_| {
        ConfigError::new(
            "CONFIG_INVALID",
            "ui",
            "UI 偏好参数包含未知字段或无效类型。",
        )
    })
}
