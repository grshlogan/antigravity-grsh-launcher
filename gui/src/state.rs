use crate::{
    backend::{Action, Event},
    model::{ConnectionSnapshot, CoreStatus, ProfileIssue, RateTracker, format_bytes},
};
use std::{
    collections::VecDeque,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

pub const MAX_TRAFFIC_SAMPLES: usize = 60;
pub const MAX_CONNECTIONS: usize = 100;
pub const MAX_ACTIVITY_ENTRIES: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Overview,
    Connections,
    Activity,
    Usage,
    Settings,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProtocolFilter {
    All,
    Tcp,
    Udp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SemanticTone {
    Success,
    Warning,
    Danger,
    Info,
    Neutral,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ElevationDialog {
    Confirm {
        action_label: String,
    },
    Failed {
        reason: String,
        lock_reacquired: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionEntry {
    pub destination: String,
    pub network: String,
    pub chain: String,
    pub rule: String,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload: String,
    pub download: String,
}

#[derive(Clone, Debug)]
pub struct TrafficSample {
    pub index: usize,
    pub download: f64,
    pub upload: f64,
}

#[derive(Clone, Debug)]
pub struct ActivityEntry {
    pub time_utc: String,
    pub tag: String,
    pub tone: SemanticTone,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct InlineBanner {
    pub tone: SemanticTone,
    pub message: String,
}

pub fn utc_clock() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

pub fn action_short_tag(action: &Action) -> &'static str {
    match action {
        Action::StartApp => "启动 App",
        Action::StopApp => "关闭 App",
        Action::RestartLangpack => "重连汉化",
        Action::StartFirefox => "启动 Firefox",
        Action::StopFirefox => "关闭 Firefox",
        Action::StartProxy => "启动核心",
        Action::StopProxy => "停止核心",
        Action::StopAll => "全部停止",
        Action::Verify => "检查连接",
        Action::SelectProxyProfile(_) => "切换配置",
        Action::StartHotspot(_) => "开启热点",
        Action::StopHotspot => "关闭热点",
        Action::ResetHotspot(_) => "重置热点",
        Action::SetHotspotMode(_) => "热点模式",
        Action::Refresh => "刷新状态",
        Action::Shutdown => "关闭面板",
    }
}

pub struct PanelState {
    pub page: Page,
    pub busy: bool,
    pub startup_error: bool,
    pub pending_action: Option<Action>,
    pub status_known: bool,
    pub status: CoreStatus,
    pub monitor_online: bool,
    pub status_badge_text: String,
    pub notice_error: bool,
    pub notice_text: String,
    pub state_failed: bool,
    pub monitor_failed: bool,
    pub first_status_received: bool,

    // Metrics & traffic
    pub down_speed: String,
    pub up_speed: String,
    pub total_download: String,
    pub total_upload: String,
    pub connection_count: String,
    pub memory: String,
    pub version_label: String,
    pub last_update: String,
    pub chart_scale: String,
    pub chart_max_bytes: f64,
    pub tracker: RateTracker,
    pub history: VecDeque<(f64, f64)>,
    pub(crate) traffic_series_cache: Vec<TrafficSample>,

    // Connections & filters
    pub connections: Vec<ConnectionEntry>,
    pub search_query: String,
    pub protocol_filter: ProtocolFilter,

    // Activity timeline
    pub activity: VecDeque<ActivityEntry>,

    // Single-selector proxy profile draft state (v0.6.0)
    pub saved_proxy_profile_id: Option<String>,
    pub draft_proxy_profile_id: Option<String>,
    pub proxy_profile_initialized: bool,
    pub proxy_profile_ids: Vec<String>,
    pub proxy_profile_labels: Vec<String>,

    // Non-blocking startup/status Firefox profile issue dialog state
    pub profile_issue_dialog_open: bool,
    pub dismissed_profile_issue_signature: Option<String>,

    // On-demand UAC elevation confirmation / fallback guidance dialog
    pub elevation_dialog: Option<ElevationDialog>,
}

impl Default for PanelState {
    fn default() -> Self {
        let mut activity = VecDeque::new();
        activity.push_front(ActivityEntry {
            time_utc: utc_clock(),
            tag: "会话启动".to_string(),
            tone: SemanticTone::Neutral,
            message: "面板已打开。关闭控制台窗口会保留 App、汉化、Firefox 与专属核心继续运行。"
                .to_string(),
        });
        Self {
            page: Page::Overview,
            busy: false,
            startup_error: false,
            pending_action: None,
            status_known: false,
            status: CoreStatus::default(),
            monitor_online: false,
            status_badge_text: "正在检查".to_string(),
            notice_error: false,
            notice_text: "正在读取专属核心状态…".to_string(),
            state_failed: false,
            monitor_failed: false,
            first_status_received: false,

            down_speed: "—".to_string(),
            up_speed: "—".to_string(),
            total_download: "—".to_string(),
            total_upload: "—".to_string(),
            connection_count: "—".to_string(),
            memory: "—".to_string(),
            version_label: "Mihomo".to_string(),
            last_update: "等待核心连接".to_string(),
            chart_scale: "—".to_string(),
            chart_max_bytes: 1024.0,
            tracker: RateTracker::default(),
            history: VecDeque::new(),
            traffic_series_cache: Self::build_traffic_series(&VecDeque::new()),

            connections: Vec::new(),
            search_query: String::new(),
            protocol_filter: ProtocolFilter::All,

            activity,

            saved_proxy_profile_id: None,
            draft_proxy_profile_id: None,
            proxy_profile_initialized: false,
            proxy_profile_ids: Vec::new(),
            proxy_profile_labels: Vec::new(),

            profile_issue_dialog_open: false,
            dismissed_profile_issue_signature: None,

            elevation_dialog: None,
        }
    }
}

impl PanelState {
    pub fn ports_blocked(&self) -> bool {
        self.status.ports_occupied || self.status.unrecorded_proxy
    }

    pub fn hotspot_is_proxy_mode(&self) -> bool {
        self.status.hotspot_mode != "normal"
    }

    pub fn hotspot_in_transition(&self) -> bool {
        self.status.hotspot_state == "in_transition"
    }

    pub fn hotspot_unavailable(&self) -> bool {
        self.status.hotspot_state == "unavailable"
    }

    pub fn hotspot_gateway_unready(&self) -> bool {
        self.status.hotspot_state == "on" && !self.status.hotspot_gateway_ready
    }

    pub fn can_reset_hotspot(&self) -> bool {
        !self.busy
            && self.hotspot_gateway_unready()
            && (self.status.hotspot_mode != "proxy"
                || (self.status.proxy_running && self.status.listeners_ready))
    }

    /// True whenever a controlled hotspot session is running, transitioning, has a live sidecar,
    /// or has persisted residual session state pending cleanup (`hotspot_session_active`).
    pub fn hotspot_session_present(&self) -> bool {
        self.status.hotspot_session_active
            || self.status.hotspot_running
            || self.hotspot_in_transition()
            || self.status.hotspot_core_pid > 0
    }

    /// Proxy-mode hotspot depends on the main core and blocks proxy switching / stopping.
    pub fn proxy_hotspot_blocking(&self) -> bool {
        self.hotspot_is_proxy_mode() && self.hotspot_session_present()
    }

    pub fn draft_proxy_index(&self) -> Option<usize> {
        let target = self.draft_proxy_profile_id.as_deref()?;
        self.proxy_profile_ids.iter().position(|id| id == target)
    }

    pub fn selected_draft_proxy_valid(&self) -> bool {
        let Some(id) = self.draft_proxy_profile_id.as_deref() else {
            return false;
        };
        self.status
            .proxy_profiles
            .iter()
            .any(|p| p.id == id && p.valid)
    }

    pub fn proxy_profile_name(&self, id: &str) -> String {
        if let Some(found) = self.status.proxy_profiles.iter().find(|p| p.id == id) {
            return found.display_label();
        }
        if id == self.status.saved_proxy_profile_id
            && !self.status.saved_proxy_profile_name.is_empty()
        {
            return self.status.saved_proxy_profile_name.clone();
        }
        if id == self.status.active_proxy_profile_id
            && !self.status.active_proxy_profile_name.is_empty()
        {
            return self.status.active_proxy_profile_name.clone();
        }
        id.to_string()
    }

    pub fn proxy_profile_dirty(&self) -> bool {
        self.draft_proxy_profile_id != self.saved_proxy_profile_id
    }

    pub fn proxy_profile_editable(&self) -> bool {
        !self.busy
            && self.status_known
            && !self.status.app_running
            && !self.status.firefox_running
            && !self.proxy_hotspot_blocking()
            && !self.ports_blocked()
            && (!self.status.proxy_running || self.status.active_route_known)
    }

    pub fn proxy_profile_can_start(&self) -> bool {
        self.status.proxy_profile_valid
            && !self.proxy_profile_dirty()
            && (!self.status.proxy_running
                || (self.status.active_route_known && self.status.proxy_profile_matches_selection))
    }

    pub fn can_apply_proxy_profile(&self) -> bool {
        self.proxy_profile_editable()
            && self.selected_draft_proxy_valid()
            && (self.proxy_profile_dirty()
                || !self.status.proxy_profile_valid
                || (self.status.proxy_running && !self.status.proxy_profile_matches_selection))
    }

    pub fn set_draft_proxy_index(&mut self, index: Option<usize>) {
        self.draft_proxy_profile_id = index.and_then(|ix| self.proxy_profile_ids.get(ix).cloned());
    }

    pub fn set_draft_proxy_profile_id(&mut self, id: Option<String>) {
        self.draft_proxy_profile_id = id;
    }

    pub fn can_refresh(&self) -> bool {
        !self.busy && !self.startup_error
    }

    pub fn can_verify(&self) -> bool {
        !self.busy && self.status_known
    }

    pub fn can_start_app(&self) -> bool {
        !self.busy
            && self.status_known
            && self.status.app_module_enabled
            && self.proxy_profile_can_start()
            && self.status.app_components_ready
            && !self.status.app_running
            && !self.ports_blocked()
    }

    pub fn can_stop_app(&self) -> bool {
        !self.busy && self.status_known && self.status.app_running && !self.status.unrecorded_app
    }

    pub fn can_restart_langpack(&self) -> bool {
        !self.busy && self.status_known && self.status.app_running && !self.status.unrecorded_app
    }

    pub fn can_start_firefox(&self) -> bool {
        !self.busy
            && self.status_known
            && self.proxy_profile_can_start()
            && !self.status.firefox_running
            && !self.ports_blocked()
            && self.status.firefox_selected_profile_valid
    }

    pub fn can_stop_firefox(&self) -> bool {
        !self.busy
            && self.status_known
            && self.status.firefox_running
            && !self.status.unrecorded_firefox
    }

    pub fn can_start_proxy(&self) -> bool {
        !self.busy
            && self.status_known
            && self.proxy_profile_can_start()
            && !self.status.proxy_running
            && !self.ports_blocked()
    }

    pub fn can_stop_proxy(&self) -> bool {
        !self.busy
            && self.status_known
            && self.status.proxy_running
            && !self.status.firefox_running
            && !self.status.app_running
            && !self.proxy_hotspot_blocking()
    }

    pub fn can_stop_all(&self) -> bool {
        !self.busy
            && self.status_known
            && (self.status.proxy_running
                || self.status.firefox_running
                || self.status.app_running
                || self.proxy_hotspot_blocking())
            && !self.status.unrecorded_firefox
            && !self.status.unrecorded_app
    }

    pub fn can_switch_hotspot_mode(&self) -> bool {
        !self.busy && self.status_known && !self.hotspot_session_present()
    }

    pub fn can_start_hotspot(&self) -> bool {
        !self.busy
            && self.status_known
            && !self.hotspot_session_present()
            && !self.hotspot_unavailable()
            && self.status.hotspot_passphrase_configured
            && (!self.hotspot_is_proxy_mode()
                || (self.status.proxy_running && self.status.listeners_ready))
    }

    pub fn can_stop_hotspot(&self) -> bool {
        !self.busy && self.status_known && self.hotspot_session_present()
    }

    pub fn profile_issues_signature(issues: &[ProfileIssue]) -> Option<String> {
        if issues.is_empty() {
            return None;
        }
        let mut parts: Vec<String> = issues
            .iter()
            .map(|i| format!("{}:{}:{}:{}", i.id, i.path, i.code, i.selected))
            .collect();
        parts.sort();
        Some(parts.join("|"))
    }

    pub fn dismiss_profile_issue_dialog(&mut self) {
        self.dismissed_profile_issue_signature =
            Self::profile_issues_signature(&self.status.firefox_profile_issues);
        self.profile_issue_dialog_open = false;
    }

    pub fn can_close_window(&self) -> bool {
        !self.busy
    }

    pub fn begin_action(&mut self, action: Action) {
        let label = action.label();
        self.busy = true;
        self.pending_action = Some(action);
        self.notice_error = false;
        self.notice_text = format!("{label}，请稍候…");
    }

    pub fn fail_action_submission(&mut self, message: impl Into<String>) {
        self.busy = false;
        self.pending_action = None;
        self.notice_error = true;
        self.notice_text = message.into();
    }

    /// Reconciles UI state when the background worker channel disconnects unexpectedly,
    /// releasing `busy` so the window remains closeable and controls do not stay permanently locked.
    pub fn mark_worker_disconnected(&mut self) {
        self.busy = false;
        self.pending_action = None;
        self.state_failed = true;
        self.status_known = false;
        self.notice_error = true;
        self.notice_text =
            "后台控制线程已意外中断，当前操作锁已释放；请检查配置或重新打开控制台。".to_string();
        self.status_badge_text = "后台中断".to_string();
        self.clear_metrics();
        self.push_activity("后台中断", SemanticTone::Danger, self.notice_text.clone());
    }

    pub fn clear_metrics(&mut self) {
        self.monitor_online = false;
        self.down_speed = "—".to_string();
        self.up_speed = "—".to_string();
        self.connection_count = "—".to_string();
        self.memory = "—".to_string();
        self.total_download = "—".to_string();
        self.total_upload = "—".to_string();
        self.chart_scale = "—".to_string();
        self.last_update = "等待核心连接".to_string();
        self.connections.clear();
        self.history.clear();
        self.sync_traffic_series_cache();
    }

    /// Applies a backend event and reports `(sync_selects, ui_changed, connections_changed)`.
    pub fn apply_event_changed(&mut self, event: Event) -> (bool, bool, bool) {
        match event {
            Event::Status(Ok(updated)) => {
                if self.status_known && !self.state_failed && self.status == updated {
                    return (false, false, false);
                }
                let prev_conns = self.connections.clone();
                let prev_online = self.monitor_online;
                let sync_selects = self.apply_status(updated);
                let conn_changed =
                    prev_online != self.monitor_online || prev_conns != self.connections;
                (sync_selects, true, conn_changed)
            }
            Event::Status(Err(error)) => {
                let prev_online = self.monitor_online;
                let prev_non_empty = !self.connections.is_empty();
                self.state_failed = true;
                self.status_known = false;
                self.notice_error = true;
                self.notice_text = error;
                self.clear_metrics();
                self.status_badge_text = "状态读取失败".to_string();
                (false, true, prev_online || prev_non_empty)
            }
            Event::Metrics(Ok(stats)) => {
                let prev_conns = self.connections.clone();
                let prev_online = self.monitor_online;
                self.apply_metrics(stats);
                if self.monitor_failed && !self.busy {
                    self.notice_error = false;
                    self.notice_text = "监控连接已恢复，正在显示实时数据。".to_string();
                }
                self.monitor_failed = false;
                let conn_changed =
                    prev_online != self.monitor_online || prev_conns != self.connections;
                (false, true, conn_changed)
            }
            Event::Metrics(Err(error)) => {
                let prev_online = self.monitor_online;
                let prev_non_empty = !self.connections.is_empty();
                self.monitor_failed = true;
                self.clear_metrics();
                self.tracker = RateTracker::default();
                self.status_badge_text = "监控重连中".to_string();
                if !self.busy {
                    self.notice_error = true;
                    self.notice_text = error;
                }
                (false, true, prev_online || prev_non_empty)
            }
            Event::Version(version) => {
                let next = format!("Mihomo {version}");
                if self.version_label == next {
                    (false, false, false)
                } else {
                    self.version_label = next;
                    (false, true, false)
                }
            }
            Event::Finished {
                message,
                error,
                admin_required,
            } => {
                let finished_action = self.pending_action.take();
                self.state_failed = false;
                self.monitor_failed = false;
                self.busy = false;
                self.notice_error = error;
                self.notice_text = message.clone();
                if admin_required {
                    let action_label = finished_action
                        .as_ref()
                        .map(|a| a.label().to_string())
                        .unwrap_or_else(|| "受控移动热点操作".to_string());
                    self.elevation_dialog = Some(ElevationDialog::Confirm { action_label });
                }
                let (tag, tone) = match (finished_action.as_ref(), error) {
                    (Some(action), true) => (
                        format!("{}失败", action_short_tag(action)),
                        SemanticTone::Danger,
                    ),
                    (None, true) => ("操作失败".to_string(), SemanticTone::Danger),
                    (Some(Action::StartFirefox), false) => {
                        ("启动 Firefox".to_string(), SemanticTone::Info)
                    }
                    (Some(action), false) => {
                        (action_short_tag(action).to_string(), SemanticTone::Success)
                    }
                    (None, false) => ("操作完成".to_string(), SemanticTone::Success),
                };
                self.push_activity(tag, tone, message);
                (false, true, false)
            }
        }
    }

    /// Applies a backend event. Returns `true` if the Overview proxy profile `Select`
    /// needs to sync its items / selected index.
    pub fn apply_event(&mut self, event: Event) -> bool {
        self.apply_event_changed(event).0
    }

    fn apply_status(&mut self, updated: CoreStatus) -> bool {
        if self.status.proxy_pid != updated.proxy_pid || !updated.api_ready {
            self.tracker = RateTracker::default();
            self.history.clear();
            self.sync_traffic_series_cache();
        }
        let was_dirty = self.proxy_profile_dirty();
        let prev_ids = self.proxy_profile_ids.clone();
        let prev_labels = self.proxy_profile_labels.clone();
        let prev_draft = self.draft_proxy_profile_id.clone();

        self.status_known = true;
        self.status = updated;

        self.proxy_profile_ids = self
            .status
            .proxy_profiles
            .iter()
            .map(|p| p.id.clone())
            .collect();
        self.proxy_profile_labels = self
            .status
            .proxy_profiles
            .iter()
            .map(|p| p.selector_label())
            .collect();

        let saved_id = (!self.status.saved_proxy_profile_id.is_empty())
            .then(|| self.status.saved_proxy_profile_id.clone());
        self.saved_proxy_profile_id = saved_id.clone();

        if !self.proxy_profile_initialized {
            self.draft_proxy_profile_id = saved_id;
            self.proxy_profile_initialized = true;
        } else if !was_dirty {
            self.draft_proxy_profile_id = saved_id;
        } else if let Some(draft_id) = self.draft_proxy_profile_id.as_deref()
            && !self.proxy_profile_ids.iter().any(|id| id == draft_id)
        {
            // Draft profile was removed externally; fall back cleanly to saved selection.
            self.draft_proxy_profile_id = saved_id;
        }

        let sync_selects = prev_ids != self.proxy_profile_ids
            || prev_labels != self.proxy_profile_labels
            || prev_draft != self.draft_proxy_profile_id;

        if !self.status.api_ready {
            self.clear_metrics();
            self.status_badge_text = if self.status.proxy_running {
                "监控未连接".to_string()
            } else {
                "核心已停止".to_string()
            };
        }

        if !self.first_status_received || (self.state_failed && !self.busy) {
            self.notice_error = false;
            self.notice_text = if self.status.proxy_running {
                "已连接工作空间。流量只统计专属核心。".to_string()
            } else {
                "准备就绪。启动 App 或 Firefox 时会自动启动专属核心。".to_string()
            };
            self.first_status_received = true;
        }
        self.state_failed = false;

        match Self::profile_issues_signature(&self.status.firefox_profile_issues) {
            None => {
                self.profile_issue_dialog_open = false;
                self.dismissed_profile_issue_signature = None;
            }
            Some(sig) => {
                if self.dismissed_profile_issue_signature.as_deref() != Some(sig.as_str()) {
                    self.profile_issue_dialog_open = true;
                }
            }
        }

        sync_selects
    }

    fn apply_metrics(&mut self, stats: ConnectionSnapshot) {
        let (upload, download, reset) = self.tracker.sample(
            self.status.proxy_pid,
            stats.upload_total,
            stats.download_total,
            Instant::now(),
        );
        if reset {
            self.history.clear();
        }
        self.history.push_back((upload, download));
        while self.history.len() > MAX_TRAFFIC_SAMPLES {
            self.history.pop_front();
        }
        self.sync_traffic_series_cache();
        let maximum = self
            .history
            .iter()
            .flat_map(|(up, down)| [*up, *down])
            .fold(1024.0, f64::max)
            * 1.1;
        self.chart_max_bytes = maximum;
        self.chart_scale = format!("{}/s", format_bytes(maximum));
        self.down_speed = format!("{}/s", format_bytes(download));
        self.up_speed = format!("{}/s", format_bytes(upload));
        self.total_download = format_bytes(stats.download_total as f64);
        self.total_upload = format_bytes(stats.upload_total as f64);
        self.memory = stats
            .memory
            .map(|bytes| format_bytes(bytes as f64))
            .unwrap_or_else(|| "—".to_string());

        let mut connections = stats.connections.unwrap_or_default();
        self.connection_count = connections.len().to_string();
        connections
            .sort_by_key(|item| std::cmp::Reverse(item.download.saturating_add(item.upload)));
        self.connections = connections
            .into_iter()
            .take(MAX_CONNECTIONS)
            .map(|item| ConnectionEntry {
                destination: item.destination(),
                network: item.metadata.network.to_uppercase(),
                chain: item
                    .chains
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "—".to_string()),
                rule: item.rule,
                upload_bytes: item.upload,
                download_bytes: item.download,
                upload: format_bytes(item.upload as f64),
                download: format_bytes(item.download as f64),
            })
            .collect();

        self.monitor_online = true;
        self.status_badge_text = "核心在线".to_string();
        self.last_update = format!("现在 · {} (UTC)", utc_clock().trim_end_matches(" UTC"));
    }

    pub fn push_activity(
        &mut self,
        tag: impl Into<String>,
        tone: SemanticTone,
        message: impl Into<String>,
    ) {
        self.activity.push_front(ActivityEntry {
            time_utc: utc_clock(),
            tag: tag.into(),
            tone,
            message: message.into(),
        });
        self.activity.truncate(MAX_ACTIVITY_ENTRIES);
    }

    pub fn clear_activity(&mut self) {
        self.activity.clear();
    }

    pub fn format_activity_for_clipboard(&self) -> String {
        self.activity
            .iter()
            .map(|entry| format!("{}  [{}]  {}", entry.time_utc, entry.tag, entry.message))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn build_traffic_series(history: &VecDeque<(f64, f64)>) -> Vec<TrafficSample> {
        let pad = MAX_TRAFFIC_SAMPLES.saturating_sub(history.len());
        let mut out = Vec::with_capacity(MAX_TRAFFIC_SAMPLES);
        for index in 0..pad {
            out.push(TrafficSample {
                index,
                download: 0.0,
                upload: 0.0,
            });
        }
        for (offset, (up, down)) in history.iter().enumerate() {
            out.push(TrafficSample {
                index: pad + offset,
                download: *down,
                upload: *up,
            });
        }
        out
    }

    pub fn sync_traffic_series_cache(&mut self) {
        self.traffic_series_cache = Self::build_traffic_series(&self.history);
    }

    pub fn traffic_series(&self) -> Vec<TrafficSample> {
        self.traffic_series_cache.clone()
    }

    pub fn filtered_connections(&self) -> Vec<ConnectionEntry> {
        let query = self.search_query.trim().to_lowercase();
        self.connections
            .iter()
            .filter(|row| match self.protocol_filter {
                ProtocolFilter::All => true,
                ProtocolFilter::Tcp => row.network.eq_ignore_ascii_case("TCP"),
                ProtocolFilter::Udp => row.network.eq_ignore_ascii_case("UDP"),
            })
            .filter(|row| {
                if query.is_empty() {
                    return true;
                }
                row.destination.to_lowercase().contains(&query)
                    || row.chain.to_lowercase().contains(&query)
                    || row.rule.to_lowercase().contains(&query)
                    || row.network.to_lowercase().contains(&query)
            })
            .cloned()
            .collect()
    }

    pub fn protocol_counts(&self) -> (usize, usize, usize) {
        let total = self.connections.len();
        let tcp = self
            .connections
            .iter()
            .filter(|row| row.network.eq_ignore_ascii_case("TCP"))
            .count();
        let udp = self
            .connections
            .iter()
            .filter(|row| row.network.eq_ignore_ascii_case("UDP"))
            .count();
        (total, tcp, udp)
    }

    /// Conditional inline alert shown above MetricStrip on Overview.
    pub fn inline_banner(&self) -> Option<InlineBanner> {
        if self.notice_error {
            return Some(InlineBanner {
                tone: SemanticTone::Danger,
                message: self.notice_text.clone(),
            });
        }
        if self.busy {
            return Some(InlineBanner {
                tone: SemanticTone::Info,
                message: self.notice_text.clone(),
            });
        }
        if self.status_known && self.proxy_profile_dirty() {
            let target = self
                .draft_proxy_profile_id
                .as_deref()
                .map(|id| self.proxy_profile_name(id))
                .unwrap_or_else(|| "未选择".to_string());
            let restart_hint = if self.status.proxy_running {
                "保存并重启核心"
            } else {
                "保存选择"
            };
            return Some(InlineBanner {
                tone: SemanticTone::Warning,
                message: format!(
                    "代理配置已修改为「{target}」，点击「应用配置」后{restart_hint}；未应用前启动按钮已禁用。"
                ),
            });
        }
        if self.status_known && self.status.proxy_running && !self.status.active_route_known {
            return Some(InlineBanner {
                tone: SemanticTone::Warning,
                message: "当前运行代理配置未确认，请先停止专属核心后重新应用配置。".to_string(),
            });
        }
        None
    }

    pub fn sidebar_exit_header(&self) -> &'static str {
        if self.status.proxy_running {
            "当前运行配置"
        } else {
            "已保存代理配置"
        }
    }

    pub fn sidebar_exit_caption(&self) -> String {
        if !self.status_known {
            return "正在读取配置".to_string();
        }
        if self.status.proxy_running && !self.status.active_route_known {
            return "运行配置未确认".to_string();
        }
        if self.status.proxy_running {
            if !self.status.active_proxy_profile_name.is_empty() {
                return self.status.active_proxy_profile_name.clone();
            }
            if !self.status.active_proxy_profile_id.is_empty() {
                return self.proxy_profile_name(&self.status.active_proxy_profile_id);
            }
            return "未识别运行配置".to_string();
        }
        let saved = if !self.status.saved_proxy_profile_name.is_empty() {
            self.status.saved_proxy_profile_name.clone()
        } else if !self.status.saved_proxy_profile_id.is_empty() {
            self.proxy_profile_name(&self.status.saved_proxy_profile_id)
        } else {
            return "尚未选择代理配置".to_string();
        };
        format!("{saved}（已保存）")
    }

    pub fn proxy_profile_badge(&self) -> (SemanticTone, &'static str) {
        if !self.status_known {
            (SemanticTone::Neutral, "正在读取")
        } else if self.proxy_profile_dirty() {
            (SemanticTone::Warning, "有未应用的变更")
        } else if self.status.proxy_running && !self.status.active_route_known {
            (SemanticTone::Danger, "运行配置未确认")
        } else if !self.status.proxy_profile_valid {
            (SemanticTone::Warning, "尚未选择有效配置")
        } else if self.status.proxy_running && !self.status.proxy_profile_matches_selection {
            (SemanticTone::Warning, "运行配置与已保存不一致")
        } else if self.status.proxy_running {
            (SemanticTone::Success, "已保存与当前运行一致")
        } else {
            (SemanticTone::Neutral, "已保存 · 待启动")
        }
    }

    pub fn saved_proxy_profile_summary(&self) -> String {
        if !self.status_known {
            return "正在读取…".to_string();
        }
        if !self.status.proxy_profile_valid || self.status.saved_proxy_profile_id.is_empty() {
            return "无有效选择".to_string();
        }
        if !self.status.saved_proxy_profile_name.is_empty() {
            self.status.saved_proxy_profile_name.clone()
        } else {
            self.proxy_profile_name(&self.status.saved_proxy_profile_id)
        }
    }

    pub fn active_proxy_profile_summary(&self) -> (SemanticTone, String) {
        if !self.status_known {
            return (SemanticTone::Neutral, "正在读取…".to_string());
        }
        if self.proxy_profile_dirty() {
            let target = self
                .draft_proxy_profile_id
                .as_deref()
                .map(|id| self.proxy_profile_name(id))
                .unwrap_or_else(|| "未选择".to_string());
            return (SemanticTone::Warning, format!("待应用 · {target}"));
        }
        if self.status.proxy_running {
            if !self.status.active_route_known {
                return (
                    SemanticTone::Danger,
                    "未确认 · 请先停止专属核心".to_string(),
                );
            }
            let active_label = if !self.status.active_proxy_profile_name.is_empty() {
                self.status.active_proxy_profile_name.clone()
            } else {
                self.proxy_profile_name(&self.status.active_proxy_profile_id)
            };
            if self.status.proxy_profile_matches_selection {
                (SemanticTone::Success, format!("一致 · {active_label}"))
            } else {
                (
                    SemanticTone::Warning,
                    format!("不一致 · 运行中为 {active_label}"),
                )
            }
        } else if self.status.proxy_profile_valid {
            (SemanticTone::Neutral, "未启动 · 下次启动生效".to_string())
        } else {
            (
                SemanticTone::Warning,
                "无有效选择 · 请前往「管理」登记或修复".to_string(),
            )
        }
    }

    pub fn proxy_profile_hint(&self) -> &'static str {
        if !self.status_known {
            "正在读取状态"
        } else if self.proxy_hotspot_blocking() {
            "停止代理模式热点后可切换"
        } else if self.status.app_running || self.status.firefox_running {
            "关闭 App 与 Firefox 后可切换"
        } else if self.ports_blocked() {
            "请先释放被占用的专属端口"
        } else if self.status.proxy_running && !self.status.active_route_known {
            "请先停止专属核心后重新应用"
        } else if self.proxy_profile_dirty() {
            "点击「应用配置」保存并生效"
        } else if self.status.proxy_profiles.is_empty() {
            "请点击「管理」登记 YAML 配置"
        } else {
            "手动切换，不会自动替换出口"
        }
    }

    pub fn app_status_caption(&self) -> (SemanticTone, String) {
        if !self.status_known {
            return (SemanticTone::Neutral, "正在读取状态…".to_string());
        }
        if !self.status.app_module_enabled {
            let cli = if self.status.cli_ready {
                "命令行已就绪"
            } else {
                "请安装命令行组件"
            };
            return (
                if self.status.cli_ready {
                    SemanticTone::Info
                } else {
                    SemanticTone::Warning
                },
                format!("纯 CLI 模式 · {cli}"),
            );
        }
        if self.status.unrecorded_app {
            (
                SemanticTone::Danger,
                "检测到未登记实例，请先正常关闭后再操作".to_string(),
            )
        } else if self.status.app_running {
            let dll = if self.status.hook_loaded {
                "代理 DLL 已加载"
            } else {
                "代理 DLL 未确认"
            };
            (
                SemanticTone::Success,
                format!("运行中 · PID {} · {dll}", self.status.app_pid),
            )
        } else if !self.status.app_components_ready {
            (
                SemanticTone::Warning,
                "固定组件缺失或待核对，暂不可启动".to_string(),
            )
        } else {
            (
                SemanticTone::Neutral,
                "未运行 · 启动时自动接入专属代理".to_string(),
            )
        }
    }

    pub fn cli_mode_status_caption(&self) -> (SemanticTone, String) {
        if !self.status_known {
            return (SemanticTone::Neutral, "正在读取状态…".to_string());
        }
        match (
            self.status.proxy_running && self.status.listeners_ready,
            self.status.cli_ready,
        ) {
            (true, true) => (
                SemanticTone::Success,
                "纯 CLI 模式 · 代理与命令行均已就绪".to_string(),
            ),
            (false, true) => (
                SemanticTone::Info,
                "纯 CLI 模式 · 命令行已就绪，请先启动专属核心".to_string(),
            ),
            (true, false) => (
                SemanticTone::Warning,
                "纯 CLI 模式 · 核心已运行，但命令行组件缺失".to_string(),
            ),
            (false, false) => (
                SemanticTone::Warning,
                "纯 CLI 模式 · 命令行组件缺失且核心未启动".to_string(),
            ),
        }
    }

    pub fn langpack_status_caption(&self) -> (SemanticTone, String) {
        if !self.status_known {
            return (SemanticTone::Neutral, "正在读取状态…".to_string());
        }
        if self.status.langpack_ready {
            (
                SemanticTone::Success,
                format!("简体中文已附加 · {} 个界面", self.status.langpack_targets),
            )
        } else if self.status.langpack_running {
            (
                SemanticTone::Info,
                "简体中文 · 正在等待窗口附加".to_string(),
            )
        } else if self.status.app_running {
            (
                SemanticTone::Warning,
                "宿主未运行 · 点击「重连汉化」恢复".to_string(),
            )
        } else {
            (
                SemanticTone::Neutral,
                "未运行 · 随 Antigravity 自动启动".to_string(),
            )
        }
    }

    pub fn firefox_status_caption(&self) -> (SemanticTone, String) {
        if !self.status_known {
            return (SemanticTone::Neutral, "正在读取状态…".to_string());
        }
        let selected_label = if self.status.firefox_selected_profile.is_empty() {
            "未选择".to_string()
        } else {
            self.status.firefox_selected_profile.clone()
        };
        if self.status.unrecorded_firefox {
            (
                SemanticTone::Danger,
                "独立 profile 已在面板外打开，请先正常关闭".to_string(),
            )
        } else if self.status.firefox_running {
            let active = if self.status.firefox_running_profile.is_empty() {
                selected_label
            } else {
                self.status.firefox_running_profile.clone()
            };
            (
                SemanticTone::Success,
                format!(
                    "运行中 · PID {} · profile: {active}",
                    self.status.firefox_pid
                ),
            )
        } else if !self.status.firefox_selected_profile_valid {
            (
                SemanticTone::Warning,
                format!("配置目录「{selected_label}」异常或已移走 · 请前往设置处理"),
            )
        } else {
            (
                SemanticTone::Neutral,
                format!("未运行 · 下次启动 profile: {selected_label}"),
            )
        }
    }

    pub fn core_status_caption(&self) -> (SemanticTone, String) {
        if !self.status_known {
            return (SemanticTone::Neutral, "正在读取状态…".to_string());
        }
        if self.status.unrecorded_proxy {
            (
                SemanticTone::Danger,
                "检测到未登记核心，已保护不接管".to_string(),
            )
        } else if self.status.ports_occupied {
            (
                SemanticTone::Danger,
                "专属端口被其他进程占用，请先释放".to_string(),
            )
        } else if self.status.proxy_running {
            let api = if self.status.api_ready {
                "监控已启用"
            } else {
                "等待监控就绪"
            };
            (
                SemanticTone::Success,
                format!("运行中 · PID {} · {api}", self.status.proxy_pid),
            )
        } else {
            (
                SemanticTone::Neutral,
                "未运行 · 独立回环代理核心".to_string(),
            )
        }
    }

    pub fn hotspot_mode_badge(&self) -> (SemanticTone, &'static str) {
        if self.hotspot_is_proxy_mode() {
            (SemanticTone::Info, "跟随代理配置")
        } else {
            (SemanticTone::Neutral, "正常热点 · 宿主机直出")
        }
    }

    pub fn hotspot_status_caption(&self) -> (SemanticTone, String) {
        if !self.status_known {
            return (SemanticTone::Neutral, "正在读取热点状态…".to_string());
        }
        let ssid = if self.status.hotspot_ssid.is_empty() {
            "Antigravity-AP"
        } else {
            self.status.hotspot_ssid.as_str()
        };
        let clients_text = if self.status.hotspot_max_clients > 0 {
            format!(
                "{}/{} 台终端",
                self.status.hotspot_clients, self.status.hotspot_max_clients
            )
        } else {
            format!("{} 台终端", self.status.hotspot_clients)
        };
        if self.hotspot_unavailable() {
            let msg = self
                .status
                .hotspot_error
                .as_ref()
                .map(|e| e.message.as_str())
                .filter(|m| !m.is_empty())
                .unwrap_or("热点状态不可用");
            if self.status.hotspot_session_active || self.status.hotspot_core_pid > 0 {
                return (
                    SemanticTone::Danger,
                    format!("不可用（有残留会话） · {msg} · 可点击「清理热点」恢复"),
                );
            }
            return (SemanticTone::Danger, format!("不可用 · {msg}"));
        }
        if self.hotspot_in_transition() {
            return (SemanticTone::Warning, format!("切换中 · {ssid}"));
        }
        if self.hotspot_gateway_unready() {
            let gw_suffix = if self.status.hotspot_gateway_ip.is_empty() {
                String::new()
            } else {
                format!(" · {}", self.status.hotspot_gateway_ip)
            };
            if self.hotspot_is_proxy_mode()
                && (!self.status.proxy_running || !self.status.listeners_ready)
            {
                return (
                    SemanticTone::Warning,
                    format!("网关/DHCP 未就绪，请点击重置热点{gw_suffix} · 代理模式需先启动主核心"),
                );
            }
            return (
                SemanticTone::Warning,
                format!("网关/DHCP 未就绪，请点击重置热点{gw_suffix} · {ssid}"),
            );
        }
        if self.status.hotspot_running {
            return (
                SemanticTone::Success,
                format!("运行中 · {ssid} · {clients_text}"),
            );
        }
        if self.status.hotspot_session_active || self.status.hotspot_core_pid > 0 {
            return (
                SemanticTone::Warning,
                format!("残留会话待清理 · {ssid} · 请点击「清理热点」恢复"),
            );
        }
        if self.hotspot_is_proxy_mode()
            && (!self.status.proxy_running || !self.status.listeners_ready)
        {
            return (
                SemanticTone::Warning,
                format!("待命 · {ssid} · 代理模式需先启动主核心"),
            );
        }
        if !self.status.hotspot_passphrase_configured {
            return (
                SemanticTone::Warning,
                format!("待命 · {ssid} · 请先在设置页配置热点口令"),
            );
        }
        if !self.status.is_admin {
            return (
                SemanticTone::Neutral,
                format!("待命 · {ssid} · 开启时将弹窗按需提权"),
            );
        }
        (
            SemanticTone::Neutral,
            format!("待命 · {ssid} · {clients_text}"),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ProxyProfileSummary;

    fn sample_profiles() -> Vec<ProxyProfileSummary> {
        vec![
            ProxyProfileSummary {
                id: "main_exit".into(),
                name: "主线代理配置".into(),
                config: "proxy/main.yaml".into(),
                target_group: "PROXY".into(),
                exists: true,
                valid: true,
                selected: true,
                active: true,
                ..Default::default()
            },
            ProxyProfileSummary {
                id: "backup_node".into(),
                name: "备用节点配置".into(),
                config: "proxy/backup.yaml".into(),
                target_group: "PROXY".into(),
                exists: true,
                valid: true,
                selected: false,
                active: false,
                ..Default::default()
            },
        ]
    }

    fn online_status() -> CoreStatus {
        CoreStatus {
            proxy_running: true,
            proxy_pid: 4200,
            listeners_ready: true,
            api_ready: true,
            app_components_ready: true,
            saved_proxy_profile_id: "main_exit".into(),
            saved_proxy_profile_name: "主线代理配置".into(),
            active_proxy_profile_id: "main_exit".into(),
            active_proxy_profile_name: "主线代理配置".into(),
            proxy_profile_valid: true,
            proxy_profile_matches_selection: true,
            active_route_known: true,
            proxy_profiles: sample_profiles(),
            hotspot_passphrase_configured: true,
            is_admin: true,
            ..Default::default()
        }
    }

    #[test]
    fn dirty_proxy_profile_draft_survives_background_status_refresh() {
        let mut state = PanelState::default();
        assert!(state.apply_event(Event::Status(Ok(online_status()))));
        assert_eq!(state.draft_proxy_profile_id.as_deref(), Some("main_exit"));
        assert!(!state.proxy_profile_dirty());
        assert!(state.can_start_app());

        state.set_draft_proxy_profile_id(Some("backup_node".into()));
        assert!(state.proxy_profile_dirty());
        assert!(state.can_apply_proxy_profile());
        assert!(!state.can_start_app());

        // Background status poll must preserve dirty draft.
        assert!(!state.apply_event(Event::Status(Ok(online_status()))));
        assert_eq!(state.draft_proxy_profile_id.as_deref(), Some("backup_node"));
        assert!(state.proxy_profile_dirty());
    }

    #[test]
    fn proxy_hotspot_blocks_core_stop_and_profile_switch_while_normal_mode_does_not() {
        let mut state = PanelState::default();
        let mut status = online_status();
        status.hotspot_running = true;
        status.hotspot_mode = "proxy".into();
        status.hotspot_state = "on".into();
        state.apply_event(Event::Status(Ok(status.clone())));

        assert!(state.proxy_hotspot_blocking());
        assert!(!state.can_stop_proxy());
        assert!(!state.proxy_profile_editable());
        assert!(!state.can_switch_hotspot_mode());
        assert!(state.can_stop_hotspot());

        // Normal mode does not depend on main core.
        status.hotspot_mode = "normal".into();
        status.proxy_running = false;
        status.listeners_ready = false;
        status.hotspot_running = false;
        status.hotspot_state = "off".into();
        state.apply_event(Event::Status(Ok(status)));
        assert!(!state.proxy_hotspot_blocking());
        assert!(state.can_start_hotspot());
        assert!(state.can_switch_hotspot_mode());
    }

    #[test]
    fn proxy_mode_hotspot_cannot_start_without_main_core() {
        let mut state = PanelState::default();
        let mut status = online_status();
        status.proxy_running = false;
        status.listeners_ready = false;
        status.hotspot_mode = "proxy".into();
        state.apply_event(Event::Status(Ok(status)));

        assert!(!state.can_start_hotspot());
        let (tone, caption) = state.hotspot_status_caption();
        assert_eq!(tone, SemanticTone::Warning);
        assert!(caption.contains("需先启动主核心"));
    }

    #[test]
    fn admin_required_event_opens_elevation_confirm_dialog() {
        let mut state = PanelState::default();
        state.begin_action(Action::StartHotspot(None));
        state.apply_event(Event::Finished {
            message: "热点启停需要管理员权限。（ADMIN_REQUIRED · hotspot）".into(),
            error: true,
            admin_required: true,
        });
        assert!(!state.busy);
        assert!(matches!(
            state.elevation_dialog,
            Some(ElevationDialog::Confirm { .. })
        ));
    }

    #[test]
    fn worker_disconnect_releases_busy_and_allows_window_close() {
        let mut state = PanelState::default();
        state.begin_action(Action::StartProxy);
        assert!(!state.can_close_window());
        state.mark_worker_disconnected();
        assert!(!state.busy);
        assert!(state.can_close_window());
        assert!(state.notice_error);
        assert_eq!(state.status_badge_text, "后台中断");
    }

    #[test]
    fn hotspot_residual_session_enables_cleanup_and_blocks_mode_and_proxy() {
        let mut state = PanelState::default();
        // Scenario 1: hotspot_session_active=true after crash/reboot while WinRT reports unavailable.
        let mut status = online_status();
        status.hotspot_mode = "proxy".into();
        status.hotspot_running = false;
        status.hotspot_core_pid = 0;
        status.hotspot_state = "unavailable".into();
        status.hotspot_session_active = true;
        state.apply_event(Event::Status(Ok(status.clone())));

        assert!(state.hotspot_session_present());
        assert!(state.can_stop_hotspot());
        assert!(!state.can_start_hotspot());
        assert!(!state.can_switch_hotspot_mode());
        assert!(state.proxy_hotspot_blocking());
        assert!(!state.can_stop_proxy());
        assert!(!state.proxy_profile_editable());
        let (tone, caption) = state.hotspot_status_caption();
        assert_eq!(tone, SemanticTone::Danger);
        assert!(caption.contains("清理热点"));

        // Scenario 2: half-failed stop where hotspot_state="off" but residual session persists.
        status.hotspot_state = "off".into();
        state.apply_event(Event::Status(Ok(status)));
        assert!(state.hotspot_session_present());
        assert!(state.can_stop_hotspot());
        assert!(!state.can_start_hotspot());
        assert!(!state.can_switch_hotspot_mode());
        let (tone, caption) = state.hotspot_status_caption();
        assert_eq!(tone, SemanticTone::Warning);
        assert!(caption.contains("清理热点"));
    }

    #[test]
    fn hotspot_requires_configured_passphrase_before_start() {
        let mut state = PanelState::default();
        let mut status = online_status();
        status.is_admin = false;
        status.hotspot_passphrase_configured = false;
        state.apply_event(Event::Status(Ok(status.clone())));
        assert!(!state.can_start_hotspot());
        let (tone, caption) = state.hotspot_status_caption();
        assert_eq!(tone, SemanticTone::Warning);
        assert!(caption.contains("请先在设置页配置热点口令"));

        status.hotspot_passphrase_configured = true;
        state.apply_event(Event::Status(Ok(status)));
        assert!(state.can_start_hotspot());
    }

    #[test]
    fn hotspot_gateway_unready_exposes_warning_caption_and_reset_guard() {
        let mut state = PanelState::default();
        let mut status = online_status();
        status.hotspot_running = true;
        status.hotspot_state = "on".into();
        status.hotspot_mode = "proxy".into();
        status.hotspot_gateway_ready = false;
        status.hotspot_gateway_ip = "169.254.18.4".into();
        state.apply_event(Event::Status(Ok(status.clone())));

        assert!(state.hotspot_gateway_unready());
        assert!(state.can_reset_hotspot());
        let (tone, caption) = state.hotspot_status_caption();
        assert_eq!(tone, SemanticTone::Warning);
        assert!(caption.contains("网关/DHCP 未就绪，请点击重置热点"));
        assert!(caption.contains("169.254.18.4"));

        // Proxy mode with offline main core disables ResetHotspot while keeping warning visible.
        status.proxy_running = false;
        status.listeners_ready = false;
        state.apply_event(Event::Status(Ok(status.clone())));
        assert!(state.hotspot_gateway_unready());
        assert!(!state.can_reset_hotspot());

        // Normal mode allows ResetHotspot even when main core is stopped.
        status.hotspot_mode = "normal".into();
        state.apply_event(Event::Status(Ok(status.clone())));
        assert!(state.hotspot_gateway_unready());
        assert!(state.can_reset_hotspot());

        // Once 192.168.137.1 gateway is ready, warning and reset action clear immediately.
        status.hotspot_gateway_ready = true;
        status.hotspot_gateway_ip = "192.168.137.1".into();
        state.apply_event(Event::Status(Ok(status)));
        assert!(!state.hotspot_gateway_unready());
        assert!(!state.can_reset_hotspot());
        let (tone, caption) = state.hotspot_status_caption();
        assert_eq!(tone, SemanticTone::Success);
        assert!(caption.contains("运行中"));
    }

    #[test]
    fn pure_cli_mode_disables_app_start_and_reports_readiness() {
        let mut state = PanelState::default();
        let mut status = online_status();
        status.app_module_enabled = false;
        status.cli_ready = true;
        state.apply_event(Event::Status(Ok(status.clone())));

        assert!(!state.can_start_app());
        let (tone, caption) = state.cli_mode_status_caption();
        assert_eq!(tone, SemanticTone::Success);
        assert!(caption.contains("纯 CLI 模式"));
        assert!(caption.contains("代理与命令行均已就绪"));

        status.cli_ready = false;
        state.apply_event(Event::Status(Ok(status)));
        let (tone2, caption2) = state.cli_mode_status_caption();
        assert_eq!(tone2, SemanticTone::Warning);
        assert!(caption2.contains("命令行组件缺失"));
    }
}
