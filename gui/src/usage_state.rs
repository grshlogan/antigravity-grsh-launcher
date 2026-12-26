use crate::{
    model::{
        AccountSegment, LifecycleEvent, SessionAnnotation, StepSeriesPoint, UnclaimedFingerprint,
        UsageAccountSummary, UsageActiveContext, UsageAutoProbeStatus, UsageCacheDiagnostics,
        UsageCalibrationEstimate, UsageCompactionEvent, UsageCompactionRoi, UsageCongestionCell,
        UsageContextCategories, UsageContextHog, UsageDashboard, UsageEffortBreakdown,
        UsageFamilyShare, UsageFilters, UsageHeatmapDay, UsageKpis, UsageLedger, UsageModelRow,
        UsageProjectOption, UsageQuotaSnapshot, UsageSeriesBucket, UsageSessionDetail,
        UsageSessionModelUsed, UsageSessionSummary, UsageSoloWindow, UsageStepRow, UsageSubView,
        UsageSubagentRow, UsageSurvivalBin, UsageToolOutputSubsplit, UsageTurnRow,
    },
    state::SemanticTone,
};
use gpui_kit::UniformListScrollHandle;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::{Duration, Instant},
};

pub const OUTER_SCROLL_COOLDOWN_MS: u64 = 350;
pub const MINIMAP_WHEEL_HOLD_MS: u64 = 400;
pub const AUTO_PROBE_GRACE_BUFFER_MS: u64 = 12_000;
pub const AUTO_PROBE_REFRESH_THROTTLE_MS: u64 = 15_000;
pub const AUTO_PROBE_MAX_RETRIES_PER_DUE: u32 = 4;

#[derive(Clone, Debug)]
pub struct UsageSoloWindowModal {
    pub account_id: String,
    pub account_label: String,
    pub editing_window_id: Option<String>,
    pub start_mode: String, // "exact" | "fingerprint_zero"
    pub unbounded: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct UsageAccountModal {
    pub is_edit: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct UsageBindConflictModal {
    pub account_id: String,
    pub account_label: String,
    pub conflict_message: String,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct UsageBatchAssignModal {
    pub target_account_id: String,
    pub project_id: String,
    pub only_unattributed: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct UsageClaimFingerprintModal {
    pub fp_hash: String,
    pub short_code: String,
    pub draft_id: String,
    pub steps_count: u64,
    pub total_tokens: u64,
    pub target_account_id: String,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionDetailTab {
    Turns,
    Lifecycle,
    Subagents,
    HogsAndAnnotation,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SessionTreeRowKind {
    Project {
        key: String,
        label: String,
        expanded: bool,
        conversation_count: usize,
    },
    Conversation {
        session_id: String,
        title: String,
        short_code: String,
        has_subagents: bool,
        expanded: bool,
    },
    Subagent {
        session_id: String,
        name: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatSessionTreeRow {
    pub kind: SessionTreeRowKind,
    pub depth: u8,
    pub is_last_sibling: bool,
    pub parent_continues: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MinimapDragMode {
    #[default]
    None,
    PanWindow,
    ResizeLeft,
    ResizeRight,
}

#[derive(Clone, Debug)]
pub struct CurveCacheStats {
    pub step_count: usize,
    pub peak_context: Option<u64>,
    pub avg_cache_hit: Option<f64>,
    pub peak_ttft_ms: Option<f64>,
    pub peak_tps: Option<f64>,
    pub compaction_count: usize,
    pub cache_bust_count: usize,
    pub distinct_accounts: usize,
}

#[derive(Clone, Debug)]
pub struct CachedCurvePrepared {
    pub session_id: String,
    pub step_len: usize,
    pub first_step_idx: i64,
    pub last_step_idx: i64,
    pub is_decode: bool,
    pub attribution_signature: u64,
    pub ordered_accounts: Arc<[String]>,
    pub stats: CurveCacheStats,
    pub ctx_vals: Arc<[Option<f64>]>,
    pub ttft_vals: Arc<[Option<f64>]>,
    pub tps_vals: Arc<[Option<f64>]>,
    pub compaction_indices: Arc<[usize]>,
    pub stage_runs: Arc<[(usize, usize, String)]>,
    /// Minimap (720-column) context series emitted once per prepared curve, tagged with an
    /// explicit real-gap flag so the painter can tell `None` breakpoints from index stride.
    pub minimap_ctx_decimated: Arc<[(usize, f64, bool)]>,
    pub full_ctx_peak: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttributionRangeMode {
    StepRange,
    Segment,
    WholeSession,
}

#[derive(Clone, Debug)]
pub struct UsageAdjustAttributionModal {
    pub session_id: String,
    pub mode: AttributionRangeMode,
    pub target_account_id: String,
    pub selected_segment_index: Option<usize>,
    pub cascade_subagents: bool,
    pub restore_confirming: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct UsageResetLedgerModal {
    pub clear_quota_snapshots: bool,
    pub submitting: bool,
    pub error: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SessionCurveViewport {
    /// Inclusive zero-based start index into `step_series`.
    pub start: usize,
    /// Exclusive end index into `step_series` (always > start when total > 0).
    pub end: usize,
    /// Total number of steps represented by the last sync.
    pub total: usize,
    /// Currently hovered index into `step_series` (not step_idx).
    pub hover_idx: Option<usize>,
    pub dragging: bool,
    pub drag_start_x: f32,
    pub drag_start_view_start: usize,
    pub drag_start_view_end: usize,
    pub last_canvas_width: f32,
    pub minimap_drag_mode: MinimapDragMode,
    pub minimap_width: f32,
    pub last_outer_detail_scroll_at: Option<Instant>,
    pub minimap_wheel_active_until: Option<Instant>,
}

impl Default for SessionCurveViewport {
    fn default() -> Self {
        Self::full(0)
    }
}

impl SessionCurveViewport {
    pub fn full(total: usize) -> Self {
        Self {
            start: 0,
            end: total,
            total,
            hover_idx: None,
            dragging: false,
            drag_start_x: 0.0,
            drag_start_view_start: 0,
            drag_start_view_end: total,
            last_canvas_width: 600.0,
            minimap_drag_mode: MinimapDragMode::None,
            minimap_width: 600.0,
            last_outer_detail_scroll_at: None,
            minimap_wheel_active_until: None,
        }
    }

    pub fn sync_total(&mut self, total: usize) {
        if self.total == total {
            return;
        }
        *self = Self::full(total);
    }

    pub fn reset(&mut self) {
        self.start = 0;
        self.end = self.total;
        self.dragging = false;
        self.minimap_drag_mode = MinimapDragMode::None;
        self.hover_idx = None;
    }

    pub fn note_outer_detail_scroll(&mut self, now: Instant) {
        self.last_outer_detail_scroll_at = Some(now);
        self.minimap_wheel_active_until = None;
    }

    pub fn disarm_minimap_wheel(&mut self) {
        self.minimap_wheel_active_until = None;
    }

    /// Pass-through inertia guard: only captures wheel zoom on the Overview Minimap if a wheel
    /// gesture starts inside it without an active outer detail-pane scroll within 350 ms.
    /// Once armed, stays armed for continuous ticks until idle for 400 ms or pointer leaves.
    pub fn should_minimap_capture_wheel(&mut self, now: Instant) -> bool {
        if self
            .minimap_wheel_active_until
            .is_some_and(|until| now <= until)
        {
            self.minimap_wheel_active_until =
                Some(now + Duration::from_millis(MINIMAP_WHEEL_HOLD_MS));
            return true;
        }
        if self.last_outer_detail_scroll_at.is_some_and(|t| {
            now.saturating_duration_since(t) < Duration::from_millis(OUTER_SCROLL_COOLDOWN_MS)
        }) {
            return false;
        }
        self.minimap_wheel_active_until = Some(now + Duration::from_millis(MINIMAP_WHEEL_HOLD_MS));
        true
    }

    /// Pans the minimap brush window directly in mouse direction (`dx > 0` moves window right).
    pub fn minimap_pan_by_delta_px(&mut self, start_view: usize, end_view: usize, dx: f32) -> bool {
        if self.total <= 1 {
            return false;
        }
        let span = end_view.saturating_sub(start_view).clamp(1, self.total);
        if span >= self.total {
            return false;
        }
        let width = self.minimap_width.max(1.0);
        let shift = ((dx / width) * self.total as f32).round() as isize;
        let max_start = (self.total - span) as isize;
        let next_start = (start_view as isize + shift).clamp(0, max_start) as usize;
        let next_end = next_start + span;
        let changed = next_start != self.start || next_end != self.end;
        self.start = next_start;
        self.end = next_end;
        changed
    }

    /// Resizes the left edge of the minimap brush window, keeping at least 1 step visible.
    pub fn minimap_resize_left_px(&mut self, start_view: usize, end_view: usize, dx: f32) -> bool {
        if self.total <= 1 {
            return false;
        }
        let safe_end = end_view.clamp(1, self.total);
        let width = self.minimap_width.max(1.0);
        let shift = ((dx / width) * self.total as f32).round() as isize;
        let max_start = safe_end.saturating_sub(1) as isize;
        let next_start = (start_view as isize + shift).clamp(0, max_start) as usize;
        let changed = next_start != self.start || safe_end != self.end;
        self.start = next_start;
        self.end = safe_end;
        changed
    }

    /// Resizes the right edge of the minimap brush window, keeping at least 1 step visible.
    pub fn minimap_resize_right_px(&mut self, start_view: usize, end_view: usize, dx: f32) -> bool {
        if self.total <= 1 {
            return false;
        }
        let safe_start = start_view.min(self.total - 1);
        let width = self.minimap_width.max(1.0);
        let shift = ((dx / width) * self.total as f32).round() as isize;
        let min_end = (safe_start + 1) as isize;
        let next_end = (end_view as isize + shift).clamp(min_end, self.total as isize) as usize;
        let changed = safe_start != self.start || next_end != self.end;
        self.start = safe_start;
        self.end = next_end;
        changed
    }

    /// Centers the current brush span around `ratio` (`0.0..=1.0`) along the full session timeline.
    pub fn minimap_jump_to_ratio(&mut self, ratio: f64) -> bool {
        if self.total <= 1 {
            return false;
        }
        let span = self.visible_len().clamp(1, self.total);
        if span >= self.total {
            return false;
        }
        let center = ratio.clamp(0.0, 1.0) * self.total as f64;
        let max_start = (self.total - span) as isize;
        let next_start = (center - span as f64 * 0.5).round() as isize;
        let clamped_start = next_start.clamp(0, max_start) as usize;
        let next_end = clamped_start + span;
        let changed = clamped_start != self.start || next_end != self.end;
        self.start = clamped_start;
        self.end = next_end;
        changed
    }

    pub fn visible_len(&self) -> usize {
        self.end.saturating_sub(self.start)
    }

    pub fn zoom_percent(&self) -> u32 {
        if self.total == 0 {
            return 100;
        }
        let span = self.visible_len().max(1);
        ((self.total as f64 / span as f64) * 100.0).round() as u32
    }

    pub fn clamped_range(&self, len: usize) -> (usize, usize) {
        if len == 0 {
            return (0, 0);
        }
        let start = self.start.min(len - 1);
        let end = self.end.max(start + 1).min(len);
        (start, end)
    }

    /// Zooms the viewport around `anchor_ratio` (`0.0..=1.0` left-to-right across the canvas).
    /// `factor < 1.0` zooms IN (narrower span down to 1 step); `factor > 1.0` zooms OUT (up to `total`).
    pub fn zoom_at(&mut self, factor: f64, anchor_ratio: f64) {
        if self.total <= 1 || !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let ratio = anchor_ratio.clamp(0.0, 1.0);
        let cur_start = self.start.min(self.total - 1);
        let cur_end = self.end.max(cur_start + 1).min(self.total);
        let cur_span = (cur_end - cur_start) as f64;
        let anchor_pos = cur_start as f64 + ratio * cur_span;

        let new_span = (cur_span * factor).round().clamp(1.0, self.total as f64) as usize;
        let mut new_start = (anchor_pos - ratio * new_span as f64).round() as isize;
        let max_start = self.total.saturating_sub(new_span) as isize;
        if new_start < 0 {
            new_start = 0;
        } else if new_start > max_start {
            new_start = max_start;
        }
        self.start = new_start as usize;
        self.end = (self.start + new_span).min(self.total);
    }

    /// Pans the viewport horizontally based on mouse drag delta in pixels.
    /// Dragging right (`dx > 0`) pulls earlier steps into view (shifts window left).
    pub fn pan_by_delta_px(&mut self, start_view: usize, end_view: usize, dx: f32) {
        if self.total <= 1 {
            return;
        }
        let span = end_view.saturating_sub(start_view).clamp(1, self.total);
        if span >= self.total {
            self.start = 0;
            self.end = self.total;
            return;
        }
        let width = self.last_canvas_width.max(1.0);
        let shift_steps = ((-dx / width) * span as f32).round() as isize;
        let max_start = (self.total - span) as isize;
        let next_start = (start_view as isize + shift_steps).clamp(0, max_start) as usize;
        self.start = next_start;
        self.end = next_start + span;
    }

    /// Maps a normalized horizontal cursor ratio (`0.0..=1.0`) to an absolute index in `step_series`.
    pub fn step_index_at_ratio(&self, ratio: f64, len: usize) -> Option<usize> {
        if len == 0 {
            return None;
        }
        let (start, end) = self.clamped_range(len);
        let span = end.saturating_sub(start);
        if span == 0 {
            return None;
        }
        let offset = ((ratio.clamp(0.0, 1.0)) * span as f64).floor() as usize;
        Some((start + offset).min(end - 1))
    }
}

pub struct UsagePageState {
    pub loaded: bool,
    pub loading: bool,
    pub session_loading: bool,
    pub action_busy: bool,
    pub sub_view: UsageSubView,
    pub filters: UsageFilters,
    pub speed_mode: String, // "e2e" | "decode"
    pub dashboard: UsageDashboard,
    pub dashboard_loaded_at: Option<Instant>,
    pub ledger: UsageLedger,
    pub accounts_quiet_refreshing: bool,
    pub(crate) snapshot_delete: crate::usage_snapshot_delete::SnapshotDelete,
    pub last_auto_probe_refresh_ms: Option<u64>,
    pub last_auto_probe_due_ms: Option<u64>,
    pub auto_probe_due_retry_count: u32,
    pub selected_session_id: Option<String>,
    pub session_detail: Option<UsageSessionDetail>,
    pub expanded_turns: BTreeSet<u32>,
    pub highlighted_turn: Option<u32>,
    pub timeline_event_filter: String, // "all" | "account_switched" | "compacted" | "model_switched" | "lifecycle"
    pub annotation_session_id: Option<String>,
    pub annotation_tags: Vec<String>,
    pub annotation_pinned: bool,
    pub annotation_exclude_from_totals: bool,
    pub assign_cascade_subagents: bool,
    pub annotation_cascade_subagents: bool,
    pub annotation_saving: bool,
    pub copied_session_id: Option<String>,
    pub solo_window_modal: Option<UsageSoloWindowModal>,
    pub account_modal: Option<UsageAccountModal>,
    pub bind_conflict_modal: Option<UsageBindConflictModal>,
    pub batch_assign_modal: Option<UsageBatchAssignModal>,
    pub claim_fp_modal: Option<UsageClaimFingerprintModal>,
    pub adjust_attribution_modal: Option<UsageAdjustAttributionModal>,
    pub reset_ledger_modal: Option<UsageResetLedgerModal>,
    pub overlay_enabled: bool,
    pub overlay_slots: Vec<String>,
    pub compact_warn_pct: u8,
    pub ttl_warn_sec: u64,
    pub ttl_override_sec: u64,
    pub quota_probe_interval_min: u64,
    // Progressive disclosure toggles (Option A calm defaults)
    pub overview_filters_open: bool,
    pub overview_expand_context: bool,
    pub overview_expand_cache: bool,
    pub overview_expand_models: bool,
    pub sessions_filters_open: bool,
    pub sessions_range: String,
    pub context_chart_cap_tokens: u64,
    pub sessions_detail_tab: SessionDetailTab,
    pub collapsed_projects: BTreeSet<String>,
    pub expanded_session_trees: BTreeSet<String>,
    pub subagent_roles_by_id: BTreeMap<String, String>,
    pub sessions_tree_scroll: UniformListScrollHandle,
    pub accounts_expand_snapshots: bool,
    pub accounts_expand_capsule: bool,
    pub accounts_expand_maintenance: bool,
    pub selected_calibration_formula: BTreeMap<String, String>,
    // The derived comparison is not one of B11's durable calibration formulas.
    pub(crate) session_only_calibration: BTreeSet<String>,
    // Interactive 3-curve timeline viewport state
    pub curve_viewport: SessionCurveViewport,
    pub curve_session_id: Option<String>,
    pub curve_cache: Option<CachedCurvePrepared>,
    pub viewport_curves_cache: RefCell<Option<crate::usage_chart_cache::CachedViewportCurves>>,
    pub overview_charts_cache: RefCell<crate::usage_chart_cache::CachedOverviewCharts>,
    pub session_tree_cache: RefCell<Option<crate::usage_chart_cache::CachedSessionTree>>,
    pub banner: Option<(SemanticTone, String)>,
    pub last_cli_auth_required: bool,
    pub last_export_path: Option<String>,
}

pub fn empty_usage_ledger() -> UsageLedger {
    UsageLedger {
        active_account_id: String::new(),
        quota_auto_cli: false,
        usd_cny_rate: 7.20,
        pricing_overrides: Vec::new(),
        accounts: Vec::new(),
        unattributed_sessions: 0,
        unattributed_tokens: 0,
        quota_snapshots: Vec::new(),
        detected_fingerprint: None,
        detected_account_id: None,
        unclaimed_fingerprints: Vec::new(),
        solo_claimed_snapshot_ids: Vec::new(),
        solo_windows: Vec::new(),
        auto_probe_status: None,
    }
}

impl Default for UsagePageState {
    fn default() -> Self {
        Self::new()
    }
}

impl UsagePageState {
    pub fn new() -> Self {
        Self {
            loaded: false,
            loading: false,
            session_loading: false,
            action_busy: false,
            sub_view: UsageSubView::Overview,
            filters: UsageFilters::default(),
            speed_mode: "e2e".into(),
            dashboard: UsageDashboard::default(),
            dashboard_loaded_at: None,
            ledger: empty_usage_ledger(),
            accounts_quiet_refreshing: false,
            snapshot_delete: Default::default(),
            last_auto_probe_refresh_ms: None,
            last_auto_probe_due_ms: None,
            auto_probe_due_retry_count: 0,
            selected_session_id: None,
            session_detail: None,
            expanded_turns: BTreeSet::new(),
            highlighted_turn: None,
            timeline_event_filter: "all".into(),
            annotation_session_id: None,
            annotation_tags: Vec::new(),
            annotation_pinned: false,
            annotation_exclude_from_totals: false,
            assign_cascade_subagents: true,
            annotation_cascade_subagents: false,
            annotation_saving: false,
            copied_session_id: None,
            solo_window_modal: None,
            account_modal: None,
            bind_conflict_modal: None,
            batch_assign_modal: None,
            claim_fp_modal: None,
            adjust_attribution_modal: None,
            reset_ledger_modal: None,
            overlay_enabled: true,
            overlay_slots: vec![
                "ctx_pct".into(),
                "cache_pct".into(),
                "tps".into(),
                "ttft".into(),
                "account".into(),
                "family_share".into(),
            ],
            compact_warn_pct: 75,
            ttl_warn_sec: 300,
            ttl_override_sec: 0,
            quota_probe_interval_min: 5,
            overview_filters_open: false,
            overview_expand_context: false,
            overview_expand_cache: false,
            overview_expand_models: false,
            sessions_filters_open: false,
            sessions_range: "all".into(),
            context_chart_cap_tokens: ag_settings::ui_prefs::DEFAULT_CONTEXT_CHART_CAP_TOKENS,
            sessions_detail_tab: SessionDetailTab::Turns,
            collapsed_projects: BTreeSet::new(),
            expanded_session_trees: BTreeSet::new(),
            subagent_roles_by_id: BTreeMap::new(),
            sessions_tree_scroll: UniformListScrollHandle::new(),
            accounts_expand_snapshots: false,
            accounts_expand_capsule: false,
            accounts_expand_maintenance: false,
            selected_calibration_formula: BTreeMap::new(),
            session_only_calibration: BTreeSet::new(),
            curve_viewport: SessionCurveViewport::default(),
            curve_session_id: None,
            curve_cache: None,
            viewport_curves_cache: RefCell::new(None),
            overview_charts_cache: RefCell::new(
                crate::usage_chart_cache::CachedOverviewCharts::default(),
            ),
            session_tree_cache: RefCell::new(None),
            banner: None,
            last_cli_auth_required: false,
            last_export_path: None,
        }
    }

    pub(crate) fn active_range(&self) -> &str {
        if self.sub_view == UsageSubView::Sessions {
            &self.sessions_range
        } else {
            &self.filters.range
        }
    }

    pub(crate) fn query_filters(&self) -> UsageFilters {
        let mut filters = self.filters.clone();
        filters.range = self.active_range().to_string();
        filters
    }

    pub fn is_busy(&self) -> bool {
        self.loading || self.session_loading || self.action_busy || self.annotation_saving
    }

    /// Computes live remaining TTL seconds relative to `now`, decrementing 1s/s from the
    /// dashboard load instant and clamping cleanly at `0`. Preserves `None` (renders "—").
    pub fn effective_ttl_remaining_sec_at(&self, now: Instant) -> Option<u64> {
        let base = self.dashboard.active_context.ttl_remaining_sec?;
        let elapsed = self
            .dashboard_loaded_at
            .map(|loaded| now.saturating_duration_since(loaded).as_secs())
            .unwrap_or(0);
        Some(base.saturating_sub(elapsed))
    }

    pub fn effective_ttl_remaining_sec(&self) -> Option<u64> {
        self.effective_ttl_remaining_sec_at(Instant::now())
    }

    /// Returns `true` when the Accounts & Quota page should trigger a quiet background
    /// `GetUsageLedger` reload after `auto_probe_status.next_due_ms` has elapsed plus a
    /// short grace buffer, throttled to prevent duplicate rapid calls.
    pub fn should_auto_refresh_accounts_ledger(&self, now_ms: u64) -> bool {
        if !self.loaded
            || self.is_busy()
            || self.accounts_quiet_refreshing
            || !self.ledger.quota_auto_cli
            || self.quota_probe_interval_min == 0
        {
            return false;
        }
        let Some(due_ms) = self
            .ledger
            .auto_probe_status
            .as_ref()
            .and_then(|s| s.next_due_ms)
            .filter(|&d| d > 0)
        else {
            return false;
        };
        if now_ms < due_ms.saturating_add(AUTO_PROBE_GRACE_BUFFER_MS) {
            return false;
        }
        if self.last_auto_probe_due_ms == Some(due_ms) {
            if self.auto_probe_due_retry_count >= AUTO_PROBE_MAX_RETRIES_PER_DUE {
                return false;
            }
            if self
                .last_auto_probe_refresh_ms
                .is_some_and(|last| now_ms.saturating_sub(last) < AUTO_PROBE_REFRESH_THROTTLE_MS)
            {
                return false;
            }
        }
        true
    }

    pub fn record_auto_probe_refresh_attempt(&mut self, now_ms: u64) {
        let due_ms = self
            .ledger
            .auto_probe_status
            .as_ref()
            .and_then(|s| s.next_due_ms)
            .filter(|&d| d > 0);
        if self.last_auto_probe_due_ms != due_ms {
            self.last_auto_probe_due_ms = due_ms;
            self.auto_probe_due_retry_count = 1;
        } else {
            self.auto_probe_due_retry_count = self.auto_probe_due_retry_count.saturating_add(1);
        }
        self.last_auto_probe_refresh_ms = Some(now_ms);
    }

    pub fn apply_refreshed_ledger(&mut self, ledger: UsageLedger) {
        let old_stamp = self
            .ledger
            .auto_probe_status
            .as_ref()
            .map(|s| (s.next_due_ms, s.last_success_ms));
        let new_stamp = ledger
            .auto_probe_status
            .as_ref()
            .map(|s| (s.next_due_ms, s.last_success_ms));
        if new_stamp != old_stamp {
            self.last_auto_probe_due_ms = None;
            self.last_auto_probe_refresh_ms = None;
            self.auto_probe_due_retry_count = 0;
        }
        self.dashboard.ledger = Some(ledger.clone());
        self.ledger = ledger;
    }
}

fn mock_iso_date_2026(day_of_year: u32) -> String {
    let month_lengths = [31u32, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut rem = day_of_year.clamp(1, 365) - 1;
    for (month, len) in (1u32..).zip(month_lengths) {
        if rem < len {
            return format!("2026-{month:02}-{:02}", rem + 1);
        }
        rem -= len;
    }
    "2026-12-20".to_string()
}

/// Realistic offline demo/mock builder strictly conforming to Contract §4 JSON.
/// Used exclusively in unit/headless UI tests or explicit mock preview — NEVER over real backend replies.
pub fn sample_mock_dashboard() -> (UsageDashboard, UsageSessionDetail) {
    let active_context = UsageActiveContext {
        session_id: "sess-01-quiet-console".into(),
        model_id: "gemini-2.5-pro".into(),
        model_display: "Gemini 2.5 Pro".into(),
        current_tokens: 198_400,
        effective_limit: 256_000,
        auto_compact_limit: 512_000,
        model_window_limit: 1_000_000,
        limit_source: "calibrated".into(),
        fill_pct: 77.5,
        precision_total: "exact".into(),
        precision_breakdown: "estimated".into(),
        categories: UsageContextCategories {
            system_prompt: 14_200,
            mcp_tools: 18_600,
            skills: 9_400,
            user_messages: 11_800,
            assistant: 22_500,
            thinking: 16_300,
            files: 46_800,
            terminal: 21_400,
            web: 6_200,
            summary: 8_800,
            unexposed_baseline: 22_400,
        },
        tool_output_subsplit: UsageToolOutputSubsplit {
            command: 21_400,
            file_read: 46_800,
            search: 6_200,
            mcp: 8_400,
            other: 2_600,
        },
        top_hogs: vec![
            UsageContextHog {
                label: "读取 gui/src/settings_view.rs".into(),
                detail: "read_file · L1-800".into(),
                tool: "read_file".into(),
                category: "files".into(),
                tokens_est: 24_600,
                turn: 3,
                step_index: 8,
            },
            UsageContextHog {
                label: "运行 cargo test 无头验证输出".into(),
                detail: "run_command · 55 passed".into(),
                tool: "run_command".into(),
                category: "terminal".into(),
                tokens_est: 14_800,
                turn: 2,
                step_index: 5,
            },
            UsageContextHog {
                label: "读取 settings/src/control_hotspot.rs".into(),
                detail: "read_file · L1-420".into(),
                tool: "read_file".into(),
                category: "files".into(),
                tokens_est: 11_200,
                turn: 1,
                step_index: 2,
            },
        ],
        ttl_remaining_sec: Some(218),
        ttl_source: "learned".into(),
        compact_roi: UsageCompactionRoi {
            events_count: 1,
            avg_freed_pct: 61.4,
            growth_per_turn: 14_500.0,
            est_turns_left: Some(4),
            recommend_compact: true,
        },
    };

    let snap_solo_gemini_5h = UsageQuotaSnapshot {
        id: "q-1797730000000-1".into(),
        account_id: "pro-solo".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 74.0,
        reset_time_iso: Some("2026-12-20T06:00:00Z".into()),
        recorded_at_ms: 1_797_730_000_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    };
    let snap_solo_3p_5h = UsageQuotaSnapshot {
        id: "q-1797730000000-1b".into(),
        account_id: "pro-solo".into(),
        bucket: "3p".into(),
        window: "5h".into(),
        remaining_pct: 88.0,
        reset_time_iso: Some("2026-12-20T06:00:00Z".into()),
        recorded_at_ms: 1_797_730_000_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    };
    let snap_family_gemini_5h = UsageQuotaSnapshot {
        id: "q-1797730800000-2".into(),
        account_id: "ultra-family".into(),
        bucket: "gemini".into(),
        window: "5h".into(),
        remaining_pct: 68.0,
        reset_time_iso: Some("2026-12-20T07:00:00Z".into()),
        recorded_at_ms: 1_797_730_800_000,
        source: "cli".into(),
        last_seen_at_ms: Some(1_797_730_800_000),
    };
    let snap_family_gemini_weekly = UsageQuotaSnapshot {
        id: "q-1797730800000-2w".into(),
        account_id: "ultra-family".into(),
        bucket: "gemini".into(),
        window: "weekly".into(),
        remaining_pct: 81.5,
        reset_time_iso: Some("2026-12-25T00:00:00Z".into()),
        recorded_at_ms: 1_797_730_800_000,
        source: "cli".into(),
        last_seen_at_ms: Some(1_797_730_800_000),
    };
    let snap_family_3p_5h = UsageQuotaSnapshot {
        id: "q-1797730800000-3".into(),
        account_id: "ultra-family".into(),
        bucket: "3p".into(),
        window: "5h".into(),
        remaining_pct: 54.0,
        reset_time_iso: Some("2026-12-20T07:00:00Z".into()),
        recorded_at_ms: 1_797_730_800_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    };
    let snap_family_3p_weekly = UsageQuotaSnapshot {
        id: "q-1797730800000-3w".into(),
        account_id: "ultra-family".into(),
        bucket: "3p".into(),
        window: "weekly".into(),
        remaining_pct: 72.0,
        reset_time_iso: Some("2026-12-25T00:00:00Z".into()),
        recorded_at_ms: 1_797_730_800_000,
        source: "cli".into(),
        last_seen_at_ms: None,
    };

    let family_share_5h = UsageFamilyShare {
        window: "5h".into(),
        pool_used_delta_pct: 49.5,
        my_est_pct: 31.8,
        others_est_pct: 17.7,
        budget_pct: 33.3,
        level: "warn".into(),
        precision: "estimated".into(),
        formula_id: "solo_window_calibrated".into(),
        truncated_by_pool_cap: false,
    };
    let family_share_weekly = UsageFamilyShare {
        window: "weekly".into(),
        pool_used_delta_pct: 32.0,
        my_est_pct: 18.5,
        others_est_pct: 13.5,
        budget_pct: 33.3,
        level: "ok".into(),
        precision: "estimated".into(),
        formula_id: "solo_window_calibrated".into(),
        truncated_by_pool_cap: false,
    };

    let family_share_models = vec![
        UsageCalibrationEstimate {
            formula_id: "builtin_default".into(),
            label: "内置默认池容".into(),
            window: "5h".into(),
            bucket: "gemini".into(),
            pool_capacity_usd_est: 100.0,
            sample_count: 0,
            contamination_warning: false,
            pool_used_delta_pct: 49.5,
            my_est_pct: 31.8,
            others_est_pct: 17.7,
            budget_pct: 33.3,
            level: "warn".into(),
            precision: "estimated".into(),
            effective_delta_pool_pct: 49.5,
            uncertainty_pct_est: 0.0,
            snr_level: "reference".into(),
            r_squared: None,
            truncated_by_pool_cap: false,
            calibration_method: "builtin_default".into(),
        },
        UsageCalibrationEstimate {
            formula_id: "builtin_default".into(),
            label: "内置默认池容".into(),
            window: "weekly".into(),
            bucket: "gemini".into(),
            pool_capacity_usd_est: 400.0,
            sample_count: 0,
            contamination_warning: false,
            pool_used_delta_pct: 19.2,
            my_est_pct: 19.2,
            others_est_pct: 0.0,
            budget_pct: 33.3,
            level: "warn".into(),
            precision: "estimated".into(),
            effective_delta_pool_pct: 19.2,
            uncertainty_pct_est: 0.0,
            snr_level: "reference".into(),
            r_squared: None,
            truncated_by_pool_cap: true,
            calibration_method: "builtin_default".into(),
        },
        UsageCalibrationEstimate {
            formula_id: "solo_window_calibrated".into(),
            label: "本号独用窗口标定".into(),
            window: "5h".into(),
            bucket: "gemini".into(),
            pool_capacity_usd_est: 196.5,
            sample_count: 4,
            contamination_warning: true,
            pool_used_delta_pct: 49.5,
            my_est_pct: 35.9,
            others_est_pct: 13.6,
            budget_pct: 33.3,
            level: "over".into(),
            precision: "estimated".into(),
            effective_delta_pool_pct: 14.2,
            uncertainty_pct_est: 7.0,
            snr_level: "high".into(),
            r_squared: Some(0.984),
            truncated_by_pool_cap: false,
            calibration_method: "wls_linear".into(),
        },
        UsageCalibrationEstimate {
            formula_id: "solo_window_calibrated".into(),
            label: "本号独用窗口标定".into(),
            window: "weekly".into(),
            bucket: "gemini".into(),
            pool_capacity_usd_est: 812.0,
            sample_count: 3,
            contamination_warning: false,
            pool_used_delta_pct: 32.0,
            my_est_pct: 20.3,
            others_est_pct: 11.7,
            budget_pct: 33.3,
            level: "ok".into(),
            precision: "estimated".into(),
            effective_delta_pool_pct: 18.5,
            uncertainty_pct_est: 5.4,
            snr_level: "high".into(),
            r_squared: Some(0.972),
            truncated_by_pool_cap: false,
            calibration_method: "wls_linear".into(),
        },
    ];

    let ledger = UsageLedger {
        active_account_id: "ultra-family".into(),
        quota_auto_cli: false,
        usd_cny_rate: 7.20,
        pricing_overrides: Vec::new(),
        accounts: vec![
            UsageAccountSummary {
                id: "ultra-family".into(),
                label: "Ultra 家庭共享组".into(),
                tier: "ultra".into(),
                is_family_pool: true,
                share_budget_pct: 33.3,
                auto_match_fingerprint: "9f4a21c8e7b03d12".into(),
                attributed_tokens_total: 2_840_000,
                attributed_cost_usd_est: 6.42,
                latest_quota_5h: Some(snap_family_gemini_5h.clone()),
                latest_quota_weekly: Some(snap_family_gemini_weekly.clone()),
                family_share: Some(family_share_5h.clone()),
                latest_quota_gemini_5h: Some(snap_family_gemini_5h.clone()),
                latest_quota_gemini_weekly: Some(snap_family_gemini_weekly.clone()),
                latest_quota_3p_5h: Some(snap_family_3p_5h.clone()),
                latest_quota_3p_weekly: Some(snap_family_3p_weekly.clone()),
                family_share_5h: Some(family_share_5h),
                family_share_weekly: Some(family_share_weekly),
                family_share_5h_bucket: Some("gemini".into()),
                family_share_weekly_bucket: Some("gemini".into()),
                family_share_models,
                manual_weekly_pool_usd: None,
                effective_manual_weekly_pool_usd: 2400.0,
                is_currently_solo: false,
                active_solo_window_id: None,
                solo_anomalies: Vec::new(),
            },
            UsageAccountSummary {
                id: "pro-solo".into(),
                label: "Pro 独立研发".into(),
                tier: "pro".into(),
                is_family_pool: false,
                share_budget_pct: 100.0,
                auto_match_fingerprint: String::new(),
                attributed_tokens_total: 1_120_000,
                attributed_cost_usd_est: 2.38,
                latest_quota_5h: Some(snap_solo_gemini_5h.clone()),
                latest_quota_weekly: None,
                family_share: None,
                latest_quota_gemini_5h: Some(snap_solo_gemini_5h.clone()),
                latest_quota_gemini_weekly: None,
                latest_quota_3p_5h: Some(snap_solo_3p_5h.clone()),
                latest_quota_3p_weekly: None,
                family_share_5h: None,
                family_share_weekly: None,
                family_share_5h_bucket: None,
                family_share_weekly_bucket: None,
                family_share_models: Vec::new(),
                manual_weekly_pool_usd: None,
                effective_manual_weekly_pool_usd: 400.0,
                is_currently_solo: false,
                active_solo_window_id: None,
                solo_anomalies: Vec::new(),
            },
        ],
        unattributed_sessions: 1,
        unattributed_tokens: 380_000,
        quota_snapshots: vec![
            snap_family_gemini_5h.clone(),
            snap_family_gemini_weekly,
            snap_family_3p_5h,
            snap_family_3p_weekly,
            snap_solo_gemini_5h,
            snap_solo_3p_5h,
        ],
        detected_fingerprint: Some("9f4a21c8e7b03d12".into()),
        detected_account_id: Some("ultra-family".into()),
        unclaimed_fingerprints: vec![UnclaimedFingerprint {
            fp_hash: "c3e91a04b2f8d711".into(),
            short_code: "c3e91a04".into(),
            draft_id: "draft:c3e91a04".into(),
            steps_count: 14,
            total_tokens: 428_000,
            first_seen_ms: 1_797_710_000_000,
            last_seen_ms: 1_797_730_500_000,
        }],
        solo_claimed_snapshot_ids: vec![snap_family_gemini_5h.id],
        solo_windows: vec![UsageSoloWindow {
            id: "sw-1797720000000-1".into(),
            account_id: "ultra-family".into(),
            start_ms: 1_797_700_000_000,
            start_mode: "exact".into(),
            end_ms: Some(1_797_718_000_000),
            note: "凌晨独享标定".into(),
            created_at_ms: 1_797_720_000_000,
        }],
        auto_probe_status: Some(UsageAutoProbeStatus {
            last_attempt_ms: 1_797_730_800_000,
            last_success_ms: Some(1_797_730_800_000),
            next_due_ms: Some(1_797_731_100_000),
            last_result: "ok".into(),
            last_error_code: None,
            consecutive_failures: 0,
            interval_min: 5,
        }),
    };

    let mut congestion_radar = Vec::with_capacity(24);
    for hour in 0u8..24 {
        let (ttft, tps, samples, level) = match hour {
            2..=6 => (None, None, 0, "normal"),
            14..=16 => (Some(2_480.0), Some(31.4), 19, "congested"),
            10..=13 | 17..=20 => (Some(1_340.0), Some(48.2), 14, "elevated"),
            _ => (Some(820.0), Some(64.5), 9, "normal"),
        };
        congestion_radar.push(UsageCongestionCell {
            hour,
            model_id: "gemini-2.5-pro".into(),
            ttft_p50_ms: ttft,
            tps_e2e: tps,
            samples,
            level: level.into(),
        });
    }

    let mut heatmap_52w = Vec::with_capacity(354);
    for day in 1u32..=354 {
        let level = ((day * 7 + 3) % 5) as u8;
        let requests = if level == 0 { 0 } else { (level as u64) * 9 };
        let total_tokens = requests * 18_500;
        heatmap_52w.push(UsageHeatmapDay {
            date: mock_iso_date_2026(day),
            total_tokens,
            requests,
            level,
        });
    }

    let sess01_segments = vec![
        AccountSegment {
            segment_index: 0,
            account_id: "unattributed".into(),
            account_label: "未归属".into(),
            fp_short: None,
            start_step_idx: 1,
            end_step_idx: 120,
            start_ts_ms: 1_797_720_000_000,
            end_ts_ms: 1_797_723_570_000,
            steps_count: 120,
            total_tokens: 760_000,
            cost_usd_est: 1.62,
        },
        AccountSegment {
            segment_index: 1,
            account_id: "ultra-family".into(),
            account_label: "Ultra 家庭共享组".into(),
            fp_short: Some("9f4a21c8".into()),
            start_step_idx: 121,
            end_step_idx: 270,
            start_ts_ms: 1_797_723_600_000,
            end_ts_ms: 1_797_728_070_000,
            steps_count: 150,
            total_tokens: 1_200_000,
            cost_usd_est: 2.76,
        },
        AccountSegment {
            segment_index: 2,
            account_id: "pro-solo".into(),
            account_label: "Pro 独立研发".into(),
            fp_short: Some("4d2e8910".into()),
            start_step_idx: 271,
            end_step_idx: 360,
            start_ts_ms: 1_797_728_100_000,
            end_ts_ms: 1_797_730_900_000,
            steps_count: 90,
            total_tokens: 880_000,
            cost_usd_est: 2.04,
        },
    ];
    let sess01_annotation = SessionAnnotation {
        tags: vec!["重构".into(), "热点排查".into()],
        note: "已完成 v0.7 热点网关验真与第五页用量统计主流程联调。".into(),
        pinned: true,
        exclude_from_totals: false,
        updated_at_ms: 1_797_730_950_000,
    };

    let dashboard = UsageDashboard {
        schema_version: 2,
        generated_at_ms: 1_797_731_000_000,
        index_stale: false,
        speed_mode: "e2e".into(),
        filters: UsageFilters::default(),
        kpis: UsageKpis {
            precision_tokens: "exact".into(),
            precision_cost: "estimated".into(),
            sessions_count: 3,
            requests_count: 84,
            fresh_input_tokens: 412_000,
            cache_write_tokens: 168_000,
            cache_read_tokens: 3_420_000,
            visible_output_tokens: 214_000,
            thinking_tokens: 126_000,
            billed_output_tokens: 340_000,
            total_tokens: 4_340_000,
            cache_hit_rate: 85.5,
            cache_saved_tokens: 3_078_000,
            ttft_latest_ms: Some(890.0),
            ttft_p50_ms: Some(960.0),
            ttft_p95_ms: Some(2_340.0),
            latency_p50_ms: Some(4_620.0),
            tps_e2e_weighted: Some(54.8),
            tps_decode_weighted: Some(72.6),
            recent_15m_tps_e2e: Some(58.2),
            recent_15m_tps_decode: Some(76.4),
            recent_15m_samples: 12,
            recent_fallback_used: false,
            cost_usd_est: 9.64,
            cost_cny_est: 69.41,
            cache_saved_usd_est: 18.45,
            cache_wasted_tokens_est: 48_200,
            filtered_speed_samples: 5,
        },
        active_context: active_context.clone(),
        cache_diagnostics: UsageCacheDiagnostics {
            ttl_expired: 2,
            likely_ttl_expired: 1,
            evicted: 0,
            prefix_mutated: 1,
            unknown: 0,
            wasted_tokens_est: 48_200,
            survival_curve: vec![
                UsageSurvivalBin {
                    bin: "0-1m".into(),
                    hit_rate: 97.5,
                    samples: 34,
                },
                UsageSurvivalBin {
                    bin: "1-3m".into(),
                    hit_rate: 94.0,
                    samples: 22,
                },
                UsageSurvivalBin {
                    bin: "3-5m".into(),
                    hit_rate: 81.2,
                    samples: 14,
                },
                UsageSurvivalBin {
                    bin: "5-10m".into(),
                    hit_rate: 38.5,
                    samples: 8,
                },
                UsageSurvivalBin {
                    bin: "10-30m".into(),
                    hit_rate: 12.0,
                    samples: 4,
                },
            ],
        },
        models: vec![
            UsageModelRow {
                model_id: "gemini-2.5-pro".into(),
                model_display: "Gemini 2.5 Pro".into(),
                requests: 62,
                total_tokens: 3_480_000,
                cache_hit_rate: 87.2,
                ttft_p50_ms: Some(920.0),
                ttft_p95_ms: Some(2_180.0),
                tps_e2e: Some(57.4),
                tps_decode: Some(74.8),
                cost_usd_est: 6.92,
                efforts_breakdown: vec![
                    UsageEffortBreakdown {
                        effort: "High".into(),
                        requests: 44,
                        total_tokens: 2_640_000,
                    },
                    UsageEffortBreakdown {
                        effort: "Medium".into(),
                        requests: 18,
                        total_tokens: 840_000,
                    },
                ],
            },
            UsageModelRow {
                model_id: "claude-sonnet-4".into(),
                model_display: "Claude Sonnet 4".into(),
                requests: 22,
                total_tokens: 860_000,
                cache_hit_rate: 78.6,
                ttft_p50_ms: Some(1_180.0),
                ttft_p95_ms: Some(2_760.0),
                tps_e2e: Some(46.2),
                tps_decode: None,
                cost_usd_est: 2.72,
                efforts_breakdown: vec![UsageEffortBreakdown {
                    effort: "XHigh".into(),
                    requests: 22,
                    total_tokens: 860_000,
                }],
            },
        ],
        series: vec![
            UsageSeriesBucket {
                bucket_ts_ms: 1_797_212_400_000,
                label: "12-14".into(),
                total_tokens: 480_000,
                fresh_input: 52_000,
                cache_read: 372_000,
                output: 36_000,
                thinking: 20_000,
                ttft_p50_ms: Some(910.0),
                tps_e2e: Some(56.0),
                tps_decode: Some(73.1),
                requests: 10,
            },
            UsageSeriesBucket {
                bucket_ts_ms: 1_797_298_800_000,
                label: "12-15".into(),
                total_tokens: 610_000,
                fresh_input: 64_000,
                cache_read: 478_000,
                output: 44_000,
                thinking: 24_000,
                ttft_p50_ms: Some(980.0),
                tps_e2e: Some(53.4),
                tps_decode: Some(70.8),
                requests: 12,
            },
            UsageSeriesBucket {
                bucket_ts_ms: 1_797_385_200_000,
                label: "12-16".into(),
                total_tokens: 540_000,
                fresh_input: 58_000,
                cache_read: 420_000,
                output: 40_000,
                thinking: 22_000,
                ttft_p50_ms: Some(880.0),
                tps_e2e: Some(58.9),
                tps_decode: Some(75.5),
                requests: 11,
            },
            UsageSeriesBucket {
                bucket_ts_ms: 1_797_471_600_000,
                label: "12-17".into(),
                total_tokens: 720_000,
                fresh_input: 76_000,
                cache_read: 562_000,
                output: 52_000,
                thinking: 30_000,
                ttft_p50_ms: Some(1_120.0),
                tps_e2e: Some(49.8),
                tps_decode: Some(68.2),
                requests: 15,
            },
            UsageSeriesBucket {
                bucket_ts_ms: 1_797_558_000_000,
                label: "12-18".into(),
                total_tokens: 650_000,
                fresh_input: 68_000,
                cache_read: 510_000,
                output: 46_000,
                thinking: 26_000,
                ttft_p50_ms: Some(950.0),
                tps_e2e: Some(55.2),
                tps_decode: Some(72.4),
                requests: 13,
            },
            UsageSeriesBucket {
                bucket_ts_ms: 1_797_644_400_000,
                label: "12-19".into(),
                total_tokens: 590_000,
                fresh_input: 60_000,
                cache_read: 464_000,
                output: 42_000,
                thinking: 24_000,
                ttft_p50_ms: Some(930.0),
                tps_e2e: Some(56.7),
                tps_decode: Some(74.0),
                requests: 11,
            },
            UsageSeriesBucket {
                bucket_ts_ms: 1_797_730_800_000,
                label: "12-20".into(),
                total_tokens: 750_000,
                fresh_input: 82_000,
                cache_read: 582_000,
                output: 54_000,
                thinking: 32_000,
                ttft_p50_ms: Some(890.0),
                tps_e2e: Some(58.2),
                tps_decode: Some(76.4),
                requests: 12,
            },
        ],
        congestion_radar,
        heatmap_52w,
        sessions: vec![
            UsageSessionSummary {
                session_id: "sess-01-quiet-console".into(),
                title: "原生用量统计与热点网关重置实施".into(),
                workspace: "antigravity".into(),
                project_id: "proj-antigravity".into(),
                project_label: "antigravity".into(),
                short_code: "sess01qc".into(),
                lifecycle_state: "active".into(),
                source_present: true,
                account_id: "ultra-family".into(),
                account_ids: vec!["ultra-family".into(), "pro-solo".into()],
                account_segments: sess01_segments.clone(),
                annotation: sess01_annotation.clone(),
                model_display: "Gemini 2.5 Pro".into(),
                parent_session_id: None,
                subagent_count: 2,
                disk_bytes: 1_482_240,
                last_modified_ms: 1_797_730_950_000,
                turns_count: 3,
                total_tokens: 2_840_000,
                cache_hit_rate: 88.4,
                avg_ttft_ms: Some(910.0),
                tps_e2e: Some(57.8),
                tps_decode: Some(75.2),
                current_context: 198_400,
                cost_usd_est: 6.42,
                rollup_total_tokens: 3_520_000,
                rollup_cost_usd_est: 7.96,
                is_fork_deduped: false,
                distinct_model_count: 2,
                models_used: vec![
                    UsageSessionModelUsed {
                        model_id: "gemini-2.5-pro".into(),
                        model_display: "Gemini 2.5 Pro".into(),
                        steps_count: 270,
                        total_tokens: 2_215_000,
                        cost_usd_est: 4.98,
                        share_pct: 78.0,
                        efforts: vec!["High".into()],
                    },
                    UsageSessionModelUsed {
                        model_id: "claude-sonnet-4".into(),
                        model_display: "Claude Sonnet 4".into(),
                        steps_count: 90,
                        total_tokens: 625_000,
                        cost_usd_est: 1.44,
                        share_pct: 22.0,
                        efforts: vec!["Medium".into()],
                    },
                ],
                is_orchestrator: false,
                orchestrator_roles: None,
            },
            UsageSessionSummary {
                session_id: "sess-02-hotspot-icssvc".into(),
                title: "受控移动热点 icssvc 网关状态排查".into(),
                workspace: "antigravity".into(),
                project_id: "proj-antigravity".into(),
                project_label: "antigravity".into(),
                short_code: "sess02hs".into(),
                lifecycle_state: "archived_by_host".into(),
                source_present: true,
                account_id: "pro-solo".into(),
                account_ids: vec!["pro-solo".into()],
                account_segments: Vec::new(),
                annotation: SessionAnnotation {
                    tags: vec!["热点排查".into()],
                    note: String::new(),
                    pinned: false,
                    exclude_from_totals: false,
                    updated_at_ms: 1_797_644_000_000,
                },
                model_display: "Claude Sonnet 4".into(),
                parent_session_id: None,
                subagent_count: 0,
                disk_bytes: 642_048,
                last_modified_ms: 1_797_644_000_000,
                turns_count: 5,
                total_tokens: 1_120_000,
                cache_hit_rate: 80.2,
                avg_ttft_ms: Some(1_140.0),
                tps_e2e: Some(46.8),
                tps_decode: None,
                current_context: 112_000,
                cost_usd_est: 2.38,
                rollup_total_tokens: 1_120_000,
                rollup_cost_usd_est: 2.38,
                is_fork_deduped: false,
                distinct_model_count: 1,
                models_used: Vec::new(),
                is_orchestrator: false,
                orchestrator_roles: None,
            },
            UsageSessionSummary {
                session_id: "sess-03-legacy-audit".into(),
                title: "历史离线配置结构审查".into(),
                workspace: "infra-tools".into(),
                project_id: "proj-infra".into(),
                project_label: "infra-tools".into(),
                short_code: "sess03la".into(),
                lifecycle_state: "deleted_by_host".into(),
                source_present: false,
                account_id: "unattributed".into(),
                account_ids: vec!["unattributed".into()],
                account_segments: Vec::new(),
                annotation: SessionAnnotation {
                    tags: vec!["审查".into()],
                    note: "源库已清理，仅在本地账本保留统计".into(),
                    pinned: false,
                    exclude_from_totals: true,
                    updated_at_ms: 1_797_470_000_000,
                },
                model_display: "Gemini 2.5 Pro".into(),
                parent_session_id: None,
                subagent_count: 0,
                disk_bytes: 218_112,
                last_modified_ms: 1_797_470_000_000,
                turns_count: 2,
                total_tokens: 380_000,
                cache_hit_rate: 76.0,
                avg_ttft_ms: None,
                tps_e2e: None,
                tps_decode: None,
                current_context: 64_000,
                cost_usd_est: 0.84,
                rollup_total_tokens: 380_000,
                rollup_cost_usd_est: 0.84,
                is_fork_deduped: true,
                distinct_model_count: 1,
                models_used: Vec::new(),
                is_orchestrator: false,
                orchestrator_roles: None,
            },
        ],
        available_models: vec!["gemini-2.5-pro".into(), "claude-sonnet-4".into()],
        available_workspaces: vec!["antigravity".into(), "infra-tools".into()],
        available_tags: vec!["重构".into(), "热点排查".into(), "审查".into()],
        available_projects: vec![
            UsageProjectOption {
                project_id: "proj-antigravity".into(),
                label: "antigravity".into(),
            },
            UsageProjectOption {
                project_id: "proj-infra".into(),
                label: "infra-tools".into(),
            },
        ],
        ledger: Some(ledger),
    };

    let detail = UsageSessionDetail {
        session_id: "sess-01-quiet-console".into(),
        title: "原生用量统计与热点网关重置实施".into(),
        workspace: "antigravity".into(),
        project_id: "proj-antigravity".into(),
        project_label: "antigravity".into(),
        short_code: "sess01qc".into(),
        lifecycle_state: "active".into(),
        source_present: true,
        account_id: "ultra-family".into(),
        account_segments: sess01_segments,
        annotation: sess01_annotation,
        lifecycle_events: vec![
            LifecycleEvent {
                event_type: "created".into(),
                step_idx: Some(1),
                ts_ms: 1_797_728_400_000,
                event_key: "created:1".into(),
                summary: "创建主对话，初始归属 Ultra 家庭共享组".into(),
                detail: "自动指纹匹配 9f4a21c8".into(),
                from_value: None,
                to_value: Some("ultra-family".into()),
                account_id: Some("ultra-family".into()),
                tokens: Some(59_200),
            },
            LifecycleEvent {
                event_type: "compacted".into(),
                step_idx: Some(4),
                ts_ms: 1_797_729_200_000,
                event_key: "compacted:4".into(),
                summary: "触发上下文压缩，释放 61.4%（248.0K → 95.7K）".into(),
                detail: "摘要占用 8.8K · 预计恢复 3 回合空间".into(),
                from_value: Some("248.0K".into()),
                to_value: Some("95.7K".into()),
                account_id: Some("ultra-family".into()),
                tokens: Some(152_300),
            },
            LifecycleEvent {
                event_type: "account_switched".into(),
                step_idx: Some(6),
                ts_ms: 1_797_730_550_000,
                event_key: "account_switched:6".into(),
                summary: "中途切换记账账号：Ultra 家庭共享组 → Pro 独立研发".into(),
                detail: "第 6–8 步独立拆账至 Pro 独立研发".into(),
                from_value: Some("ultra-family".into()),
                to_value: Some("pro-solo".into()),
                account_id: Some("pro-solo".into()),
                tokens: Some(880_000),
            },
            LifecycleEvent {
                event_type: "model_switched".into(),
                step_idx: Some(7),
                ts_ms: 1_797_730_700_000,
                event_key: "model_switched:7".into(),
                summary: "切换对话模型：Gemini 2.5 Pro → Claude Sonnet 4".into(),
                detail: "执行代码静态审计子步骤".into(),
                from_value: Some("Gemini 2.5 Pro".into()),
                to_value: Some("Claude Sonnet 4".into()),
                account_id: Some("pro-solo".into()),
                tokens: None,
            },
        ],
        step_series: build_mock_long_step_series(),
        model_display: "Gemini 2.5 Pro".into(),
        parent_session_id: None,
        subagent_count: 2,
        turns_count: 3,
        total_tokens: 2_840_000,
        cache_hit_rate: 88.4,
        avg_ttft_ms: Some(910.0),
        tps_e2e: Some(57.8),
        tps_decode: Some(75.2),
        current_context: 198_400,
        cost_usd_est: 6.42,
        rollup_total_tokens: 3_520_000,
        rollup_cost_usd_est: 7.96,
        context_breakdown: Some(active_context),
        compactions: vec![UsageCompactionEvent {
            step_index: 4,
            ts_ms: 1_797_729_200_000,
            before_tokens: 248_000,
            after_tokens: 95_700,
            freed_tokens: 152_300,
            freed_pct: 61.4,
            summary_tokens: 8_800,
            recovery_turns: 3,
        }],
        subagents: vec![
            UsageSubagentRow {
                session_id: "sub-01-backend-audit".into(),
                role: "Backend Contract Verifier".into(),
                model_display: "Gemini 2.5 Pro".into(),
                total_tokens: 412_000,
                turns_count: 1,
            },
            UsageSubagentRow {
                session_id: "sub-02-uia-inspector".into(),
                role: "UIA Accessibility Reviewer".into(),
                model_display: "Gemini 2.5 Pro".into(),
                total_tokens: 268_000,
                turns_count: 1,
            },
        ],
        turns: vec![
            UsageTurnRow {
                turn_number: 1,
                prompt_title: "梳理控制契约与热点网关检查边界".into(),
                ts_ms: 1_797_728_400_000,
                steps: vec![
                    UsageStepRow {
                        step_index: 1,
                        ts_ms: 1_797_728_410_000,
                        model_id: "gemini-2.5-pro".into(),
                        model_display: "Gemini 2.5 Pro".into(),
                        fresh_input: Some(28_400),
                        cache_write: Some(28_400),
                        cache_read: Some(0),
                        visible_output: Some(1_420),
                        thinking: Some(980),
                        billed_output: Some(2_400),
                        total_tokens: Some(59_200),
                        context_tokens: Some(56_800),
                        delta_context: Some(56_800),
                        ttft_ms: Some(1_120.0),
                        decode_ms: Some(3_400.0),
                        latency_ms: Some(4_520.0),
                        tps_e2e: Some(53.1),
                        tps_decode: None,
                        speed_regime_used: "e2e".into(),
                        filter_reason: Some("short_thinking_buffer".into()),
                        cache_event: Some("cold_write".into()),
                        cache_cause_label: Some("首次建立缓存前缀".into()),
                        wasted_tokens_est: None,
                        account_id: "ultra-family".into(),
                        fp_short: Some("9f4a21c8".into()),
                    },
                    UsageStepRow {
                        step_index: 2,
                        ts_ms: 1_797_728_480_000,
                        model_id: "gemini-2.5-pro".into(),
                        model_display: "Gemini 2.5 Pro".into(),
                        fresh_input: Some(11_200),
                        cache_write: Some(11_200),
                        cache_read: Some(56_800),
                        visible_output: Some(2_100),
                        thinking: Some(1_500),
                        billed_output: Some(3_600),
                        total_tokens: Some(82_800),
                        context_tokens: Some(68_000),
                        delta_context: Some(11_200),
                        ttft_ms: Some(840.0),
                        decode_ms: Some(4_800.0),
                        latency_ms: Some(5_640.0),
                        tps_e2e: Some(63.8),
                        tps_decode: Some(75.0),
                        speed_regime_used: "decode".into(),
                        filter_reason: None,
                        cache_event: Some("hit".into()),
                        cache_cause_label: None,
                        wasted_tokens_est: None,
                        account_id: "ultra-family".into(),
                        fp_short: Some("9f4a21c8".into()),
                    },
                ],
            },
            UsageTurnRow {
                turn_number: 2,
                prompt_title: "执行回归测试并压缩早期会话历史".into(),
                ts_ms: 1_797_729_100_000,
                steps: vec![UsageStepRow {
                    step_index: 5,
                    ts_ms: 1_797_729_260_000,
                    model_id: "gemini-2.5-pro".into(),
                    model_display: "Gemini 2.5 Pro".into(),
                    fresh_input: Some(14_800),
                    cache_write: Some(14_800),
                    cache_read: Some(95_700),
                    visible_output: Some(2_640),
                    thinking: Some(1_860),
                    billed_output: Some(4_500),
                    total_tokens: Some(129_800),
                    context_tokens: Some(110_500),
                    delta_context: Some(14_800),
                    ttft_ms: Some(910.0),
                    decode_ms: Some(5_900.0),
                    latency_ms: Some(6_810.0),
                    tps_e2e: Some(66.1),
                    tps_decode: Some(76.3),
                    speed_regime_used: "decode".into(),
                    filter_reason: None,
                    cache_event: Some("hit".into()),
                    cache_cause_label: None,
                    wasted_tokens_est: None,
                    account_id: "ultra-family".into(),
                    fp_short: Some("9f4a21c8".into()),
                }],
            },
            UsageTurnRow {
                turn_number: 3,
                prompt_title: "接入第五页导航、KPI 条带与无障碍语义".into(),
                ts_ms: 1_797_730_600_000,
                steps: vec![UsageStepRow {
                    step_index: 8,
                    ts_ms: 1_797_730_900_000,
                    model_id: "gemini-2.5-pro".into(),
                    model_display: "Gemini 2.5 Pro".into(),
                    fresh_input: Some(24_600),
                    cache_write: None,
                    cache_read: Some(173_800),
                    visible_output: Some(3_120),
                    thinking: Some(2_080),
                    billed_output: Some(5_200),
                    total_tokens: Some(203_600),
                    context_tokens: Some(198_400),
                    delta_context: Some(24_600),
                    ttft_ms: Some(890.0),
                    decode_ms: Some(6_800.0),
                    latency_ms: Some(7_690.0),
                    tps_e2e: Some(67.6),
                    tps_decode: Some(76.5),
                    speed_regime_used: "decode".into(),
                    filter_reason: None,
                    cache_event: Some("ttl_miss".into()),
                    cache_cause_label: Some("距上步间隔超过 5 分钟 TTL".into()),
                    wasted_tokens_est: Some(24_600),
                    account_id: "pro-solo".into(),
                    fp_short: Some("4d2e8910".into()),
                }],
            },
        ],
        distinct_model_count: 2,
        models_used: vec![
            UsageSessionModelUsed {
                model_id: "gemini-2.5-pro".into(),
                model_display: "Gemini 2.5 Pro".into(),
                steps_count: 270,
                total_tokens: 2_215_000,
                cost_usd_est: 4.98,
                share_pct: 78.0,
                efforts: vec!["High".into()],
            },
            UsageSessionModelUsed {
                model_id: "claude-sonnet-4".into(),
                model_display: "Claude Sonnet 4".into(),
                steps_count: 90,
                total_tokens: 625_000,
                cost_usd_est: 1.44,
                share_pct: 22.0,
                efforts: vec!["Medium".into()],
            },
        ],
        is_orchestrator: false,
        orchestrator_roles: None,
    };

    (dashboard, detail)
}

/// Generates a deterministic 360-step multi-account session time series covering 3 account
/// segments (`unattributed` 1..=120, `ultra-family` 121..=270, `pro-solo` 271..=360),
/// 2 compactions, and 4 cache-bust valleys for interactive zoom/pan & min-bucket testing.
pub fn build_mock_long_step_series() -> Vec<StepSeriesPoint> {
    let mut series = Vec::with_capacity(360);
    let base_ts = 1_797_720_000_000_i64;
    let mut ctx = 42_000_u64;

    for i in 1..=360_i64 {
        let account_id = if i <= 120 {
            "unattributed"
        } else if i <= 270 {
            "ultra-family"
        } else {
            "pro-solo"
        };
        let model_display = if (195..=240).contains(&i) {
            "Claude Sonnet 4"
        } else {
            "Gemini 2.5 Pro"
        };
        let compacted = matches!(i, 96 | 228);
        let cache_bust = matches!(i, 58 | 173 | 271 | 318);
        if compacted {
            ctx = 78_000 + (i as u64 % 17) * 500;
        } else {
            let growth = 1_450 + ((i * 37) % 1_200) as u64;
            ctx = (ctx + growth).min(248_000);
        }
        let cache_hit = if i == 1 {
            0.0
        } else if cache_bust {
            28.0 + ((i * 11) % 24) as f64
        } else if compacted {
            63.5
        } else if matches!(i, 59 | 174 | 272 | 319) {
            58.0
        } else {
            81.0 + ((i * 13) % 16) as f64 + ((i % 5) as f64) * 0.4
        };
        let wave = ((i as f64) * 0.14).sin();
        let ttft_ms = 760.0
            + (ctx as f64 / 248_000.0) * 580.0
            + if cache_bust { 820.0 } else { 0.0 }
            + wave * 95.0;
        let tps_e2e = (62.0 - (ctx as f64 / 248_000.0) * 14.0 + wave * 6.5).clamp(24.0, 92.0);
        let tps_decode = (tps_e2e * 1.28).clamp(32.0, 120.0);

        series.push(StepSeriesPoint {
            step_idx: i,
            turn_number: (((i - 1) / 12) + 1) as u32,
            ts_ms: base_ts + i * 30_000,
            account_id: account_id.into(),
            model_display: model_display.into(),
            context_tokens: Some(ctx),
            cache_hit_rate: Some((cache_hit * 10.0).round() / 10.0),
            ttft_ms: Some((ttft_ms * 10.0).round() / 10.0),
            tps_e2e: Some((tps_e2e * 10.0).round() / 10.0),
            tps_decode: Some((tps_decode * 10.0).round() / 10.0),
            compacted,
            cache_bust,
        });
    }
    series
}
