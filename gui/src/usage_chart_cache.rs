//! Cached derived data structures for usage charts, heatmaps, congestion radar, and the
//! flattened session tree so `render()` avoids repeated allocations, sorting, and decimation.
use crate::{
    model::{
        UsageCongestionCell, UsageHeatmapDay, UsageModelRow, UsageSessionSummary, UsageSubagentRow,
    },
    usage_charts::{CacheHitBucket, CongestionModelRow},
    usage_state::FlatSessionTreeRow,
};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

/// Default Y-axis ceiling for Session Detail `① 上下文占用` so mid-sized sessions do not look
/// artificially saturated at 100%. Expands dynamically whenever an actual step exceeds 550K.
pub const CONTEXT_Y_AXIS_BASELINE_TOKENS: f64 = 550_000.0;

/// Reference line marking the approximate auto-compaction threshold on `① 上下文占用`.
pub const CONTEXT_AUTO_COMPACT_TOKENS: f64 = 512_000.0;

pub fn compute_context_y_ceiling(peak_tokens: f64) -> f64 {
    if peak_tokens.is_finite() && peak_tokens > CONTEXT_Y_AXIS_BASELINE_TOKENS {
        peak_tokens
    } else {
        CONTEXT_Y_AXIS_BASELINE_TOKENS
    }
}

pub fn fnv1a_byte(hash: &mut u64, b: u8) {
    *hash ^= u64::from(b);
    *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
}

pub fn fnv1a_str(hash: &mut u64, s: &str) {
    for &b in s.as_bytes() {
        fnv1a_byte(hash, b);
    }
    fnv1a_byte(hash, 0xff);
}

pub fn fnv1a_u64(hash: &mut u64, v: u64) {
    for b in v.to_le_bytes() {
        fnv1a_byte(hash, b);
    }
}

pub fn fnv1a_opt_f64(hash: &mut u64, v: Option<f64>) {
    match v {
        Some(f) => {
            fnv1a_byte(hash, 1);
            fnv1a_u64(hash, f.to_bits());
        }
        None => fnv1a_byte(hash, 0),
    }
}

#[derive(Clone, Debug)]
pub struct CachedViewportCurves {
    pub session_id: String,
    pub attribution_signature: u64,
    pub is_decode: bool,
    pub v_start: usize,
    pub v_end: usize,
    pub adaptive_max_bars: usize,
    pub decimate_max_cols: usize,
    pub is_bucket_merged: bool,
    pub(crate) cache_buckets: Arc<[CacheHitBucket]>,
    pub ctx_peak: f64,
    pub ctx_scale_max: f64,
    pub ttft_scale_max: f64,
    pub ttft_raw_max: f64,
    pub ttft_clipped: bool,
    pub max_tps: f64,
    /// Min/max downsampled context vertices, each tagged with an explicit real-gap flag so
    /// `paint_decimated_polyline` can distinguish `None` breakpoints from sparse indices.
    pub ctx_decimated: Arc<[(usize, f64, bool)]>,
    /// Minimap (720-column) context vertices carrying the same real-gap flag.
    pub minimap_ctx_gaps: Arc<[(usize, f64, bool)]>,
    pub ttft_decimated: Arc<[(usize, f64)]>,
    pub tps_decimated: Arc<[(usize, f64)]>,
}

#[derive(Clone, Debug, Default)]
pub struct HeatmapCachedStats {
    pub active_days: usize,
    pub total_requests: u64,
    pub total_tokens: u64,
    pub peak_date: Option<String>,
    pub peak_tokens: u64,
    pub start_date: String,
    pub end_date: String,
}

#[derive(Clone, Debug, Default)]
pub struct CachedOverviewCharts {
    pub congestion_sig: u64,
    pub(crate) congestion_matrix: Arc<[CongestionModelRow]>,
    pub heatmap_sig: u64,
    pub heatmap_columns: Arc<[[Option<u8>; 7]]>,
    pub heatmap_stats: HeatmapCachedStats,
}

pub fn congestion_signature(cells: &[UsageCongestionCell], models: &[UsageModelRow]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    fnv1a_u64(&mut h, cells.len() as u64);
    for c in cells {
        fnv1a_str(&mut h, &c.model_id);
        fnv1a_byte(&mut h, c.hour);
        fnv1a_u64(&mut h, c.samples);
        fnv1a_opt_f64(&mut h, c.ttft_p50_ms);
        fnv1a_opt_f64(&mut h, c.tps_e2e);
        fnv1a_str(&mut h, &c.level);
    }
    fnv1a_byte(&mut h, 0xfe);
    fnv1a_u64(&mut h, models.len() as u64);
    for m in models {
        fnv1a_str(&mut h, &m.model_id);
        fnv1a_str(&mut h, &m.model_display);
    }
    h
}

pub fn heatmap_signature(days: &[UsageHeatmapDay]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    fnv1a_u64(&mut h, days.len() as u64);
    for d in days {
        fnv1a_str(&mut h, &d.date);
        fnv1a_u64(&mut h, d.total_tokens);
        fnv1a_u64(&mut h, d.requests);
        fnv1a_byte(&mut h, d.level);
    }
    h
}

#[derive(Clone, Debug)]
pub struct CachedSessionTree {
    pub signature: u64,
    pub total_count: usize,
    pub filtered_count: usize,
    pub any_filter_active: bool,
    pub flat_rows: Arc<[FlatSessionTreeRow]>,
}

#[allow(clippy::too_many_arguments)]
pub fn session_tree_signature(
    sessions: &[UsageSessionSummary],
    search_query: &str,
    lifecycle_filter: &str,
    tag_filter: &str,
    detail_parent_id: Option<&str>,
    detail_subagents: &[UsageSubagentRow],
    cached_subagent_roles: &BTreeMap<String, String>,
    selected_session_id: Option<&str>,
    collapsed_projects: &BTreeSet<String>,
    expanded_session_trees: &BTreeSet<String>,
) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    fnv1a_u64(&mut h, sessions.len() as u64);
    for s in sessions {
        fnv1a_str(&mut h, &s.session_id);
        fnv1a_str(&mut h, &s.title);
        fnv1a_str(&mut h, &s.short_code);
        fnv1a_str(&mut h, &s.project_label);
        fnv1a_str(&mut h, &s.workspace);
        fnv1a_str(&mut h, s.parent_session_id.as_deref().unwrap_or(""));
        fnv1a_str(&mut h, &s.lifecycle_state);
        fnv1a_u64(&mut h, u64::from(s.annotation.pinned));
        for t in &s.annotation.tags {
            fnv1a_str(&mut h, t);
        }
        fnv1a_byte(&mut h, 0xfd);
    }
    fnv1a_byte(&mut h, 0xfe);
    fnv1a_str(&mut h, search_query);
    fnv1a_str(&mut h, lifecycle_filter);
    fnv1a_str(&mut h, tag_filter);
    fnv1a_str(&mut h, detail_parent_id.unwrap_or(""));
    fnv1a_u64(&mut h, detail_subagents.len() as u64);
    for sub in detail_subagents {
        fnv1a_str(&mut h, &sub.session_id);
        fnv1a_str(&mut h, &sub.role);
    }
    fnv1a_u64(&mut h, cached_subagent_roles.len() as u64);
    for (k, v) in cached_subagent_roles {
        fnv1a_str(&mut h, k);
        fnv1a_str(&mut h, v);
    }
    fnv1a_str(&mut h, selected_session_id.unwrap_or(""));
    fnv1a_u64(&mut h, collapsed_projects.len() as u64);
    for p in collapsed_projects {
        fnv1a_str(&mut h, p);
    }
    fnv1a_u64(&mut h, expanded_session_trees.len() as u64);
    for e in expanded_session_trees {
        fnv1a_str(&mut h, e);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_y_ceiling_keeps_550k_baseline_and_expands_above_peak() {
        assert_eq!(compute_context_y_ceiling(0.0), 550_000.0);
        assert_eq!(compute_context_y_ceiling(321_200.0), 550_000.0);
        assert_eq!(compute_context_y_ceiling(550_000.0), 550_000.0);
        assert_eq!(compute_context_y_ceiling(620_000.0), 620_000.0);
        assert_eq!(compute_context_y_ceiling(f64::NAN), 550_000.0);
    }
}
