// Aggregator for Antigravity-Control v0.7.0 native usage telemetry:
// Dashboard, single-session detail, lightweight overlay snapshot (< 8 KB),
// incremental index rebuild, and sanitized JSON/CSV export.
//
// Attribution:
// - Speed regimes, fork deduplication, and token semantics align with
//   VibeBar v0.1.18 (MIT License, Copyright (c) 2026 VibeBar Contributors).
// - Context 10-category normalization, TTL survival curve, and compaction ROI align with
//   antigravity-context-intelligence v1.5.4 (MIT License, Copyright (c) 2026 souhhcong).
//
// Strictly read-only on host conversations/*.db, conversation_summaries.db, and brain/*.
// Zero external npm packages; zero network requests.

import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const DEFAULT_PROJECT_ROOT = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');

import {
  normalizeModelKey,
  extractModelEffort,
  detectOrchestratorRole,
  formatModelName,
  inferModelLimits,
  resolveModelPricing,
  estimateStepCostUsd,
  classifyQuotaBucket,
} from './models.mjs';
import {
  SPEED_CONSTANTS,
  evaluateStepSpeed,
  computePercentile,
  computeWeightedTps,
  computeRecentSpeed,
  buildCongestionRadar,
} from './speed.mjs';
import {
  sanitizeLabel,
  parseWorkspaceLabel,
  loadConversationSummariesWithStatus,
  buildSubagentHierarchy,
} from './subagents.mjs';
import {
  sanitizeShortText,
  parseSessionDb,
} from './sessions.mjs';
import {
  sanitizeDisplayText,
} from './tools.mjs';
import {
  analyzeSessionTranscript,
} from './context.mjs';
import {
  SURVIVAL_BINS,
  estimateTtlProfile,
  computeTtlRemainingSec,
} from './cache.mjs';
import {
  acquireUsageStore,
  releaseUsageStore,
  closePersistentUsageStore,
  resetOverlayFastCache,
  computeOverlayDirtySignature,
  tryGetIdleOverlaySnapshot,
  storeCachedOverlaySnapshot,
  getPrevStatsSig,
  getIndexFileSig,
  applyCachedTtlToContext,
  buildEnrichedLedgerFromStore,
  writeAccountStatsFromAggSafe,
  buildParentChildIndexFromMeta,
  pickActiveSessionIdFromMeta,
  getDescendantIdsFromMeta,
  loadRecentSpeedRowsForWindow,
} from './overlay_fast.mjs';
import {
  PARSER_VERSION,
  OVERLAY_SNAPSHOT_FILENAME,
  ACCOUNT_STATS_FILENAME,
  atomicWriteJson,
  atomicWriteText,
  computePricingSig,
  openUsageIndex,
  readJsonFileSafe,
  withIndexLock,
} from './store.mjs';
import {
  isValidFingerprint,
  detectCurrentFingerprint,
} from './fingerprint.mjs';

const ALLOWED_RANGES = new Set(['today', '24h', '7d', '30d', 'all', 'custom']);
const ALLOWED_LIFECYCLE_STATES = new Set([
  'all',
  'active',
  'idle',
  'killed',
  'archived_by_host',
  'deleted_by_host',
]);
const ALLOWED_SLOTS = ['ctx_pct', 'cache_pct', 'tps', 'ttft', 'account', 'family_share'];
const MAX_ANNOTATION_TAGS = 16;
const MAX_ANNOTATION_TAG_CHARS = 32;
const MAX_ANNOTATION_NOTE_CHARS = 500;
const ALLOWED_SLOTS_SET = new Set(ALLOWED_SLOTS);
const OVERLAY_MAX_BYTES = 8192;
const HEATMAP_DAYS = 364;
const MS_PER_HOUR = 3_600_000;
const MS_PER_DAY = 86_400_000;

const DEFAULT_SURVIVAL_BIN_LABELS = ['0-1m', '1-2m', '2-3m', '3-4m', '4-5m', '5-10m', '10-15m', '>15m'];
const CACHE_BUST_EVENTS = new Set([
  'ttl_expired',
  'likely_ttl_expired',
  'evicted',
  'prefix_mutated',
  'unknown',
]);

const DEFAULT_CONFIG = {
  enabled: true,
  overlay_enabled: true,
  overlay_slots: ALLOWED_SLOTS.slice(),
  overlay_speed_mode: 'e2e',
  refresh_interval_ms: 5000,
  compact_warn_pct: 75,
  ttl_warn_sec: 300,
  ttl_override_sec: 0,
  usd_cny_rate: 7.2,
  quota_auto_cli: false,
  quota_probe_interval_min: 5,
  active_account_id: '',
  conversations_dir: '',
  brain_dir: '',
  data_dir: 'data/usage',
  accounts: [],
  pricing_overrides: [],
};

function makeUsageError(code, message) {
  const err = new Error(message);
  err.code = code;
  return err;
}

function isFiniteNum(v) {
  return typeof v === 'number' && Number.isFinite(v);
}

function toInt(v, fallback = 0) {
  if (v === null || v === undefined || v === '' || typeof v === 'boolean') return fallback;
  const n = Number(v);
  return Number.isFinite(n) ? Math.max(0, Math.round(n)) : fallback;
}

function toSignedInt(v, fallback = 0) {
  if (v === null || v === undefined || v === '' || typeof v === 'boolean') return fallback;
  const n = Number(v);
  return Number.isFinite(n) ? Math.round(n) : fallback;
}

function toNullableNum(v, decimals = null) {
  if (v === null || v === undefined || v === '' || typeof v === 'boolean') return null;
  const n = Number(v);
  if (!Number.isFinite(n)) return null;
  if (decimals === null) return n;
  const f = 10 ** decimals;
  return Math.round(n * f) / f;
}

function roundNum(v, decimals = 2) {
  const n = Number(v);
  if (!Number.isFinite(n)) return 0;
  const f = 10 ** decimals;
  return Math.round(n * f) / f;
}

function safeSanitizeText(value, maxLen = 64) {
  if (value === null || value === undefined) return '';
  const limit = Number.isInteger(maxLen) && maxLen > 0 ? maxLen : 64;
  let text = String(value)
    .replace(/<[^>]*>/g, ' ')
    .replace(/[\x00-\x1f\x7f-\x9f]+/g, ' ')
    .replace(/(:\/\/)([^/\s@]+)@/gi, '$1')
    .replace(/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, '[redacted]')
    .replace(/\bBasic\s+[A-Za-z0-9+/=]{8,}/gi, '[redacted]')
    .replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{6,}/g, '[redacted]')
    .replace(/ya29\.[A-Za-z0-9._-]{6,}/g, '[redacted]')
    .replace(/\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{6,}\b/g, '[redacted]')
    .replace(/github_pat_[A-Za-z0-9_]{10,}/g, '[redacted]')
    .replace(/\bAKIA[0-9A-Z]{12,}\b/g, '[redacted]')
    .replace(/\b(?:sk|pk|rk|ghp|gho|ghu|ghs|glpat|xoxb|xoxp)-[A-Za-z0-9._-]{4,}\b/gi, '[redacted]')
    .replace(/\bAIza[0-9A-Za-z_-]{6,}\b/g, '[redacted]')
    .replace(/\b(?:password|passwd|secret|token|apikey|api_key|cookie|authorization)\s*[:=]\s*\S+/gi, '[redacted]')
    .replace(/[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}/g, '[email]');
  try {
    text = sanitizeDisplayText(text, limit);
  } catch {
    try {
      if (typeof sanitizeShortText === 'function') {
        text = sanitizeShortText(text, limit);
      } else if (typeof sanitizeLabel === 'function') {
        text = sanitizeLabel(text, limit);
      }
    } catch {
      // Fallback below.
    }
    text = String(text)
      .replace(/\b[A-Za-z]:\\(?:[^\\/:*?"<>|\r\n]+\\){2,}[^\\/:*?"<>|\r\n]*/g, '[path]')
      .replace(/\/(?:Users|home|root|var|etc|tmp)\/[^\s'"]{4,}/g, '[path]')
      .replace(/\s+/g, ' ')
      .trim();
    const cps = Array.from(text);
    if (cps.length > limit) {
      text = limit >= 2 ? `${cps.slice(0, limit - 1).join('').trimEnd()}…` : cps.slice(0, limit).join('');
    }
  }
  return text;
}

function normalizeSlots(slots) {
  if (!Array.isArray(slots) || slots.length === 0) return ALLOWED_SLOTS.slice();
  const out = [];
  const seen = new Set();
  for (const item of slots) {
    if (typeof item === 'string' && ALLOWED_SLOTS_SET.has(item) && !seen.has(item)) {
      seen.add(item);
      out.push(item);
    }
  }
  return out.length > 0 ? out : ALLOWED_SLOTS.slice();
}

function resolveOptions(opts = {}) {
  const rawConfig = opts.config && typeof opts.config === 'object' ? opts.config : {};
  const stateDir = typeof opts.stateDir === 'string' && opts.stateDir.trim()
    ? path.resolve(opts.stateDir.trim())
    : (typeof rawConfig.data_dir === 'string' && rawConfig.data_dir.trim()
        ? path.resolve(rawConfig.data_dir.trim())
        : '');

  if (!stateDir) {
    throw makeUsageError('USAGE_STATE_DIR_REQUIRED', '缺少受控 stateDir 路径。');
  }

  let rawLedger = opts.ledger && typeof opts.ledger === 'object' ? opts.ledger : null;
  if (!rawLedger) {
    const ledgerPath = typeof opts.ledgerPath === 'string' && opts.ledgerPath.trim()
      ? opts.ledgerPath.trim()
      : path.join(stateDir, 'usage-ledger.json');
    rawLedger = readJsonFileSafe(ledgerPath, {}) || {};
  }

  const hasExplicitConfigActive = Object.prototype.hasOwnProperty.call(rawConfig, 'active_account_id')
    && typeof rawConfig.active_account_id === 'string';
  const hasExplicitLedgerActive = Object.prototype.hasOwnProperty.call(rawLedger, 'active_account_id')
    && typeof rawLedger.active_account_id === 'string';
  let activeAccountId = hasExplicitConfigActive
    ? rawConfig.active_account_id.trim()
    : (hasExplicitLedgerActive ? rawLedger.active_account_id.trim() : '');

  const usdCnyCandidate = Number(rawConfig.usd_cny_rate ?? rawLedger.usd_cny_rate ?? DEFAULT_CONFIG.usd_cny_rate);
  const usdCnyRate = Number.isFinite(usdCnyCandidate) && usdCnyCandidate > 0 && usdCnyCandidate <= 50
    ? usdCnyCandidate
    : DEFAULT_CONFIG.usd_cny_rate;

  const compactWarnCandidate = Number(rawConfig.compact_warn_pct ?? DEFAULT_CONFIG.compact_warn_pct);
  const compactWarnPct = Number.isFinite(compactWarnCandidate) && compactWarnCandidate >= 1 && compactWarnCandidate <= 100
    ? compactWarnCandidate
    : DEFAULT_CONFIG.compact_warn_pct;

  const ttlWarnCandidate = Number(rawConfig.ttl_warn_sec ?? DEFAULT_CONFIG.ttl_warn_sec);
  const ttlWarnSec = Number.isFinite(ttlWarnCandidate) && ttlWarnCandidate >= 30 && ttlWarnCandidate <= 3600
    ? ttlWarnCandidate
    : DEFAULT_CONFIG.ttl_warn_sec;

  const ttlOverrideCandidate = Number(rawConfig.ttl_override_sec ?? DEFAULT_CONFIG.ttl_override_sec);
  const ttlOverrideSec = Number.isFinite(ttlOverrideCandidate) && ttlOverrideCandidate >= 60 && ttlOverrideCandidate <= 3600
    ? Math.round(ttlOverrideCandidate)
    : 0;

  const pricingOverrides = Array.isArray(rawConfig.pricing_overrides)
    ? rawConfig.pricing_overrides
    : (Array.isArray(rawLedger.pricing_overrides) ? rawLedger.pricing_overrides : []);

  const hasExplicitConfigAccounts = Array.isArray(rawConfig.accounts);
  const accountLists = hasExplicitConfigAccounts
    ? [rawConfig.accounts]
    : (Array.isArray(rawLedger.accounts) ? [rawLedger.accounts] : []);
  const mergedAccountsMap = new Map();
  for (const list of accountLists) {
    if (!Array.isArray(list)) continue;
    for (const acc of list) {
      if (!acc || typeof acc !== 'object' || typeof acc.id !== 'string' || !acc.id.trim()) continue;
      const id = acc.id.trim();
      const rawFp = typeof acc.auto_match_fingerprint === 'string'
        ? acc.auto_match_fingerprint.trim().toLowerCase()
        : '';
      mergedAccountsMap.set(id, {
        id,
        label: safeSanitizeText(acc.label || id, 32) || id,
        tier: acc.tier === 'pro' || acc.tier === 'ultra' || acc.tier === 'custom' ? acc.tier : 'custom',
        is_family_pool: Boolean(acc.is_family_pool),
        share_budget_pct: Number.isFinite(Number(acc.share_budget_pct))
          ? Math.min(100, Math.max(0, Number(acc.share_budget_pct)))
          : (acc.is_family_pool ? 33.3 : 100.0),
        auto_match_fingerprint: isValidFingerprint(rawFp) ? rawFp : '',
      });
    }
  }

  const validAccountIds = hasExplicitConfigAccounts ? new Set(mergedAccountsMap.keys()) : null;
  if (validAccountIds && activeAccountId && !validAccountIds.has(activeAccountId)) {
    activeAccountId = '';
  }

  const quotaProbeCandidate = Number(
    rawConfig.quota_probe_interval_min ?? rawLedger.quota_probe_interval_min ?? DEFAULT_CONFIG.quota_probe_interval_min,
  );
  const quotaProbeIntervalMin = Number.isInteger(quotaProbeCandidate) && quotaProbeCandidate >= 0 && quotaProbeCandidate <= 60
    ? quotaProbeCandidate
    : DEFAULT_CONFIG.quota_probe_interval_min;

  const config = {
    enabled: rawConfig.enabled !== undefined ? Boolean(rawConfig.enabled) : DEFAULT_CONFIG.enabled,
    overlay_enabled: rawConfig.overlay_enabled !== undefined ? Boolean(rawConfig.overlay_enabled) : DEFAULT_CONFIG.overlay_enabled,
    overlay_slots: normalizeSlots(rawConfig.overlay_slots),
    overlay_speed_mode: rawConfig.overlay_speed_mode === 'decode' ? 'decode' : 'e2e',
    refresh_interval_ms: Number.isFinite(Number(rawConfig.refresh_interval_ms)) ? Number(rawConfig.refresh_interval_ms) : DEFAULT_CONFIG.refresh_interval_ms,
    compact_warn_pct: compactWarnPct,
    ttl_warn_sec: ttlWarnSec,
    ttl_override_sec: ttlOverrideSec,
    usd_cny_rate: usdCnyRate,
    quota_auto_cli: Boolean(rawConfig.quota_auto_cli ?? rawLedger.quota_auto_cli ?? false),
    quota_probe_interval_min: quotaProbeIntervalMin,
    active_account_id: activeAccountId,
    conversations_dir: typeof rawConfig.conversations_dir === 'string' ? rawConfig.conversations_dir.trim() : '',
    brain_dir: typeof rawConfig.brain_dir === 'string' ? rawConfig.brain_dir.trim() : '',
    data_dir: stateDir,
    accounts: [...mergedAccountsMap.values()],
    pricing_overrides: pricingOverrides,
  };

  const portableHomeDir = (() => {
    if (typeof opts.portableHomeDir === 'string' && opts.portableHomeDir.trim()) {
      return path.resolve(opts.portableHomeDir.trim());
    }
    const portableCfg = opts.portable && typeof opts.portable === 'object'
      ? opts.portable
      : (rawConfig.portable && typeof rawConfig.portable === 'object' ? rawConfig.portable : null);
    if (portableCfg && portableCfg.enabled === true) {
      const rel = typeof portableCfg.home_dir === 'string' && portableCfg.home_dir.trim()
        ? portableCfg.home_dir.trim()
        : 'data/antigravity-home';
      const projectRoot = typeof opts.projectRoot === 'string' && opts.projectRoot.trim()
        ? path.resolve(opts.projectRoot.trim())
        : DEFAULT_PROJECT_ROOT;
      return path.isAbsolute(rel) ? path.resolve(rel) : path.resolve(projectRoot, rel);
    }
    return '';
  })();
  const defaultGeminiRoot = portableHomeDir
    ? path.join(portableHomeDir, '.gemini', 'antigravity')
    : path.join(os.homedir(), '.gemini', 'antigravity');
  const convDir = typeof opts.convDir === 'string' && opts.convDir.trim()
    ? path.resolve(opts.convDir.trim())
    : (config.conversations_dir ? path.resolve(config.conversations_dir) : path.join(defaultGeminiRoot, 'conversations'));

  const brainDir = typeof opts.brainDir === 'string' && opts.brainDir.trim()
    ? path.resolve(opts.brainDir.trim())
    : (config.brain_dir ? path.resolve(config.brain_dir) : path.join(defaultGeminiRoot, 'brain'));

  const summariesDbPath = typeof opts.summariesDbPath === 'string' && opts.summariesDbPath.trim()
    ? path.resolve(opts.summariesDbPath.trim())
    : path.resolve(convDir, '..', 'conversation_summaries.db');

  const ledger = {
    active_account_id: activeAccountId,
    session_accounts: rawLedger.session_accounts && typeof rawLedger.session_accounts === 'object'
      ? rawLedger.session_accounts
      : {},
    quota_snapshots: Array.isArray(rawLedger.quota_snapshots) ? rawLedger.quota_snapshots : [],
    snapshot_baselines: rawLedger.snapshot_baselines && typeof rawLedger.snapshot_baselines === 'object'
      ? rawLedger.snapshot_baselines
      : {},
    first_ledger_enable_ms: Number.isFinite(Number(rawLedger.first_ledger_enable_ms))
      ? Number(rawLedger.first_ledger_enable_ms)
      : null,
    family_calibration: rawLedger.family_calibration && typeof rawLedger.family_calibration === 'object'
      ? rawLedger.family_calibration
      : null,
    solo_claimed_snapshot_ids: Array.isArray(rawLedger.solo_claimed_snapshot_ids)
      ? rawLedger.solo_claimed_snapshot_ids.filter(s => typeof s === 'string' && s.trim())
      : [],
    solo_windows: Array.isArray(rawLedger.solo_windows)
      ? rawLedger.solo_windows.filter(w => w && typeof w === 'object' && typeof w.account_id === 'string')
      : [],
  };

  const appStateDir = typeof (opts.appStateDir ?? opts.app_state_dir) === 'string'
    ? String(opts.appStateDir ?? opts.app_state_dir).trim()
    : '';
  const detectedFp = detectCurrentFingerprint({ appStateDir, portableHomeDir });
  const fpToAccountId = new Map();
  const accountLabelById = new Map();
  for (const acc of config.accounts) {
    accountLabelById.set(acc.id, acc.label);
    if (acc.auto_match_fingerprint && !fpToAccountId.has(acc.auto_match_fingerprint)) {
      fpToAccountId.set(acc.auto_match_fingerprint, acc.id);
    }
  }
  const detectedAccountId = detectedFp && fpToAccountId.has(detectedFp)
    ? fpToAccountId.get(detectedFp)
    : null;

  const nowMs = isFiniteNum(opts.nowMs) ? Math.floor(opts.nowMs) : Date.now();
  return {
    stateDir,
    convDir,
    brainDir,
    summariesDbPath,
    appStateDir,
    detectedFp,
    detectedAccountId,
    fpToAccountId,
    accountLabelById,
    config,
    ledger,
    validAccountIds,
    nowMs,
  };
}

function defaultSurvivalCurve() {
  const bins = Array.isArray(SURVIVAL_BINS) && SURVIVAL_BINS.length > 0
    ? SURVIVAL_BINS
    : DEFAULT_SURVIVAL_BIN_LABELS;
  return bins.map(item => ({
    bin: typeof item === 'string' ? item : String(item?.id ?? item?.bin ?? item?.label ?? ''),
    hit_rate: 0.0,
    samples: 0,
  }));
}

function makeEmptyActiveContext(overrides = {}) {
  return {
    session_id: String(overrides.session_id || ''),
    model_id: String(overrides.model_id || ''),
    model_display: String(overrides.model_display || ''),
    current_tokens: toInt(overrides.current_tokens, 0),
    effective_limit: toInt(overrides.effective_limit, 256_000),
    auto_compact_limit: toInt(overrides.auto_compact_limit, 512_000),
    model_window_limit: toInt(overrides.model_window_limit, 1_000_000),
    limit_source: String(overrides.limit_source || 'default'),
    fill_pct: roundNum(overrides.fill_pct ?? 0.0, 2),
    precision_total: 'exact',
    precision_breakdown: 'estimated',
    categories: {
      systemPrompt: 0,
      mcpTools: 0,
      skills: 0,
      userMessages: 0,
      assistant: 0,
      thinking: 0,
      files: 0,
      terminal: 0,
      web: 0,
      summary: 0,
      unexposedBaseline: 0,
    },
    tool_output_subsplit: {
      command: 0,
      file_read: 0,
      search: 0,
      mcp: 0,
      other: 0,
    },
    top_hogs: [],
    ttl_remaining_sec: null,
    ttl_source: 'prior',
    compact_roi: {
      events_count: 0,
      avg_freed_pct: 0.0,
      growth_per_turn: 0.0,
      est_turns_left: null,
      recommend_compact: false,
    },
  };
}

function normalizeActiveContext(raw, fallback = {}) {
  const base = makeEmptyActiveContext(fallback);
  if (!raw || typeof raw !== 'object') return base;

  const cats = raw.categories && typeof raw.categories === 'object' ? raw.categories : {};
  const sub = raw.tool_output_subsplit && typeof raw.tool_output_subsplit === 'object' ? raw.tool_output_subsplit : {};
  const roi = raw.compact_roi && typeof raw.compact_roi === 'object' ? raw.compact_roi : {};

  const currentTokens = isFiniteNum(raw.current_tokens) ? toInt(raw.current_tokens) : base.current_tokens;
  const effectiveLimit = isFiniteNum(raw.effective_limit) && raw.effective_limit > 0
    ? toInt(raw.effective_limit)
    : base.effective_limit;
  const fillPct = isFiniteNum(raw.fill_pct)
    ? roundNum(raw.fill_pct, 2)
    : (effectiveLimit > 0 ? roundNum((currentTokens / effectiveLimit) * 100, 2) : 0.0);

  const rawHogs = Array.isArray(raw.top_hogs) ? raw.top_hogs : [];
  const topHogs = rawHogs.slice(0, 20).map(h => ({
    label: safeSanitizeText(h?.label ?? h?.name ?? '', 64),
    detail: safeSanitizeText(h?.detail ?? '', 64),
    tool: safeSanitizeText(h?.tool ?? '', 32),
    category: safeSanitizeText(h?.category ?? '', 32),
    tokens_est: toInt(h?.tokens_est ?? h?.tokens, 0),
    turn: toInt(h?.turn ?? h?.turn_number, 0),
    step_index: toInt(h?.step_index, 0),
  }));

  return {
    session_id: String(raw.session_id || base.session_id),
    model_id: String(raw.model_id || base.model_id),
    model_display: safeSanitizeText(raw.model_display || base.model_display, 64),
    current_tokens: currentTokens,
    effective_limit: effectiveLimit,
    auto_compact_limit: isFiniteNum(raw.auto_compact_limit) && raw.auto_compact_limit > 0
      ? toInt(raw.auto_compact_limit)
      : base.auto_compact_limit,
    model_window_limit: isFiniteNum(raw.model_window_limit) && raw.model_window_limit > 0
      ? toInt(raw.model_window_limit)
      : base.model_window_limit,
    limit_source: safeSanitizeText(raw.limit_source || base.limit_source, 32) || 'default',
    fill_pct: fillPct,
    precision_total: raw.precision_total === 'estimated' ? 'estimated' : 'exact',
    precision_breakdown: raw.precision_breakdown === 'exact' ? 'exact' : 'estimated',
    categories: {
      systemPrompt: toInt(cats.systemPrompt, 0),
      mcpTools: toInt(cats.mcpTools, 0),
      skills: toInt(cats.skills, 0),
      userMessages: toInt(cats.userMessages, 0),
      assistant: toInt(cats.assistant, 0),
      thinking: toInt(cats.thinking, 0),
      files: toInt(cats.files, 0),
      terminal: toInt(cats.terminal, 0),
      web: toInt(cats.web, 0),
      summary: toInt(cats.summary, 0),
      unexposedBaseline: toInt(cats.unexposedBaseline, 0),
    },
    tool_output_subsplit: {
      command: toInt(sub.command, 0),
      file_read: toInt(sub.file_read, 0),
      search: toInt(sub.search, 0),
      mcp: toInt(sub.mcp, 0),
      other: toInt(sub.other, 0),
    },
    top_hogs: topHogs,
    ttl_remaining_sec: toNullableNum(raw.ttl_remaining_sec, 0),
    ttl_source: safeSanitizeText(raw.ttl_source || 'prior', 24) || 'prior',
    compact_roi: {
      events_count: toInt(roi.events_count, 0),
      avg_freed_pct: roundNum(roi.avg_freed_pct ?? 0, 2),
      growth_per_turn: roundNum(roi.growth_per_turn ?? 0, 1),
      est_turns_left: toNullableNum(roi.est_turns_left, 1),
      recommend_compact: Boolean(roi.recommend_compact),
    },
  };
}

function makeEmptyCacheDiagnostics() {
  return {
    ttl_expired: 0,
    likely_ttl_expired: 0,
    evicted: 0,
    prefix_mutated: 0,
    unknown: 0,
    wasted_tokens_est: 0,
    survival_curve: defaultSurvivalCurve(),
  };
}

const EFFORT_SORT_ORDER = Object.freeze([
  'minimal',
  'xlow',
  'low',
  'medium',
  'high',
  'xhigh',
  'max',
]);
const EFFORT_SORT_RANK = new Map(EFFORT_SORT_ORDER.map((e, i) => [e, i]));

function normalizeEffortValue(raw) {
  const s = typeof raw === 'string' ? raw.trim().toLowerCase().replace(/[\s_]+/g, '-') : '';
  if (!s) return '';
  if (s === 'extra-high') return 'xhigh';
  return s;
}

function compareEfforts(a, b) {
  const ra = EFFORT_SORT_RANK.has(a) ? EFFORT_SORT_RANK.get(a) : EFFORT_SORT_ORDER.length;
  const rb = EFFORT_SORT_RANK.has(b) ? EFFORT_SORT_RANK.get(b) : EFFORT_SORT_ORDER.length;
  return ra - rb || a.localeCompare(b);
}

function normalizeRoleValue(raw) {
  const s = typeof raw === 'string' ? raw.trim().toLowerCase() : '';
  if (s === 'planner' || s === 'executor') return s;
  return '';
}

function safeModelKey(rawModelId) {
  const s = typeof rawModelId === 'string' ? rawModelId.trim() : '';
  if (!s) return 'unknown';
  try {
    const key = normalizeModelKey(s);
    if (typeof key === 'string' && key.trim()) return key.trim();
  } catch { /* fallback */ }
  return s.toLowerCase();
}

function safeFormatModel(rawModelId, fallbackDisplay = '') {
  const s = typeof rawModelId === 'string' ? rawModelId.trim() : '';
  if (s && s.toLowerCase() !== 'unknown') {
    try {
      const formatted = formatModelName(s);
      if (typeof formatted === 'string' && formatted.trim()) {
        return safeSanitizeText(formatted, 64);
      }
    } catch { /* fallback */ }
  }
  if (fallbackDisplay && typeof fallbackDisplay === 'string' && fallbackDisplay.trim()) {
    return safeSanitizeText(fallbackDisplay, 64);
  }
  if (!s || s.toLowerCase() === 'unknown') return 'Unknown';
  return safeSanitizeText(s, 64);
}

function safeInferLimits(modelId) {
  try {
    const res = inferModelLimits(modelId);
    if (res && typeof res === 'object') {
      return {
        effective_limit: toInt(res.effective_limit ?? res.effectiveLimit ?? 256_000, 256_000),
        auto_compact_limit: toInt(res.auto_compact_limit ?? res.autoCompactLimit ?? 512_000, 512_000),
        model_window_limit: toInt(res.model_window_limit ?? res.modelWindowLimit ?? 1_000_000, 1_000_000),
        limit_source: String(res.limit_source ?? res.limitSource ?? 'default'),
      };
    }
  } catch { /* fallback */ }
  return {
    effective_limit: 256_000,
    auto_compact_limit: 512_000,
    model_window_limit: 1_000_000,
    limit_source: 'default',
  };
}

function safeResolvePricing(modelId, overrides) {
  try {
    const p = resolveModelPricing(modelId, overrides);
    if (p && typeof p === 'object') {
      return {
        input_per_m: Number(p.input_per_m ?? p.inputPerM ?? 0) || 0,
        cache_write_per_m: Number(p.cache_write_per_m ?? p.cacheWritePerM ?? 0) || 0,
        cache_read_per_m: Number(p.cache_read_per_m ?? p.cacheReadPerM ?? 0) || 0,
        output_per_m: Number(p.output_per_m ?? p.outputPerM ?? 0) || 0,
      };
    }
  } catch { /* fallback */ }
  return { input_per_m: 0, cache_write_per_m: 0, cache_read_per_m: 0, output_per_m: 0 };
}

function computeStepCostAndSaved(step, pricingOverrides) {
  const pricing = safeResolvePricing(step.model_id, pricingOverrides);
  try {
    const res = estimateStepCostUsd(step, pricing);
    if (res && typeof res === 'object' && isFiniteNum(res.cost_usd_est)) {
      return {
        cost_usd_est: Math.max(0, res.cost_usd_est),
        cache_saved_usd_est: Math.max(0, isFiniteNum(res.cache_saved_usd_est) ? res.cache_saved_usd_est : 0),
      };
    }
    if (isFiniteNum(res) && res >= 0) {
      const savedUsd = step.cache_read > 0
        ? (step.cache_read * Math.max(0, pricing.input_per_m - pricing.cache_read_per_m)) / 1_000_000
        : 0;
      return {
        cost_usd_est: res,
        cache_saved_usd_est: Math.max(0, Number.isFinite(savedUsd) ? savedUsd : 0),
      };
    }
  } catch { /* fallback below */ }
  const outTokens = step.billed_output > 0 ? step.billed_output : (step.visible_output + step.thinking);
  const costUsd = (
    step.fresh_input * pricing.input_per_m +
    step.cache_write * pricing.cache_write_per_m +
    step.cache_read * pricing.cache_read_per_m +
    outTokens * pricing.output_per_m
  ) / 1_000_000;
  const savedUsd = step.cache_read > 0
    ? (step.cache_read * Math.max(0, pricing.input_per_m - pricing.cache_read_per_m)) / 1_000_000
    : 0;
  return {
    cost_usd_est: Math.max(0, Number.isFinite(costUsd) ? costUsd : 0),
    cache_saved_usd_est: Math.max(0, Number.isFinite(savedUsd) ? savedUsd : 0),
  };
}

function normalizeStep(raw, prevContextTokens, defaultTsMs, pricingOverrides) {
  const freshInput = toInt(raw?.fresh_input ?? raw?.fresh_input_tokens ?? raw?.input_tokens, 0);
  const cacheWrite = toInt(raw?.cache_write ?? raw?.cache_write_tokens, 0);
  const cacheRead = toInt(raw?.cache_read ?? raw?.cache_read_tokens, 0);
  const thinking = toInt(raw?.thinking ?? raw?.thinking_tokens, 0);
  const rawBilled = toInt(raw?.billed_output ?? raw?.billed_output_tokens ?? raw?.output_tokens, 0);
  const rawVisible = raw?.visible_output ?? raw?.visible_output_tokens;
  const visibleOutput = isFiniteNum(Number(rawVisible)) && rawVisible !== null && rawVisible !== undefined
    ? toInt(rawVisible, 0)
    : Math.max(0, rawBilled - Math.min(thinking, rawBilled));
  const billedOutput = rawBilled > 0 ? rawBilled : (visibleOutput + thinking);
  const totalTokens = freshInput + cacheWrite + cacheRead + visibleOutput + thinking;
  const contextTokens = isFiniteNum(Number(raw?.context_tokens)) && raw?.context_tokens !== null && raw?.context_tokens !== undefined
    ? toInt(raw.context_tokens, 0)
    : (freshInput + cacheWrite + cacheRead);
  const deltaContext = isFiniteNum(Number(raw?.delta_context)) && raw?.delta_context !== null && raw?.delta_context !== undefined
    ? toSignedInt(raw.delta_context, 0)
    : (prevContextTokens === null ? contextTokens : contextTokens - prevContextTokens);

  const rawModelId = String(raw?.raw_model_id ?? raw?.model_id ?? raw?.model ?? '').trim();
  const preferredModelId = String(raw?.model_id ?? raw?.model ?? '').trim();
  const modelId = safeModelKey(preferredModelId || rawModelId || 'unknown');
  const modelDisplay = safeFormatModel(modelId, raw?.model_display ?? '');
  const modelEffort =
    normalizeEffortValue(raw?.model_effort) ||
    extractModelEffort(rawModelId) ||
    extractModelEffort(preferredModelId) ||
    '';
  const orchestratorRole =
    normalizeRoleValue(raw?.orchestrator_role) ||
    detectOrchestratorRole(rawModelId, preferredModelId, raw?.kv ?? null) ||
    '';
  const rawTsVal = raw?.ts_ms ?? raw?.timestamp_ms;
  const parsedRawTs =
    rawTsVal !== null && rawTsVal !== undefined && rawTsVal !== '' && typeof rawTsVal !== 'boolean'
      ? Number(rawTsVal)
      : NaN;
  const parsedDefaultTs =
    defaultTsMs !== null && defaultTsMs !== undefined && defaultTsMs !== '' && typeof defaultTsMs !== 'boolean'
      ? Number(defaultTsMs)
      : NaN;
  const tsMs = Number.isFinite(parsedRawTs) && parsedRawTs > 0
    ? Math.floor(parsedRawTs)
    : (Number.isFinite(parsedDefaultTs) && parsedDefaultTs > 0 ? Math.floor(parsedDefaultTs) : null);

  const ttftMs = toNullableNum(raw?.ttft_ms, 1);
  const decodeMs = toNullableNum(raw?.decode_ms, 1);
  let latencyMs = toNullableNum(raw?.latency_ms, 1);
  if (latencyMs === null && ttftMs !== null && decodeMs !== null) {
    latencyMs = roundNum(ttftMs + decodeMs, 1);
  }

  let tpsE2e = toNullableNum(raw?.tps_e2e, 2);
  let tpsDecode = toNullableNum(raw?.tps_decode, 2);
  let speedRegimeUsed = typeof raw?.speed_regime_used === 'string' ? raw.speed_regime_used : null;
  let filterReason = typeof raw?.filter_reason === 'string' && raw.filter_reason ? raw.filter_reason : null;
  let isFilteredSample = Boolean(raw?.is_filtered_sample || filterReason);

  if (raw?.speed_regime_used === undefined && filterReason === null && (ttftMs !== null || decodeMs !== null || latencyMs !== null)) {
    try {
      const evaluated = evaluateStepSpeed({
        visibleOutput,
        thinking,
        ttftMs,
        decodeMs,
        latencyMs,
        rawDecodeZero: Boolean(raw?.raw_decode_zero),
        isClaude: Boolean(raw?.is_claude),
        payloadFlags: raw?.payload_flags ?? null,
      });
      if (evaluated && typeof evaluated === 'object') {
        if (tpsE2e === null) tpsE2e = toNullableNum(evaluated.tps_e2e, 2);
        if (tpsDecode === null) tpsDecode = toNullableNum(evaluated.tps_decode, 2);
        if (latencyMs === null) latencyMs = toNullableNum(evaluated.latency_ms, 1);
        speedRegimeUsed = typeof evaluated.speed_regime_used === 'string' ? evaluated.speed_regime_used : speedRegimeUsed;
        filterReason = typeof evaluated.filter_reason === 'string' && evaluated.filter_reason ? evaluated.filter_reason : filterReason;
        isFilteredSample = Boolean(evaluated.is_filtered_sample || filterReason);
      }
    } catch { /* keep raw values */ }
  }

  const baseStep = {
    step_index: toInt(raw?.step_index ?? raw?.idx, 0),
    ts_ms: tsMs,
    raw_model_id: rawModelId,
    model_id: modelId,
    model_display: modelDisplay,
    model_effort: modelEffort,
    orchestrator_role: orchestratorRole,
    fresh_input: freshInput,
    cache_write: cacheWrite,
    cache_read: cacheRead,
    visible_output: visibleOutput,
    thinking,
    billed_output: billedOutput,
    total_tokens: totalTokens,
    gen_tokens: isFiniteNum(Number(raw?.gen_tokens)) ? toInt(raw.gen_tokens, visibleOutput + thinking) : (visibleOutput + thinking),
    context_tokens: contextTokens,
    delta_context: deltaContext,
    ttft_ms: ttftMs,
    decode_ms: decodeMs,
    latency_ms: latencyMs,
    tps_e2e: tpsE2e,
    tps_decode: tpsDecode,
    speed_regime_used: speedRegimeUsed,
    filter_reason: filterReason,
    is_filtered_sample: isFilteredSample,
    cache_event: typeof raw?.cache_event === 'string' ? raw.cache_event : null,
    cache_cause_label: typeof raw?.cache_cause_label === 'string' ? safeSanitizeText(raw.cache_cause_label, 48) : null,
    wasted_tokens_est: toInt(raw?.wasted_tokens_est, 0),
    is_fork_deduped: Boolean(raw?.is_fork_deduped),
  };

  if (isFiniteNum(raw?.cost_usd_est) && isFiniteNum(raw?.cache_saved_usd_est)) {
    baseStep.cost_usd_est = Math.max(0, raw.cost_usd_est);
    baseStep.cache_saved_usd_est = Math.max(0, raw.cache_saved_usd_est);
  } else {
    const { cost_usd_est, cache_saved_usd_est } = computeStepCostAndSaved(baseStep, pricingOverrides);
    baseStep.cost_usd_est = cost_usd_est;
    baseStep.cache_saved_usd_est = cache_saved_usd_est;
  }
  return baseStep;
}

function makeDefaultAnnotation() {
  return {
    tags: [],
    note: '',
    pinned: false,
    exclude_from_totals: false,
    updated_at_ms: 0,
  };
}

function normalizeAnnotation(raw) {
  if (!raw || typeof raw !== 'object') return makeDefaultAnnotation();
  const tags = Array.isArray(raw.tags)
    ? raw.tags.filter(t => typeof t === 'string' && t.trim().length > 0).map(t => t.trim())
    : [];
  return {
    tags,
    note: typeof raw.note === 'string' ? raw.note : '',
    pinned: Boolean(raw.pinned),
    exclude_from_totals: Boolean(raw.exclude_from_totals),
    updated_at_ms: toInt(raw.updated_at_ms, 0),
  };
}

function sanitizeExportTags(tags) {
  if (!Array.isArray(tags)) return [];
  const out = [];
  const seen = new Set();
  for (const raw of tags) {
    if (typeof raw !== 'string') continue;
    const cleaned = safeSanitizeText(raw, MAX_ANNOTATION_TAG_CHARS);
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    out.push(cleaned);
    if (out.length >= MAX_ANNOTATION_TAGS) break;
  }
  return out;
}

function validateAndNormalizeTags(rawTags) {
  if (!Array.isArray(rawTags)) {
    throw makeUsageError('CONFIG_INVALID', 'tags 必须是字符串数组。');
  }
  if (rawTags.length > MAX_ANNOTATION_TAGS) {
    throw makeUsageError('CONFIG_INVALID', `tags 数量不能超过 ${MAX_ANNOTATION_TAGS} 个。`);
  }
  const out = [];
  const seen = new Set();
  for (const item of rawTags) {
    if (typeof item !== 'string') {
      throw makeUsageError('CONFIG_INVALID', '每个 tag 必须是字符串。');
    }
    const trimmed = item.replace(/[\x00-\x1f\x7f-\x9f]+/g, ' ').replace(/\s+/g, ' ').trim();
    if (!trimmed) continue;
    if (Array.from(trimmed).length > MAX_ANNOTATION_TAG_CHARS) {
      throw makeUsageError('CONFIG_INVALID', `单个 tag 长度不能超过 ${MAX_ANNOTATION_TAG_CHARS} 字符。`);
    }
    const cleaned = safeSanitizeText(trimmed, MAX_ANNOTATION_TAG_CHARS);
    if (!cleaned || seen.has(cleaned)) continue;
    seen.add(cleaned);
    out.push(cleaned);
  }
  return out;
}

function validateAndNormalizeNote(rawNote) {
  if (typeof rawNote !== 'string') {
    throw makeUsageError('CONFIG_INVALID', 'note 必须是字符串。');
  }
  const cleaned = rawNote.replace(/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/g, '');
  if (Array.from(cleaned).length > MAX_ANNOTATION_NOTE_CHARS) {
    throw makeUsageError('CONFIG_INVALID', `note 长度不能超过 ${MAX_ANNOTATION_NOTE_CHARS} 字符。`);
  }
  return cleaned;
}

function resolveAccountLabel(accountId, accountLabelById) {
  const id = typeof accountId === 'string' ? accountId.trim() : '';
  if (!id || id === 'unattributed') return '未归属';
  if (accountLabelById instanceof Map && accountLabelById.has(id)) {
    return accountLabelById.get(id);
  }
  if (id.startsWith('draft:')) {
    return `草稿 ${id.slice(6, 14)}`;
  }
  return id;
}

function computeLifecycleState(sourcePresent, summary) {
  if (!sourcePresent) return 'deleted_by_host';
  if (summary?.archived === true) return 'archived_by_host';
  if (summary?.killed === true) return 'killed';
  if (
    summary?.not_fully_idle === true ||
    /RUNNING|ACTIVE|IN_PROGRESS|WAITING/i.test(String(summary?.status || ''))
  ) {
    return 'active';
  }
  return 'idle';
}

function buildAccountSegments(steps, accountLabelById) {
  if (!Array.isArray(steps) || steps.length === 0) return [];
  const valid = steps
    .filter(s => s && !s.is_fork_deduped)
    .slice()
    .sort((a, b) => toInt(a.step_index ?? a.step_idx, 0) - toInt(b.step_index ?? b.step_idx, 0));
  if (valid.length === 0) return [];

  const segments = [];
  let cur = null;
  for (const s of valid) {
    const stepIdx = toInt(s.step_index ?? s.step_idx, 0);
    const tsMs = toInt(s.ts_ms, 0);
    const accId = typeof s.account_id === 'string' && s.account_id.trim()
      ? s.account_id.trim()
      : 'unattributed';
    const fpShort = typeof s.fp_short === 'string' && s.fp_short.trim()
      ? s.fp_short.trim().slice(0, 8)
      : (typeof s.fp_hash === 'string' && s.fp_hash.trim() ? s.fp_hash.trim().slice(0, 8) : null);
    const tok = toInt(s.total_tokens, 0);
    const cost = isFiniteNum(s.cost_usd_est) ? Math.max(0, s.cost_usd_est) : 0;

    if (!cur || cur.account_id !== accId) {
      if (cur) {
        cur.cost_usd_est = roundNum(cur.cost_usd_est, 6);
        segments.push(cur);
      }
      cur = {
        segment_index: segments.length,
        account_id: accId,
        account_label: resolveAccountLabel(accId, accountLabelById),
        fp_short: fpShort,
        start_step_idx: stepIdx,
        end_step_idx: stepIdx,
        start_ts_ms: tsMs,
        end_ts_ms: tsMs,
        steps_count: 1,
        total_tokens: tok,
        cost_usd_est: cost,
      };
    } else {
      cur.end_step_idx = stepIdx;
      if (tsMs > 0 && (cur.start_ts_ms <= 0 || tsMs < cur.start_ts_ms)) cur.start_ts_ms = tsMs;
      if (tsMs > cur.end_ts_ms) cur.end_ts_ms = tsMs;
      if (!cur.fp_short && fpShort) cur.fp_short = fpShort;
      cur.steps_count += 1;
      cur.total_tokens += tok;
      cur.cost_usd_est += cost;
    }
  }
  if (cur) {
    cur.cost_usd_est = roundNum(cur.cost_usd_est, 6);
    segments.push(cur);
  }
  return segments;
}

function computeAccountIds(segments) {
  if (!Array.isArray(segments) || segments.length === 0) return ['unattributed'];
  const out = [];
  const seen = new Set();
  for (const seg of segments) {
    const id = seg.account_id || 'unattributed';
    if (!seen.has(id)) {
      seen.add(id);
      out.push(id);
    }
  }
  return out.length > 0 ? out : ['unattributed'];
}

function computeDominantAccountId(segments) {
  if (!Array.isArray(segments) || segments.length === 0) return 'unattributed';
  const totals = new Map();
  const order = [];
  for (const seg of segments) {
    const id = seg.account_id || 'unattributed';
    if (!totals.has(id)) {
      totals.set(id, 0);
      order.push(id);
    }
    totals.set(id, totals.get(id) + toInt(seg.total_tokens, 0));
  }
  let bestId = order[0];
  let bestTokens = totals.get(bestId) ?? 0;
  for (let i = 1; i < order.length; i += 1) {
    const id = order[i];
    const tok = totals.get(id) ?? 0;
    if (tok > bestTokens) {
      bestId = id;
      bestTokens = tok;
    }
  }
  return bestId || 'unattributed';
}

function buildAccountSwitchEvents(steps) {
  if (!Array.isArray(steps) || steps.length === 0) return [];
  const valid = steps
    .filter(s => s && !s.is_fork_deduped)
    .slice()
    .sort((a, b) => toInt(a.step_idx ?? a.step_index, 0) - toInt(b.step_idx ?? b.step_index, 0));
  const events = [];
  let prevAcc = null;
  for (const s of valid) {
    const accId = typeof s.account_id === 'string' && s.account_id.trim()
      ? s.account_id.trim()
      : 'unattributed';
    if (prevAcc !== null && accId !== prevAcc) {
      events.push({
        event_type: 'account_switched',
        step_idx: toInt(s.step_idx ?? s.step_index, -1),
        ts_ms: toInt(s.ts_ms, 0),
        event_key: `${prevAcc}->${accId}`,
        detail: { from_account_id: prevAcc, to_account_id: accId },
      });
    }
    prevAcc = accId;
  }
  return events;
}

function buildModelSwitchEvents(steps) {
  if (!Array.isArray(steps) || steps.length === 0) return [];
  const valid = steps
    .filter(s => s && !s.is_fork_deduped)
    .slice()
    .sort((a, b) => toInt(a.step_idx ?? a.step_index, 0) - toInt(b.step_idx ?? b.step_index, 0));
  const events = [];
  let prevModel = null;
  let prevDisplay = '';
  let prevRole = '';
  for (const s of valid) {
    const modelId = safeModelKey(s.model_id || 'unknown');
    const modelDisplay = safeFormatModel(modelId, s.model_display || '');
    const currRole = normalizeRoleValue(s.orchestrator_role);
    if (prevModel !== null && modelId !== prevModel) {
      const isOrchestratorHandoff =
        (prevRole === 'planner' && currRole === 'executor') ||
        (prevRole === 'executor' && currRole === 'planner');
      events.push({
        event_type: 'model_switched',
        step_idx: toInt(s.step_idx ?? s.step_index, -1),
        ts_ms: toInt(s.ts_ms, 0),
        event_key: `${prevModel}->${modelId}`,
        detail: {
          from_model: prevModel,
          from_display: prevDisplay || safeFormatModel(prevModel),
          to_model: modelId,
          to_display: modelDisplay || safeFormatModel(modelId),
          is_orchestrator_handoff: isOrchestratorHandoff,
          ...(isOrchestratorHandoff ? { from_role: prevRole, to_role: currRole } : {}),
        },
      });
    }
    prevModel = modelId;
    prevDisplay = modelDisplay;
    prevRole = currRole;
  }
  return events;
}

function fmtCompactTokensShort(n) {
  const val = toInt(n, 0);
  if (val >= 1_000_000) return `${(val / 1_000_000).toFixed(2)}M`;
  if (val >= 1_000) return `${(val / 1_000).toFixed(1)}K`;
  return String(val);
}

function formatAccountRefLabel(rawId, accountLabelById) {
  const id = typeof rawId === 'string' ? rawId.trim() : '';
  if (!id || id === 'unattributed') return '未归属';
  if (accountLabelById instanceof Map && accountLabelById.has(id)) {
    const label = accountLabelById.get(id);
    if (typeof label === 'string' && label.trim()) return safeSanitizeText(label, 32);
  }
  if (id.startsWith('draft:')) {
    return `待认领 · ${safeSanitizeText(id.slice(6, 14).toLowerCase(), 16)}`;
  }
  return safeSanitizeText(id, 32);
}

function formatLifecycleEventSummary(eventType, detail, accountLabelById) {
  const d = detail && typeof detail === 'object' ? detail : {};
  switch (eventType) {
    case 'created':
      return '创建对话并首次入账';
    case 'forked':
      return '分支分叉自父对话（已去重）';
    case 'killed':
      return '会话被中断或强停';
    case 'archived_by_host':
      return '已被反重力归档';
    case 'restored_by_host':
      return '已从归档或删除状态恢复';
    case 'deleted_by_host':
      return '源库已被反重力删除，自有账本保留';
    case 'compacted': {
      const before = toInt(d.before_tokens, 0);
      const after = toInt(d.after_tokens, 0);
      const freedPct = isFiniteNum(Number(d.freed_pct)) ? roundNum(Number(d.freed_pct), 1) : 0;
      if (before > 0) {
        return `上下文压缩：${fmtCompactTokensShort(before)} → ${fmtCompactTokensShort(after)}（释放 ${freedPct}%）`;
      }
      return '触发上下文压缩';
    }
    case 'model_switched': {
      const fromM = safeSanitizeText(d.from_display || d.from_model || '未知模型', 32);
      const toM = safeSanitizeText(d.to_display || d.to_model || '未知模型', 32);
      if (d.is_orchestrator_handoff) {
        return `编排交接：${fromM} → ${toM}`;
      }
      return `切换模型：${fromM} → ${toM}`;
    }
    case 'account_switched': {
      const fromA = formatAccountRefLabel(d.from_account_id, accountLabelById);
      const toA = formatAccountRefLabel(d.to_account_id, accountLabelById);
      return `账号切换：${fromA} → ${toA}`;
    }
    default:
      return safeSanitizeText(eventType, 32) || '状态变更';
  }
}

function parseLifecycleEvents(rawRows, accountLabelById = null) {
  if (!Array.isArray(rawRows)) return [];
  return rawRows.map(row => {
    let detail = {};
    if (typeof row?.detail_json === 'string' && row.detail_json.trim()) {
      try {
        const parsed = JSON.parse(row.detail_json);
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          detail = parsed;
        }
      } catch {
        detail = {};
      }
    }
    const eventType = String(row?.event_type || '');
    const rawStepIdx = toSignedInt(row?.step_idx, -1);
    return {
      event_type: eventType,
      ts_ms: toInt(row?.ts_ms, 0),
      step_idx: rawStepIdx >= 0 ? rawStepIdx : null,
      event_key: typeof row?.event_key === 'string' ? row.event_key : '',
      summary: formatLifecycleEventSummary(eventType, detail, accountLabelById),
      detail,
    };
  });
}

function buildStepSeries(turns, steps) {
  const turnByStep = new Map();
  if (Array.isArray(turns)) {
    for (const t of turns) {
      const turnNum = toInt(t?.turn_number, 0);
      if (!Array.isArray(t?.steps)) continue;
      for (const st of t.steps) {
        const idx = toInt(st?.step_index ?? st?.step_idx, -1);
        if (idx >= 0) turnByStep.set(idx, turnNum);
      }
    }
  }
  const valid = (Array.isArray(steps) ? steps : [])
    .filter(s => s && !s.is_fork_deduped)
    .slice()
    .sort((a, b) => toInt(a.step_index ?? a.step_idx, 0) - toInt(b.step_index ?? b.step_idx, 0));

  return valid.map((s, idx) => {
    const stepIdx = toInt(s.step_index ?? s.step_idx, 0);
    const cacheDenom = toInt(s.fresh_input, 0) + toInt(s.cache_write, 0) + toInt(s.cache_read, 0);
    const hitRate = isFiniteNum(s.cache_hit_rate)
      ? roundNum(s.cache_hit_rate, 2)
      : (cacheDenom > 0 ? roundNum((toInt(s.cache_read, 0) / cacheDenom) * 100, 2) : 0.0);
    return {
      step_idx: stepIdx,
      turn_number: turnByStep.has(stepIdx) ? turnByStep.get(stepIdx) : (idx + 1),
      ts_ms: toInt(s.ts_ms, 0),
      account_id: typeof s.account_id === 'string' && s.account_id.trim() ? s.account_id.trim() : 'unattributed',
      model_display: safeSanitizeText(s.model_display || 'Unknown', 64),
      context_tokens: toInt(s.context_tokens, 0),
      cache_hit_rate: hitRate,
      ttft_ms: toNullableNum(s.ttft_ms, 1),
      tps_e2e: toNullableNum(s.tps_e2e, 2),
      tps_decode: toNullableNum(s.tps_decode, 2),
      compacted: Boolean(s.compacted),
      cache_bust: CACHE_BUST_EVENTS.has(s.cache_event),
    };
  });
}

function stripInternalStepFields(step) {
  const fpShort = typeof step.fp_short === 'string' && step.fp_short.trim()
    ? step.fp_short.trim().slice(0, 8)
    : (typeof step.fp_hash === 'string' && step.fp_hash.trim() ? step.fp_hash.trim().slice(0, 8) : null);
  return {
    step_index: step.step_index,
    ts_ms: step.ts_ms,
    model_id: step.model_id,
    model_display: step.model_display,
    model_effort: normalizeEffortValue(step.model_effort) || '',
    orchestrator_role: normalizeRoleValue(step.orchestrator_role) || '',
    fresh_input: step.fresh_input,
    cache_write: step.cache_write,
    cache_read: step.cache_read,
    visible_output: step.visible_output,
    thinking: step.thinking,
    billed_output: step.billed_output,
    total_tokens: step.total_tokens,
    context_tokens: step.context_tokens,
    delta_context: step.delta_context,
    ttft_ms: step.ttft_ms,
    decode_ms: step.decode_ms,
    latency_ms: step.latency_ms,
    tps_e2e: step.tps_e2e,
    tps_decode: step.tps_decode,
    speed_regime_used: step.speed_regime_used,
    filter_reason: step.filter_reason,
    cache_event: step.cache_event,
    cache_cause_label: step.cache_cause_label,
    wasted_tokens_est: step.wasted_tokens_est,
    account_id: typeof step.account_id === 'string' && step.account_id.trim() ? step.account_id.trim() : 'unattributed',
    fp_short: fpShort,
  };
}

function normalizeTurns(rawTurns, normalizedSteps) {
  const stepByIdx = new Map();
  for (const s of normalizedSteps) {
    stepByIdx.set(s.step_index, s);
  }

  if (Array.isArray(rawTurns) && rawTurns.length > 0) {
    return rawTurns.map((t, idx) => {
      const turnSteps = Array.isArray(t?.steps)
        ? t.steps.map(st => {
            const idxKey = toInt(st?.step_index ?? st?.idx, -1);
            const matched = stepByIdx.get(idxKey);
            if (matched) {
              return {
                ...stripInternalStepFields(matched),
                cache_event: st?.cache_event ?? matched.cache_event,
                cache_cause_label: st?.cache_cause_label ? safeSanitizeText(st.cache_cause_label, 48) : matched.cache_cause_label,
                wasted_tokens_est: toInt(st?.wasted_tokens_est, matched.wasted_tokens_est),
                delta_context: toSignedInt(st?.delta_context, matched.delta_context),
              };
            }
            return stripInternalStepFields(normalizeStep(st, null, t?.ts_ms || Date.now(), []));
          })
        : [];
      const firstTs = turnSteps.length > 0 ? turnSteps[0].ts_ms : 0;
      return {
        turn_number: toInt(t?.turn_number ?? t?.turn, idx + 1),
        prompt_title: safeSanitizeText(t?.prompt_title ?? t?.title ?? `Turn ${idx + 1}`, 64) || `Turn ${idx + 1}`,
        ts_ms: isFiniteNum(Number(t?.ts_ms)) && Number(t.ts_ms) > 0 ? Math.floor(Number(t.ts_ms)) : firstTs,
        steps: turnSteps,
      };
    });
  }

  // Fallback: group steps into single-step turns when no transcript turns exist.
  return normalizedSteps.map((s, idx) => ({
    turn_number: idx + 1,
    prompt_title: `Turn ${idx + 1}`,
    ts_ms: s.ts_ms,
    steps: [stripInternalStepFields(s)],
  }));
}

function normalizeCompactions(rawCompactions) {
  if (!Array.isArray(rawCompactions)) return [];
  return rawCompactions.map(c => ({
    step_index: toInt(c?.step_index, 0),
    ts_ms: toInt(c?.ts_ms, 0),
    before_tokens: toInt(c?.before_tokens, 0),
    after_tokens: toInt(c?.after_tokens, 0),
    freed_tokens: toInt(c?.freed_tokens, 0),
    freed_pct: roundNum(c?.freed_pct ?? 0, 2),
    summary_tokens: toInt(c?.summary_tokens, 0),
    recovery_turns: toNullableNum(c?.recovery_turns, 1),
  }));
}

function scanConversationFiles(convDir, brainDir) {
  const results = [];
  if (!convDir || !fs.existsSync(convDir)) return results;
  let entries = [];
  try {
    entries = fs.readdirSync(convDir, { withFileTypes: true });
  } catch {
    return results;
  }

  for (const entry of entries) {
    if (!entry.isFile()) continue;
    const name = entry.name;
    if (!name.endsWith('.db')) continue;
    if (name === 'conversation_summaries.db') continue;
    const sessionId = name.slice(0, -3);
    if (!sessionId) continue;

    const dbPath = path.join(convDir, name);
    let dbStat = null;
    try {
      dbStat = fs.statSync(dbPath);
    } catch {
      continue;
    }

    let walMtimeMs = 0;
    let walSizeBytes = 0;
    try {
      const walStat = fs.statSync(`${dbPath}-wal`);
      if (walStat.isFile()) {
        walMtimeMs = walStat.mtimeMs;
        walSizeBytes = walStat.size;
      }
    } catch {
      // WAL file optional.
    }

    const transcriptPath = path.join(brainDir, sessionId, '.system_generated', 'logs', 'transcript.jsonl');
    let transcriptMtimeMs = 0;
    let transcriptSizeBytes = 0;
    let transcriptExists = false;
    try {
      const trStat = fs.statSync(transcriptPath);
      if (trStat.isFile()) {
        transcriptExists = true;
        transcriptMtimeMs = trStat.mtimeMs;
        transcriptSizeBytes = trStat.size;
      }
    } catch {
      // Transcript optional.
    }

    results.push({
      sessionId,
      dbPath,
      dbMtimeMs: dbStat.mtimeMs,
      dbSizeBytes: dbStat.size,
      walMtimeMs,
      walSizeBytes,
      transcriptPath: transcriptExists ? transcriptPath : null,
      transcriptMtimeMs,
      transcriptSizeBytes,
    });
  }
  return results;
}

function safeLoadSummariesWithStatus(summariesDbPath) {
  if (!summariesDbPath || !fs.existsSync(summariesDbPath)) {
    return { summaries: new Map(), summariesOk: false, ftsOk: false };
  }
  try {
    const res = loadConversationSummariesWithStatus(summariesDbPath);
    if (res && res.summaries instanceof Map) {
      return {
        summaries: res.summaries,
        summariesOk: Boolean(res.summariesOk),
        ftsOk: Boolean(res.ftsOk),
      };
    }
  } catch {
    // Summaries DB optional or temporarily locked.
  }
  return { summaries: new Map(), summariesOk: false, ftsOk: false };
}

function safeParseWorkspace(summary) {
  if (!summary || typeof summary !== 'object') return '';
  if (typeof summary.workspace === 'string' && summary.workspace.trim()) {
    return safeSanitizeText(summary.workspace, 48);
  }
  const rawUris = summary.workspace_uris ?? summary.workspaceUris ?? summary.workspace_uri ?? '';
  if (!rawUris) return '';
  try {
    const parsed = parseWorkspaceLabel(rawUris);
    if (typeof parsed === 'string' && parsed.trim()) {
      return safeSanitizeText(parsed, 48);
    }
  } catch { /* fallback */ }
  return '';
}

function applyStepDiagnosticsFromContext(steps, contextRes) {
  if (!contextRes || typeof contextRes !== 'object') return;
  const diagByStep = new Map();
  const diagList = [];
  if (Array.isArray(contextRes.turns)) {
    for (const turn of contextRes.turns) {
      if (!Array.isArray(turn?.steps)) continue;
      for (const st of turn.steps) {
        diagList.push(st);
        const idx = toInt(st?.step_index ?? st?.idx, -1);
        if (idx >= 0) diagByStep.set(idx, st);
      }
    }
  }
  if (Array.isArray(contextRes.step_diagnostics)) {
    for (const st of contextRes.step_diagnostics) {
      const idx = toInt(st?.step_index ?? st?.idx, -1);
      if (idx >= 0) diagByStep.set(idx, st);
    }
  }
  const hasAnyExact = steps.some(s => diagByStep.has(s.step_index));
  for (let i = 0; i < steps.length; i += 1) {
    const step = steps[i];
    const diag = hasAnyExact ? diagByStep.get(step.step_index) : diagList[i];
    if (!diag) continue;
    if ((step.ts_ms === null || step.ts_ms === undefined || step.ts_ms <= 0) && isFiniteNum(diag.ts_ms) && diag.ts_ms > 0) {
      step.ts_ms = Math.floor(diag.ts_ms);
    }
    if (typeof diag.cache_event === 'string' && diag.cache_event) step.cache_event = diag.cache_event;
    if (typeof diag.cache_cause_label === 'string' && diag.cache_cause_label) {
      step.cache_cause_label = safeSanitizeText(diag.cache_cause_label, 48);
    }
    step.wasted_tokens_est = toInt(diag.wasted_tokens_est, step.wasted_tokens_est);
    step.delta_context = toSignedInt(diag.delta_context, step.delta_context);
  }
}

function parseAndAnalyzeSingleSession(fileInfo, config, nowMs, priorObservations = []) {
  let parsed = null;
  try {
    parsed = parseSessionDb(fileInfo.dbPath, fileInfo.sessionId, {
      pricingOverrides: config.pricing_overrides,
    });
  } catch {
    return { skipped_locked: true };
  }

  if (!parsed || parsed.skipped_locked) {
    return { skipped_locked: true };
  }

  const rawSteps = Array.isArray(parsed.steps) ? parsed.steps : [];
  const normalizedSteps = [];
  let prevCtx = null;
  for (const rawStep of rawSteps) {
    // Preserve null ts_ms so analyzeSessionTranscript can reconcile exact transcript created_at timestamps.
    const ns = normalizeStep(rawStep, prevCtx, null, config.pricing_overrides);
    normalizedSteps.push(ns);
    prevCtx = ns.context_tokens;
  }

  const lastStep = normalizedSteps.length > 0 ? normalizedSteps[normalizedSteps.length - 1] : null;
  const modelId = safeModelKey(parsed.model_id || lastStep?.model_id || 'unknown');
  const modelDisplay = safeFormatModel(modelId, parsed.model_display || lastStep?.model_display || '');
  const limits = parsed.limits && typeof parsed.limits === 'object'
    ? {
        effective_limit: toInt(parsed.limits.effective_limit, 256_000),
        auto_compact_limit: toInt(parsed.limits.auto_compact_limit, 512_000),
        model_window_limit: toInt(parsed.limits.model_window_limit, 1_000_000),
        limit_source: String(parsed.limits.limit_source || 'default'),
      }
    : safeInferLimits(modelId);

  let analysis = null;
  try {
    analysis = analyzeSessionTranscript({
      sessionId: fileInfo.sessionId,
      transcriptPath: fileInfo.transcriptPath,
      dbSteps: normalizedSteps,
      modelId,
      modelDisplay,
      limits,
      compactWarnPct: config.compact_warn_pct,
      ttlWarnSec: config.ttl_warn_sec,
      nowMs,
      priorObservations,
    });
  } catch {
    analysis = null;
  }

  applyStepDiagnosticsFromContext(normalizedSteps, analysis);

  // Only fall back to dbMtimeMs for steps that STILL lack a timestamp after transcript reconciliation.
  const fallbackStepTsMs = Math.floor(fileInfo.dbMtimeMs);
  for (const step of normalizedSteps) {
    if (!isFiniteNum(step.ts_ms) || step.ts_ms <= 0) {
      step.ts_ms = fallbackStepTsMs;
    }
  }

  const currentTokens = lastStep ? lastStep.context_tokens : 0;
  const contextBreakdown = normalizeActiveContext(analysis?.context_breakdown, {
    session_id: fileInfo.sessionId,
    model_id: modelId,
    model_display: modelDisplay,
    current_tokens: currentTokens,
    ...limits,
  });

  const turns = normalizeTurns(analysis?.turns, normalizedSteps);
  const compactions = normalizeCompactions(analysis?.compactions);
  const rawDiag = analysis?.cache_diagnostics && typeof analysis.cache_diagnostics === 'object'
    ? analysis.cache_diagnostics
    : makeEmptyCacheDiagnostics();
  const ttlObservations = Array.isArray(analysis?.ttl_observations) ? analysis.ttl_observations : [];
  const rawParentRefs = parsed.parent_references ?? parsed.parent_ref_uuids ?? [];

  const lastStepTs = lastStep ? lastStep.ts_ms : Math.floor(fileInfo.dbMtimeMs);
  const sessionMeta = {
    session_id: fileInfo.sessionId,
    disk_bytes: toInt(parsed.disk_bytes ?? fileInfo.dbSizeBytes, fileInfo.dbSizeBytes),
    last_modified_ms: Math.max(Math.floor(fileInfo.dbMtimeMs), lastStepTs),
    is_fork_deduped: Boolean(parsed.is_fork_deduped),
    model_id: modelId,
    model_display: modelDisplay,
    parent_ref_uuids: Array.isArray(rawParentRefs) ? rawParentRefs.filter(u => typeof u === 'string') : [],
    turns_count: turns.length,
    current_context: contextBreakdown.current_tokens || currentTokens,
    last_step_ts_ms: lastStepTs,
  };

  const contextPayload = {
    context_breakdown: contextBreakdown,
    cache_diagnostics: {
      ttl_expired: toInt(rawDiag.ttl_expired, 0),
      likely_ttl_expired: toInt(rawDiag.likely_ttl_expired, 0),
      evicted: toInt(rawDiag.evicted, 0),
      prefix_mutated: toInt(rawDiag.prefix_mutated, 0),
      unknown: toInt(rawDiag.unknown, 0),
      wasted_tokens_est: toInt(rawDiag.wasted_tokens_est, 0),
      survival_curve: Array.isArray(rawDiag.survival_curve) ? rawDiag.survival_curve : defaultSurvivalCurve(),
    },
    compactions,
    turns,
    ttl_observations: ttlObservations,
  };

  return {
    skipped_locked: false,
    sessionMeta,
    steps: normalizedSteps,
    contextPayload,
  };
}

function slimStepForCache(step) {
  if (!step || typeof step !== 'object') return {};
  const slim = {
    step_index: toInt(step.step_index ?? step.step_idx ?? step.idx, 0),
  };
  if (step.raw_model_id && step.raw_model_id !== step.model_id) slim.raw_model_id = step.raw_model_id;
  if (step.model_effort) slim.model_effort = step.model_effort;
  if (step.orchestrator_role) slim.orchestrator_role = step.orchestrator_role;
  if (isFiniteNum(step.gen_tokens)) slim.gen_tokens = toInt(step.gen_tokens, 0);
  if (step.is_filtered_sample) slim.is_filtered_sample = true;
  if (typeof step.cache_cause_label === 'string' && step.cache_cause_label) {
    slim.cache_cause_label = step.cache_cause_label;
  }
  if (step.kv && typeof step.kv === 'object') slim.kv = step.kv;
  return slim;
}

function hydrateRecordSteps(ledgerRows, cachedSteps, fallbackAccountId = 'unattributed', validAccountIds = null) {
  const cachedByIdx = new Map();
  if (Array.isArray(cachedSteps)) {
    for (const st of cachedSteps) {
      if (!st || typeof st !== 'object') continue;
      cachedByIdx.set(toInt(st.step_index ?? st.step_idx ?? st.idx, -1), st);
    }
  }
  const hasValidSet = validAccountIds instanceof Set;
  const normalizeReadOnlyAcc = (rawId) => {
    const id = typeof rawId === 'string' && rawId.trim() ? rawId.trim() : 'unattributed';
    if (id === 'unattributed' || id.startsWith('draft:')) return id;
    if (hasValidSet && !validAccountIds.has(id)) return 'unattributed';
    return id;
  };

  if (Array.isArray(ledgerRows) && ledgerRows.length > 0) {
    return ledgerRows.map(row => {
      const stepIdx = toInt(row.step_idx, 0);
      const cached = cachedByIdx.get(stepIdx);
      const accId = normalizeReadOnlyAcc(row.account_id);
      const fpHash = typeof row.fp_hash === 'string' && row.fp_hash.trim()
        ? row.fp_hash.trim().toLowerCase()
        : null;
      const freshInput = toInt(row.fresh_input, 0);
      const cacheWrite = toInt(row.cache_write, 0);
      const cacheRead = toInt(row.cache_read, 0);
      const visibleOutput = toInt(row.visible_output, 0);
      const thinking = toInt(row.thinking, 0);
      const billedOutput = toInt(row.billed_output, visibleOutput + thinking);
      const totalTokens = toInt(row.total_tokens, freshInput + cacheWrite + cacheRead + visibleOutput + thinking);
      const cacheDenom = freshInput + cacheWrite + cacheRead;
      const cacheHitRate = isFiniteNum(row.cache_hit_rate)
        ? roundNum(row.cache_hit_rate, 2)
        : (cacheDenom > 0 ? roundNum((cacheRead / cacheDenom) * 100, 2) : 0.0);
      const rawModelId = cached?.raw_model_id || String(row.model_id || 'unknown');
      const modelId = safeModelKey(row.model_id || rawModelId || 'unknown');
      const modelDisplay = safeFormatModel(modelId, row.model_display);
      const modelEffort =
        normalizeEffortValue(row.model_effort) ||
        normalizeEffortValue(cached?.model_effort) ||
        extractModelEffort(rawModelId) ||
        extractModelEffort(row.model_id) ||
        '';
      const orchestratorRole =
        normalizeRoleValue(row.orchestrator_role) ||
        normalizeRoleValue(cached?.orchestrator_role) ||
        detectOrchestratorRole(rawModelId, row.model_id, cached?.kv ?? null) ||
        '';
      return {
        step_index: stepIdx,
        ts_ms: toInt(row.ts_ms, 0),
        raw_model_id: rawModelId,
        model_id: modelId,
        model_display: modelDisplay,
        model_effort: modelEffort,
        orchestrator_role: orchestratorRole,
        fresh_input: freshInput,
        cache_write: cacheWrite,
        cache_read: cacheRead,
        visible_output: visibleOutput,
        thinking,
        billed_output: billedOutput,
        total_tokens: totalTokens,
        gen_tokens: cached && isFiniteNum(cached.gen_tokens) ? toInt(cached.gen_tokens, visibleOutput + thinking) : (visibleOutput + thinking),
        context_tokens: toInt(row.context_tokens, cacheDenom),
        delta_context: toSignedInt(row.delta_context, 0),
        cache_hit_rate: cacheHitRate,
        ttft_ms: toNullableNum(row.ttft_ms, 1),
        decode_ms: toNullableNum(row.decode_ms, 1),
        latency_ms: toNullableNum(row.latency_ms, 1),
        tps_e2e: toNullableNum(row.tps_e2e, 2),
        tps_decode: toNullableNum(row.tps_decode, 2),
        speed_regime_used: typeof row.speed_regime_used === 'string' && row.speed_regime_used ? row.speed_regime_used : null,
        filter_reason: typeof row.filter_reason === 'string' && row.filter_reason ? row.filter_reason : null,
        is_filtered_sample: Boolean(cached?.is_filtered_sample || row.filter_reason),
        cache_event: typeof row.cache_event === 'string' && row.cache_event ? row.cache_event : null,
        cache_cause_label: typeof cached?.cache_cause_label === 'string' ? safeSanitizeText(cached.cache_cause_label, 48) : null,
        compacted: Boolean(Number(row.compacted) !== 0),
        wasted_tokens_est: toInt(row.wasted_tokens_est, 0),
        is_fork_deduped: Boolean(Number(row.is_fork_deduped) !== 0),
        account_id: accId,
        fp_hash: fpHash,
        fp_short: fpHash ? fpHash.slice(0, 8) : null,
        attr_source: typeof row.attr_source === 'string' && row.attr_source ? row.attr_source : 'historical_unattributed',
        cost_usd_est: Math.max(0, isFiniteNum(row.cost_usd_est) ? row.cost_usd_est : 0),
        cache_saved_usd_est: Math.max(0, isFiniteNum(row.cache_saved_usd_est) ? row.cache_saved_usd_est : 0),
      };
    });
  }

  // Fallback only for unmigrated v1 DBs opened strictly read-only during lock busy.
  const fbAcc = normalizeReadOnlyAcc(fallbackAccountId);
  return (Array.isArray(cachedSteps) ? cachedSteps : []).map(st => {
    const rawModelId = String(st?.raw_model_id ?? st?.model_id ?? 'unknown');
    const modelId = safeModelKey(st?.model_id || rawModelId || 'unknown');
    const modelDisplay = safeFormatModel(modelId, st?.model_display || '');
    const modelEffort =
      normalizeEffortValue(st?.model_effort) ||
      extractModelEffort(rawModelId) ||
      extractModelEffort(st?.model_id) ||
      '';
    const orchestratorRole =
      normalizeRoleValue(st?.orchestrator_role) ||
      detectOrchestratorRole(rawModelId, st?.model_id, st?.kv ?? null) ||
      '';
    return {
      ...st,
      raw_model_id: rawModelId,
      model_id: modelId,
      model_display: modelDisplay,
      model_effort: modelEffort,
      orchestrator_role: orchestratorRole,
      account_id: typeof st.account_id === 'string' && st.account_id.trim() ? normalizeReadOnlyAcc(st.account_id) : fbAcc,
      fp_hash: typeof st.fp_hash === 'string' && st.fp_hash.trim() ? st.fp_hash.trim().toLowerCase() : null,
      fp_short: typeof st.fp_hash === 'string' && st.fp_hash.trim() ? st.fp_hash.trim().slice(0, 8) : null,
      attr_source: typeof st.attr_source === 'string' && st.attr_source ? st.attr_source : 'historical_unattributed',
      compacted: Boolean(st.compacted),
      cache_hit_rate: isFiniteNum(st.cache_hit_rate)
        ? roundNum(st.cache_hit_rate, 2)
        : (((toInt(st.fresh_input, 0) + toInt(st.cache_write, 0) + toInt(st.cache_read, 0)) > 0)
            ? roundNum((toInt(st.cache_read, 0) / (toInt(st.fresh_input, 0) + toInt(st.cache_write, 0) + toInt(st.cache_read, 0))) * 100, 2)
            : 0.0),
    };
  });
}

function hydrateCachedRow(row, ledgerRows, fallbackAccountId, annotation, accountLabelById, validAccountIds = null) {
  let sessionMeta = {};
  let cachedSteps = [];
  let contextPayload = {};
  try { sessionMeta = JSON.parse(row.session_json || '{}'); } catch { sessionMeta = {}; }
  try { cachedSteps = JSON.parse(row.steps_json || '[]'); } catch { cachedSteps = []; }
  try { contextPayload = JSON.parse(row.context_json || '{}'); } catch { contextPayload = {}; }
  if (sessionMeta && typeof sessionMeta === 'object' && sessionMeta.model_id) {
    sessionMeta.model_id = safeModelKey(sessionMeta.model_id);
    sessionMeta.model_display = safeFormatModel(sessionMeta.model_id, sessionMeta.model_display);
  }
  const steps = hydrateRecordSteps(ledgerRows, cachedSteps, fallbackAccountId, validAccountIds);
  const segments = buildAccountSegments(steps, accountLabelById);
  const accountId = steps.some(s => !s.is_fork_deduped)
    ? computeDominantAccountId(segments)
    : (typeof fallbackAccountId === 'string' && fallbackAccountId.trim() ? fallbackAccountId.trim() : 'unattributed');
  const sourcePresent = row.source_present === undefined ? true : Number(row.source_present) !== 0;
  const lifecycleState = !sourcePresent
    ? 'deleted_by_host'
    : (typeof row.lifecycle_state === 'string' && row.lifecycle_state ? row.lifecycle_state : 'idle');
  return {
    session_id: row.session_id,
    short_code: String(row.session_id).slice(0, 8).toLowerCase(),
    account_id: accountId,
    account_ids: computeAccountIds(segments),
    account_segments: segments,
    source_present: sourcePresent,
    lifecycle_state: lifecycleState,
    project_id: typeof row.project_id === 'string' ? row.project_id : '',
    archived_at_ms: row.archived_at_ms ?? null,
    deleted_detected_at_ms: row.deleted_detected_at_ms ?? null,
    annotation: normalizeAnnotation(annotation),
    sessionMeta,
    steps,
    contextPayload,
  };
}

function getRecursiveDescendantIds(sessionId, recordsById) {
  const rootId = typeof sessionId === 'string' ? sessionId.trim() : '';
  if (!rootId || !(recordsById instanceof Map)) return [];
  const visited = new Set([rootId]);
  const queue = [rootId];
  const descendants = [];
  while (queue.length > 0) {
    const curId = queue.shift();
    const curRec = recordsById.get(curId);
    if (!curRec || !Array.isArray(curRec.child_session_ids)) continue;
    for (const cid of curRec.child_session_ids) {
      if (typeof cid !== 'string' || !cid || visited.has(cid)) continue;
      if (!recordsById.has(cid)) continue;
      visited.add(cid);
      descendants.push(cid);
      queue.push(cid);
    }
  }
  return descendants;
}

function attachSummariesAndHierarchy(records, summariesMap, accountLabelById, { summariesOk = true, ftsOk = true } = {}) {
  // Attach title, workspace, project metadata, agent_name from conversation_summaries.db
  // with fallback to saved sessionMeta values for soft-archived (`deleted_by_host`) sessions.
  for (const rec of records) {
    const sum = summariesMap.get(rec.session_id) || null;
    rec.short_code = String(rec.session_id || '').slice(0, 8).toLowerCase();
    rec.title = safeSanitizeText(
      sum?.title ||
      rec.sessionMeta?.saved_title ||
      rec.contextPayload?.turns?.[0]?.prompt_title ||
      rec.session_id.slice(0, 12),
      64,
    ) || rec.session_id.slice(0, 12);
    rec.workspace = safeParseWorkspace(sum) || safeSanitizeText(rec.sessionMeta?.saved_workspace || '', 48);
    rec.project_id = safeSanitizeText(sum?.project_id || rec.project_id || rec.sessionMeta?.saved_project_id || '', 64);
    rec.project_label = safeSanitizeText(
      sum?.project_label ||
      rec.sessionMeta?.saved_project_label ||
      rec.workspace ||
      (rec.project_id ? rec.project_id.slice(0, 8) : ''),
      64,
    );
    if (!rec.source_present) {
      rec.lifecycle_state = 'deleted_by_host';
    } else if (summariesOk && sum) {
      if (!ftsOk && rec.lifecycle_state === 'archived_by_host') {
        rec.lifecycle_state = 'archived_by_host';
      } else {
        rec.lifecycle_state = computeLifecycleState(true, sum);
      }
    }
    if (!Array.isArray(rec.account_segments)) {
      rec.account_segments = buildAccountSegments(rec.steps, accountLabelById);
      rec.account_ids = computeAccountIds(rec.account_segments);
      if (rec.steps.some(s => !s.is_fork_deduped)) {
        rec.account_id = computeDominantAccountId(rec.account_segments);
      }
    }
    rec.agent_name = safeSanitizeText(sum?.agent_name || '', 32);
    const rawParent = sum?.parent_session_id ?? sum?.parent_conversation_id ?? rec.sessionMeta?.saved_parent_session_id ?? '';
    rec.summary_parent_id = typeof rawParent === 'string' && rawParent.trim()
      ? rawParent.trim()
      : null;
    rec.parent_session_id = null;
    rec.subagent_count = 0;
    rec.child_session_ids = [];
  }

  // Call S1 buildSubagentHierarchy(sessionsList, summariesMap, parentRefMap)
  const recordById = new Map(records.map(r => [r.session_id, r]));
  const parentRefMap = new Map();
  const hierarchyInput = records.map(r => {
    const refs = Array.isArray(r.sessionMeta?.parent_ref_uuids) ? r.sessionMeta.parent_ref_uuids : [];
    if (refs.length > 0) parentRefMap.set(r.session_id, refs);
    return {
      session_id: r.session_id,
      parent_session_id: r.summary_parent_id,
      agent_name: r.agent_name,
      model_id: r.sessionMeta?.model_id || '',
      model_display: r.sessionMeta?.model_display || '',
      turns_count: r.sessionMeta?.turns_count || 0,
    };
  });

  let usedHierarchyHelper = false;
  try {
    if (typeof buildSubagentHierarchy === 'function') {
      const res = buildSubagentHierarchy(hierarchyInput, summariesMap, parentRefMap);
      if (res && typeof res === 'object') {
        const parentMap = res.parentByChild instanceof Map
          ? res.parentByChild
          : (res.parentOf instanceof Map ? res.parentOf : null);
        const childrenMap = res.childrenByParent instanceof Map
          ? res.childrenByParent
          : (res.childrenOf instanceof Map ? res.childrenOf : null);
        const rolesMap = res.roleBySession instanceof Map ? res.roleBySession : null;

        if (parentMap || childrenMap) {
          usedHierarchyHelper = true;
          for (const rec of records) {
            const p = parentMap?.get(rec.session_id);
            rec.parent_session_id = typeof p === 'string' && p && p !== rec.session_id && recordById.has(p) ? p : null;
            const kids = childrenMap?.get(rec.session_id);
            if (Array.isArray(kids)) {
              rec.child_session_ids = kids
                .map(k => (typeof k === 'string' ? k : k?.session_id))
                .filter(cid => typeof cid === 'string' && cid !== rec.session_id && recordById.has(cid));
            }
            if (rolesMap && rolesMap.has(rec.session_id)) {
              rec.role = safeSanitizeText(rolesMap.get(rec.session_id), 32);
            }
          }
        }
      }
    }
  } catch {
    usedHierarchyHelper = false;
  }

  if (!usedHierarchyHelper) {
    for (const rec of records) {
      if (rec.summary_parent_id && rec.summary_parent_id !== rec.session_id && recordById.has(rec.summary_parent_id)) {
        rec.parent_session_id = rec.summary_parent_id;
      }
    }
  }

  // Ensure parent <-> children consistency and exact subagent_count.
  for (const rec of records) {
    rec.child_session_ids = Array.isArray(rec.child_session_ids) ? [...new Set(rec.child_session_ids)] : [];
  }
  for (const rec of records) {
    if (rec.parent_session_id) {
      const parent = recordById.get(rec.parent_session_id);
      if (parent && !parent.child_session_ids.includes(rec.session_id)) {
        parent.child_session_ids.push(rec.session_id);
      }
    }
  }
  for (const rec of records) {
    rec.subagent_count = rec.child_session_ids.length;
    if (!rec.role) {
      rec.role = rec.agent_name || (rec.parent_session_id ? 'subagent' : 'main');
    }
  }
}

function aggregateLedgerFromRecords(records, config, validAccountIds = null) {
  const configuredAccountIds = new Set(
    (Array.isArray(config?.accounts) ? config.accounts : [])
      .map(a => (a && typeof a.id === 'string' ? a.id.trim() : ''))
      .filter(Boolean),
  );
  const hasValidSet = validAccountIds instanceof Set;
  const isKnownAccount = (id) => configuredAccountIds.has(id) && (!hasValidSet || validAccountIds.has(id));

  const tokensByAccount = new Map();
  const costByAccount = new Map();
  const geminiTokensByAccount = new Map();
  const geminiCostByAccount = new Map();
  const thirdPartyTokensByAccount = new Map();
  const thirdPartyCostByAccount = new Map();
  const stepsByAccount = new Map();
  for (const id of configuredAccountIds) {
    tokensByAccount.set(id, 0);
    costByAccount.set(id, 0);
    geminiTokensByAccount.set(id, 0);
    geminiCostByAccount.set(id, 0);
    thirdPartyTokensByAccount.set(id, 0);
    thirdPartyCostByAccount.set(id, 0);
  }

  const unattributedSessionIds = new Set();
  let unattributedTokens = 0;
  const draftMap = new Map();

  for (const rec of records) {
    if (rec?.annotation?.exclude_from_totals) continue;
    const validSteps = Array.isArray(rec.steps) ? rec.steps.filter(s => !s.is_fork_deduped) : [];
    if (validSteps.length === 0) {
      const accId = typeof rec.account_id === 'string' && rec.account_id.trim()
        ? rec.account_id.trim()
        : 'unattributed';
      if (!isKnownAccount(accId) && !accId.startsWith('draft:')) {
        unattributedSessionIds.add(rec.session_id);
      }
      continue;
    }

    for (const s of validSteps) {
      const rawAccId = typeof s.account_id === 'string' && s.account_id.trim()
        ? s.account_id.trim()
        : 'unattributed';
      const tok = toInt(s.total_tokens, 0);
      const cost = isFiniteNum(s.cost_usd_est) ? Math.max(0, s.cost_usd_est) : 0;
      const tsMs = toInt(s.ts_ms, 0);

      if (isKnownAccount(rawAccId)) {
        tokensByAccount.set(rawAccId, (tokensByAccount.get(rawAccId) || 0) + tok);
        costByAccount.set(rawAccId, (costByAccount.get(rawAccId) || 0) + cost);
        if (classifyQuotaBucket(s.model_id || s.raw_model_id || '') === '3p') {
          thirdPartyTokensByAccount.set(rawAccId, (thirdPartyTokensByAccount.get(rawAccId) || 0) + tok);
          thirdPartyCostByAccount.set(rawAccId, (thirdPartyCostByAccount.get(rawAccId) || 0) + cost);
        } else {
          geminiTokensByAccount.set(rawAccId, (geminiTokensByAccount.get(rawAccId) || 0) + tok);
          geminiCostByAccount.set(rawAccId, (geminiCostByAccount.get(rawAccId) || 0) + cost);
        }
        if (!stepsByAccount.has(rawAccId)) stepsByAccount.set(rawAccId, []);
        stepsByAccount.get(rawAccId).push(s);
      } else if (rawAccId.startsWith('draft:')) {
        const fpHash = typeof s.fp_hash === 'string' && s.fp_hash.trim()
          ? s.fp_hash.trim().toLowerCase()
          : rawAccId.slice(6).toLowerCase();
        const shortCode = fpHash.slice(0, 8);
        const draftId = `draft:${shortCode}`;
        const key = fpHash || draftId;
        if (!draftMap.has(key)) {
          draftMap.set(key, {
            fp_hash: fpHash,
            short_code: shortCode,
            draft_id: draftId,
            steps_count: 0,
            total_tokens: 0,
            first_seen_ms: tsMs > 0 ? tsMs : 0,
            last_seen_ms: tsMs > 0 ? tsMs : 0,
          });
        }
        const entry = draftMap.get(key);
        entry.steps_count += 1;
        entry.total_tokens += tok;
        if (tsMs > 0 && (entry.first_seen_ms <= 0 || tsMs < entry.first_seen_ms)) {
          entry.first_seen_ms = tsMs;
        }
        if (tsMs > entry.last_seen_ms) {
          entry.last_seen_ms = tsMs;
        }
      } else {
        unattributedSessionIds.add(rec.session_id);
        unattributedTokens += tok;
      }
    }
  }

  const unclaimedFingerprints = [...draftMap.values()].sort(
    (a, b) => b.last_seen_ms - a.last_seen_ms || a.fp_hash.localeCompare(b.fp_hash),
  );

  return {
    tokensByAccount,
    costByAccount,
    geminiTokensByAccount,
    geminiCostByAccount,
    thirdPartyTokensByAccount,
    thirdPartyCostByAccount,
    stepsByAccount,
    unattributedSessions: unattributedSessionIds.size,
    unattributedTokens,
    unclaimedFingerprints,
  };
}

function buildAccountStatsPayload(records, config, validAccountIds, nowMs) {
  const agg = aggregateLedgerFromRecords(records, config, validAccountIds);
  const account_totals = {};
  for (const [id, tokens] of agg.tokensByAccount.entries()) {
    account_totals[id] = {
      attributed_tokens_total: Math.max(0, Math.round(tokens)),
      attributed_cost_usd_est: roundNum(agg.costByAccount.get(id) || 0, 6),
      gemini_tokens_total: Math.max(0, Math.round(agg.geminiTokensByAccount.get(id) || 0)),
      gemini_cost_usd_est: roundNum(agg.geminiCostByAccount.get(id) || 0, 6),
      third_party_tokens_total: Math.max(0, Math.round(agg.thirdPartyTokensByAccount.get(id) || 0)),
      third_party_cost_usd_est: roundNum(agg.thirdPartyCostByAccount.get(id) || 0, 6),
    };
  }
  return {
    schema_version: 2,
    updated_at_ms: Math.max(0, Math.floor(nowMs)),
    account_totals,
    unattributed_sessions: agg.unattributedSessions,
    unattributed_tokens: agg.unattributedTokens,
    unclaimed_fingerprints: agg.unclaimedFingerprints,
  };
}

function writeAccountStatsSafe(stateDir, records, config, validAccountIds, nowMs) {
  try {
    const statsPayload = buildAccountStatsPayload(records, config, validAccountIds, nowMs);
    atomicWriteJson(path.join(stateDir, ACCOUNT_STATS_FILENAME), statsPayload);
  } catch {
    // Never fail a query or mutation if sidecar write fails transiently.
  }
}

function parseAppliedManualMap(raw) {
  if (!raw || typeof raw !== 'string') return {};
  try {
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === 'object' && !Array.isArray(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

function hydrateAllFromStore(store, env, summariesInfo) {
  const summariesMap = summariesInfo?.summaries instanceof Map ? summariesInfo.summaries : summariesInfo;
  const summariesStatus = summariesInfo?.summaries instanceof Map
    ? { summariesOk: Boolean(summariesInfo.summariesOk), ftsOk: Boolean(summariesInfo.ftsOk) }
    : { summariesOk: true, ftsOk: true };
  const cachedMap = store.getAllCachedSessions();
  const attrMap = store.getAllAttributions();
  const annMap = store.getAllAnnotations();
  const allLedgerRows = store.getAllLedgerSteps();
  const ledgerBySession = new Map();
  for (const row of allLedgerRows) {
    const sid = String(row.session_id);
    if (!ledgerBySession.has(sid)) ledgerBySession.set(sid, []);
    ledgerBySession.get(sid).push(row);
  }

  const records = [];
  for (const row of cachedMap.values()) {
    const fallbackAcc = store.resolveAttributionReadOnly(
      row.session_id,
      attrMap,
      env.ledger.session_accounts,
      env.validAccountIds,
    );
    records.push(
      hydrateCachedRow(
        row,
        ledgerBySession.get(row.session_id) || [],
        fallbackAcc,
        annMap.get(row.session_id) || null,
        env.accountLabelById,
        env.validAccountIds,
      ),
    );
  }
  attachSummariesAndHierarchy(records, summariesMap, env.accountLabelById, summariesStatus);
  return records;
}

function syncAndLoadIndexLocked(
  store,
  env,
  files,
  summariesInfo,
  { forceRefresh = false, invalidatePresentFirst = false, syncOnly = false } = {},
) {
  const summariesMap = summariesInfo?.summaries instanceof Map ? summariesInfo.summaries : summariesInfo;
  const summariesOk = summariesInfo?.summaries instanceof Map ? Boolean(summariesInfo.summariesOk) : true;
  const ftsOk = summariesInfo?.summaries instanceof Map ? Boolean(summariesInfo.ftsOk) : true;
  const { config, ledger, validAccountIds, nowMs, detectedFp, fpToAccountId } = env;
  const pricingSig = computePricingSig(config);
  let indexStale = false;
  let reparsedCount = 0;
  let deletedCount = 0;

  if (invalidatePresentFirst) {
    store.invalidatePresentCachedSessions();
  }
  const { firstLedgerEnableMs, isFirstBuild } = store.ensureLedgerBaseline(nowMs, ledger.first_ledger_enable_ms);
  const { activeAccountId, activeAccountSinceMs } = store.syncActiveAccountMeta(config.active_account_id, nowMs);
  const activeIds = new Set(files.map(f => f.sessionId));
  const appliedManual = parseAppliedManualMap(store.getMeta('applied_manual_session_accounts'));
  let appliedManualDirty = false;
  const switchRefreshSessions = new Set();

  store.beginTransaction();
  try {
    // 1. Soft-archive missing host sessions via metadata-only scan (NEVER reads JSON blobs!).
    deletedCount = store.markMissingSessionsDeleted(activeIds, nowMs);

    const cachedMetaMap = store.getAllCachedMeta();
    // Gather prior TTL observations lazily ONLY if at least one session needs reparsing.
    let priorObservations = null;
    const ensurePriorObservations = () => {
      if (priorObservations !== null) return priorObservations;
      priorObservations = store.getAllTtlObservations({ activeSessionIdSet: activeIds, includeExcluded: true });
      return priorObservations;
    };

    for (const fileInfo of files) {
      const sid = fileInfo.sessionId;
      const cached = cachedMetaMap.get(sid);
      const summary = summariesMap.get(sid) || null;
      const wasDeleted = Boolean(cached && Number(cached.source_present) === 0);
      const wasArchived = Boolean(cached && cached.lifecycle_state === 'archived_by_host');

      let lifecycleState;
      let projectId;
      let archivedAtMs;
      let suppressRestoreEvent = !summariesOk;

      if (!summariesOk && cached && Number(cached.source_present) === 1) {
        lifecycleState = String(cached.lifecycle_state || 'idle');
        projectId = String(cached.project_id || '');
        archivedAtMs = cached.archived_at_ms !== null && cached.archived_at_ms !== undefined
          ? toInt(cached.archived_at_ms, nowMs)
          : null;
      } else {
        lifecycleState = computeLifecycleState(true, summary);
        if (summariesOk && !ftsOk && wasArchived) {
          lifecycleState = 'archived_by_host';
          suppressRestoreEvent = true;
        }
        projectId = safeSanitizeText(summary?.project_id || cached?.project_id || '', 64);
        archivedAtMs = lifecycleState === 'archived_by_host'
          ? (cached?.archived_at_ms !== null && cached?.archived_at_ms !== undefined
              ? toInt(cached.archived_at_ms, nowMs)
              : nowMs)
          : null;
      }

      const walMtimeMs = fileInfo.walMtimeMs || 0;
      const walSizeBytes = fileInfo.walSizeBytes || 0;
      const isCacheHit = Boolean(
        !forceRefresh &&
        !invalidatePresentFirst &&
        cached &&
        cached.db_mtime_ms === fileInfo.dbMtimeMs &&
        cached.db_size_bytes === fileInfo.dbSizeBytes &&
        (cached.wal_mtime_ms ?? 0) === walMtimeMs &&
        (cached.wal_size_bytes ?? 0) === walSizeBytes &&
        cached.transcript_mtime_ms === fileInfo.transcriptMtimeMs &&
        cached.transcript_size_bytes === fileInfo.transcriptSizeBytes &&
        cached.pricing_sig === pricingSig &&
        cached.parser_version === PARSER_VERSION
      );

      const wasModified = Boolean(
        cached && (
          cached.db_mtime_ms !== fileInfo.dbMtimeMs ||
          cached.db_size_bytes !== fileInfo.dbSizeBytes ||
          (cached.wal_mtime_ms ?? 0) !== walMtimeMs ||
          (cached.wal_size_bytes ?? 0) !== walSizeBytes
        )
      );

      // Keep session_attribution aligned for backward compatibility.
      store.resolveAndPersistAttribution({
        sessionId: sid,
        dbMtimeMs: fileInfo.dbMtimeMs,
        activeAccountId,
        activeAccountSinceMs,
        ledgerSessionAccounts: ledger.session_accounts,
        validAccountIds,
        firstLedgerEnableMs,
        isFirstBuild,
        wasModified,
        nowMs,
      });

      if (isCacheHit) {
        const lifecycleChanged = Boolean(
          Number(cached.source_present) !== 1 ||
          String(cached.lifecycle_state || 'idle') !== lifecycleState ||
          String(cached.project_id || '') !== projectId ||
          (cached.archived_at_ms ?? null) !== archivedAtMs ||
          (cached.deleted_detected_at_ms ?? null) !== null
        );
        if (lifecycleChanged) {
          store.updateCachedSessionLifecycle(sid, {
            source_present: 1,
            lifecycle_state: lifecycleState,
            project_id: projectId,
            archived_at_ms: archivedAtMs,
            deleted_detected_at_ms: null,
            updated_at_ms: nowMs,
          });
        }
      } else {
        const obsPool = ensurePriorObservations();
        const parsed = parseAndAnalyzeSingleSession(fileInfo, config, nowMs, obsPool);
        if (parsed.skipped_locked) {
          indexStale = true;
          if (cached) {
            store.updateCachedSessionLifecycle(sid, {
              source_present: 1,
              lifecycle_state: lifecycleState,
              project_id: projectId,
              archived_at_ms: archivedAtMs,
              deleted_detected_at_ms: null,
            });
          }
        } else {
          reparsedCount += 1;
          if (Array.isArray(parsed.contextPayload.ttl_observations)) {
            for (const obs of parsed.contextPayload.ttl_observations) obsPool.push(obs);
          }

          // Persist sanitized display metadata inside session_json so soft-archived rows survive summary removal.
          let prevSavedParent = null;
          if (cached) {
            const fullPrev = store.getCachedSession(sid);
            if (fullPrev?.session_json) {
              try {
                const prevMeta = JSON.parse(fullPrev.session_json);
                if (typeof prevMeta?.saved_parent_session_id === 'string' && prevMeta.saved_parent_session_id.trim()) {
                  prevSavedParent = prevMeta.saved_parent_session_id.trim();
                }
              } catch { /* ignore */ }
            }
          }
          parsed.sessionMeta.saved_title = safeSanitizeText(
            summary?.title || parsed.contextPayload?.turns?.[0]?.prompt_title || sid.slice(0, 12),
            64,
          );
          parsed.sessionMeta.saved_workspace = safeParseWorkspace(summary);
          parsed.sessionMeta.saved_project_id = projectId;
          parsed.sessionMeta.saved_project_label = safeSanitizeText(
            summary?.project_label || parsed.sessionMeta.saved_workspace || (projectId ? projectId.slice(0, 8) : ''),
            64,
          );
          parsed.sessionMeta.saved_parent_session_id =
            (typeof summary?.parent_session_id === 'string' && summary.parent_session_id.trim())
              ? summary.parent_session_id.trim()
              : prevSavedParent;

          store.upsertCachedSession({
            session_id: sid,
            db_mtime_ms: fileInfo.dbMtimeMs,
            db_size_bytes: fileInfo.dbSizeBytes,
            wal_mtime_ms: walMtimeMs,
            wal_size_bytes: walSizeBytes,
            transcript_mtime_ms: fileInfo.transcriptMtimeMs,
            transcript_size_bytes: fileInfo.transcriptSizeBytes,
            pricing_sig: pricingSig,
            parser_version: PARSER_VERSION,
            session_json: JSON.stringify(parsed.sessionMeta),
            steps_json: JSON.stringify(parsed.steps.map(slimStepForCache)),
            context_json: JSON.stringify(parsed.contextPayload),
            updated_at_ms: nowMs,
            source_present: 1,
            lifecycle_state: lifecycleState,
            project_id: projectId,
            archived_at_ms: archivedAtMs,
            deleted_detected_at_ms: null,
          });

          const compactedSet = new Set(
            (parsed.contextPayload.compactions || []).map(c => toInt(c?.step_index, -1)),
          );
          const existingSteps = store.getSessionLedgerSteps(sid);
          const existingIdxSet = new Set(existingSteps.map(r => toInt(r.step_idx, -1)));

          for (const step of parsed.steps) {
            const stepIdx = toInt(step.step_index, 0);
            const stepTs = isFiniteNum(step.ts_ms) && step.ts_ms > 0
              ? Math.floor(step.ts_ms)
              : Math.floor(fileInfo.dbMtimeMs);
            const cacheDenom = toInt(step.fresh_input, 0) + toInt(step.cache_write, 0) + toInt(step.cache_read, 0);
            const cacheHitRate = cacheDenom > 0
              ? roundNum((toInt(step.cache_read, 0) / cacheDenom) * 100, 2)
              : 0.0;

            // Attribution priority applies strictly to NEW `(session_id, step_idx)` rows (`Contract §8.2`).
            let attrAccountId = 'unattributed';
            let attrFpHash = null;
            let attrSource = 'historical_unattributed';
            if (!existingIdxSet.has(stepIdx)) {
              const isHistoricalStep = Boolean(
                isFirstBuild ||
                (stepTs > 0 && stepTs < firstLedgerEnableMs) ||
                (stepTs <= 0 && fileInfo.dbMtimeMs < firstLedgerEnableMs)
              );
              if (!isHistoricalStep) {
                if (detectedFp && fpToAccountId.has(detectedFp)) {
                  attrAccountId = fpToAccountId.get(detectedFp);
                  attrFpHash = detectedFp;
                  attrSource = 'auto_fp';
                } else if (detectedFp) {
                  attrAccountId = `draft:${detectedFp.slice(0, 8)}`;
                  attrFpHash = detectedFp;
                  attrSource = 'draft_fp';
                } else if (activeAccountId) {
                  attrAccountId = activeAccountId;
                  attrFpHash = null;
                  attrSource = 'manual_active';
                }
              }
            }

            store.upsertLedgerStep({
              session_id: sid,
              step_idx: stepIdx,
              ts_ms: stepTs,
              model_id: step.model_id,
              model_display: step.model_display,
              model_effort: step.model_effort || '',
              orchestrator_role: step.orchestrator_role || '',
              fresh_input: step.fresh_input,
              cache_write: step.cache_write,
              cache_read: step.cache_read,
              visible_output: step.visible_output,
              thinking: step.thinking,
              billed_output: step.billed_output,
              total_tokens: step.total_tokens,
              context_tokens: step.context_tokens,
              delta_context: step.delta_context,
              cache_hit_rate: cacheHitRate,
              ttft_ms: step.ttft_ms,
              decode_ms: step.decode_ms,
              latency_ms: step.latency_ms,
              tps_e2e: step.tps_e2e,
              tps_decode: step.tps_decode,
              speed_regime_used: step.speed_regime_used,
              filter_reason: step.filter_reason,
              cache_event: step.cache_event,
              compacted: compactedSet.has(stepIdx) ? 1 : 0,
              is_fork_deduped: step.is_fork_deduped ? 1 : 0,
              account_id: attrAccountId,
              fp_hash: attrFpHash,
              attr_source: attrSource,
              cost_usd_est: step.cost_usd_est,
              cache_saved_usd_est: step.cache_saved_usd_est,
              wasted_tokens_est: step.wasted_tokens_est,
            });
          }

          // Record deduplicated timeline events derived from the parsed session.
          const nonForkSteps = parsed.steps.filter(s => !s.is_fork_deduped);
          const earliestStep = nonForkSteps[0] || parsed.steps[0] || null;
          store.recordSessionEvent({
            session_id: sid,
            event_type: 'created',
            ts_ms: earliestStep?.ts_ms || Math.floor(fileInfo.dbMtimeMs) || nowMs,
            step_idx: -1,
            event_key: 'created',
            detail: {},
          });
          if (parsed.sessionMeta.is_fork_deduped) {
            store.recordSessionEvent({
              session_id: sid,
              event_type: 'forked',
              ts_ms: earliestStep?.ts_ms || Math.floor(fileInfo.dbMtimeMs) || nowMs,
              step_idx: -1,
              event_key: 'forked',
              detail: {},
            });
          }
          for (const c of parsed.contextPayload.compactions || []) {
            store.recordSessionEvent({
              session_id: sid,
              event_type: 'compacted',
              ts_ms: toInt(c?.ts_ms, nowMs),
              step_idx: toInt(c?.step_index, -1),
              event_key: 'compact',
              detail: {
                before_tokens: toInt(c?.before_tokens, 0),
                after_tokens: toInt(c?.after_tokens, 0),
                freed_tokens: toInt(c?.freed_tokens, 0),
                freed_pct: roundNum(c?.freed_pct ?? 0, 2),
              },
            });
          }
          store.replaceSessionModelSwitchEvents(sid, buildModelSwitchEvents(parsed.steps));
          switchRefreshSessions.add(sid);
        }
      }

      // Lifecycle state transition events (deduplicated via UNIQUE).
      if (!suppressRestoreEvent && wasDeleted && lifecycleState !== 'archived_by_host') {
        store.recordSessionEvent({
          session_id: sid,
          event_type: 'restored_by_host',
          ts_ms: nowMs,
          step_idx: -1,
          event_key: `restored_from_deleted:${cached?.deleted_detected_at_ms ?? nowMs}`,
          detail: {},
        });
      }
      if (!suppressRestoreEvent && wasArchived && lifecycleState !== 'archived_by_host') {
        store.recordSessionEvent({
          session_id: sid,
          event_type: 'restored_by_host',
          ts_ms: nowMs,
          step_idx: -1,
          event_key: `restored_from_archived:${cached?.archived_at_ms ?? nowMs}`,
          detail: {},
        });
      }
      if (summariesOk && lifecycleState === 'archived_by_host') {
        store.recordSessionEvent({
          session_id: sid,
          event_type: 'archived_by_host',
          ts_ms: archivedAtMs ?? nowMs,
          step_idx: -1,
          event_key: `archived:${archivedAtMs ?? nowMs}`,
          detail: {},
        });
      }
      if (summariesOk && (lifecycleState === 'killed' || summary?.killed === true)) {
        store.recordSessionEvent({
          session_id: sid,
          event_type: 'killed',
          ts_ms: toInt(summary?.last_modified_ms, nowMs),
          step_idx: -1,
          event_key: 'killed',
          detail: {},
        });
      }
    }

    // Idempotent self-healing for previously misattributed historical steps (strictly preserves `manual`).
    const healRes = store.healMisattributedHistoricalSteps(firstLedgerEnableMs);
    for (const sid of healRes.session_ids) switchRefreshSessions.add(sid);

    // Auto-claim any deferred/existing `draft_fp` steps matching configured bound fingerprints.
    for (const acc of config.accounts || []) {
      if (acc.auto_match_fingerprint && isValidFingerprint(acc.auto_match_fingerprint)) {
        const claimRes = store.claimFingerprintSteps(acc.auto_match_fingerprint, acc.id);
        for (const sid of claimRes.session_ids) switchRefreshSessions.add(sid);
      }
    }

    // Apply backward-compat manual overrides from `ledger.session_accounts` once per unique value.
    const manualMap = ledger.session_accounts && typeof ledger.session_accounts === 'object'
      ? ledger.session_accounts
      : null;
    if (manualMap) {
      const hasValidSet = validAccountIds instanceof Set;
      for (const [sid, rawVal] of Object.entries(manualMap)) {
        if (typeof rawVal !== 'string') continue;
        const cleanManual = rawVal.trim() || 'unattributed';
        if (appliedManual[sid] === cleanManual) continue;
        if (cleanManual !== 'unattributed' && hasValidSet && !validAccountIds.has(cleanManual)) {
          store.assignSessionStepsAccount(sid, 'unattributed', 'orphaned');
          store.setAttributionDirect(sid, 'unattributed', 'orphaned');
        } else {
          store.assignSessionStepsAccount(sid, cleanManual, 'manual');
          store.setAttributionDirect(sid, cleanManual, 'manual');
        }
        appliedManual[sid] = cleanManual;
        appliedManualDirty = true;
        switchRefreshSessions.add(sid);
      }
    }
    if (appliedManualDirty) {
      store.setMeta('applied_manual_session_accounts', JSON.stringify(appliedManual));
    }

    // Orphan deleted configured accounts WITHOUT touching `draft:*` rows!
    if (validAccountIds instanceof Set) {
      const orphanRes = store.orphanDeletedAccountSteps(validAccountIds);
      for (const sid of orphanRes.session_ids) switchRefreshSessions.add(sid);
      store.orphanDeletedAccountAttributions(validAccountIds);
    }

    // Refresh `account_switched` events for sessions whose steps were added or re-attributed.
    for (const sid of switchRefreshSessions) {
      const stepsRows = store.getSessionLedgerSteps(sid);
      store.replaceSessionAccountSwitchEvents(sid, buildAccountSwitchEvents(stepsRows));
    }

    store.commitTransaction();
  } catch (txErr) {
    store.rollbackTransaction();
    throw txErr;
  }

  const preservedArchived = store.countArchivedSessions();
  if (syncOnly) {
    return {
      records: null,
      indexStale,
      preservedArchived,
      reparsedCount,
      deletedCount,
      mutatedCount: switchRefreshSessions.size,
    };
  }
  const loaded = hydrateAllFromStore(store, env, summariesInfo);
  writeAccountStatsSafe(env.stateDir, loaded, env.config, env.validAccountIds, env.nowMs);
  return {
    records: loaded,
    indexStale,
    preservedArchived,
    reparsedCount,
    deletedCount,
    mutatedCount: switchRefreshSessions.size,
  };
}

async function syncAndLoadIndex(env, { forceRefresh = false, invalidatePresentFirst = false, lockTimeoutMs = 5000 } = {}) {
  const { stateDir, convDir, brainDir, summariesDbPath, config, validAccountIds, nowMs } = env;
  const files = scanConversationFiles(convDir, brainDir);
  const summariesInfo = safeLoadSummariesWithStatus(summariesDbPath);

  let indexStale = false;
  let records = [];
  let preservedArchived = 0;

  try {
    const res = await withIndexLock(stateDir, async () => {
      const store = openUsageIndex(stateDir, { readOnly: false });
      try {
        return syncAndLoadIndexLocked(store, env, files, summariesInfo, {
          forceRefresh,
          invalidatePresentFirst,
        });
      } finally {
        store.close();
      }
    }, { timeoutMs: lockTimeoutMs });
    records = res.records;
    indexStale = res.indexStale;
    preservedArchived = res.preservedArchived;
  } catch (err) {
    if (err && err.code === 'INDEX_LOCK_BUSY' && !forceRefresh && !invalidatePresentFirst) {
      indexStale = true;
      const roStore = openUsageIndex(stateDir, { readOnly: true });
      if (roStore) {
        try {
          records = hydrateAllFromStore(roStore, env, summariesInfo);
          preservedArchived = roStore.countArchivedSessions();
        } finally {
          roStore.close();
        }
        const statsPath = path.join(stateDir, ACCOUNT_STATS_FILENAME);
        if (!fs.existsSync(statsPath)) {
          writeAccountStatsSafe(stateDir, records, config, validAccountIds, nowMs);
        }
      } else {
        records = [];
      }
    } else {
      throw err;
    }
  }

  return { records, indexStale, preservedArchived };
}

function resolveTimeRange(query, nowMs) {
  const rawRange = typeof query?.range === 'string' && ALLOWED_RANGES.has(query.range) ? query.range : '7d';
  if (rawRange === 'all') {
    return { range: 'all', fromMs: -Infinity, toMs: Infinity };
  }
  if (rawRange === 'today') {
    const d = new Date(nowMs);
    d.setHours(0, 0, 0, 0);
    return { range: 'today', fromMs: d.getTime(), toMs: nowMs };
  }
  if (rawRange === '24h') {
    return { range: '24h', fromMs: nowMs - 24 * MS_PER_HOUR, toMs: nowMs };
  }
  if (rawRange === '7d') {
    return { range: '7d', fromMs: nowMs - 7 * MS_PER_DAY, toMs: nowMs };
  }
  if (rawRange === '30d') {
    return { range: '30d', fromMs: nowMs - 30 * MS_PER_DAY, toMs: nowMs };
  }
  const fromMs = isFiniteNum(Number(query?.from_ms)) && query?.from_ms !== null && query?.from_ms !== undefined
    ? Number(query.from_ms)
    : -Infinity;
  const toMs = isFiniteNum(Number(query?.to_ms)) && query?.to_ms !== null && query?.to_ms !== undefined
    ? Number(query.to_ms)
    : Infinity;
  return { range: 'custom', fromMs, toMs };
}

function modelMatchesFilter(modelId, modelDisplay, filterLower) {
  if (!filterLower) return true;
  const idLow = String(modelId || '').toLowerCase();
  const dispLow = String(modelDisplay || '').toLowerCase();
  return idLow.includes(filterLower) || dispLow.includes(filterLower);
}

function recordMatchesNonTimeFilters(rec, { workspace, searchLower, lifecycleState, tagLower }) {
  if (workspace && rec.workspace !== workspace) return false;
  if (lifecycleState && lifecycleState !== 'all' && rec.lifecycle_state !== lifecycleState) return false;
  if (tagLower) {
    const tags = Array.isArray(rec.annotation?.tags) ? rec.annotation.tags : [];
    if (!tags.some(t => String(t).toLowerCase() === tagLower)) return false;
  }
  if (searchLower) {
    const hay = [
      rec.title,
      rec.session_id,
      rec.short_code,
      rec.workspace,
      rec.project_label,
      rec.sessionMeta?.model_display,
      rec.sessionMeta?.model_id,
    ]
      .filter(Boolean)
      .join(' ')
      .toLowerCase();
    if (!hay.includes(searchLower)) return false;
  }
  return true;
}

function safePercentile(values, pct) {
  const nums = values.filter(isFiniteNum);
  if (nums.length === 0) return null;
  const p01 = pct > 1 ? pct / 100 : pct;
  try {
    const p = computePercentile(nums, p01);
    if (isFiniteNum(p)) return roundNum(p, 1);
  } catch { /* fallback */ }
  const sorted = nums.slice().sort((a, b) => a - b);
  const idx = Math.round((sorted.length - 1) * Math.min(1, Math.max(0, p01)));
  return roundNum(sorted[idx], 1);
}

function safeWeightedTps(steps, mode) {
  if (!Array.isArray(steps) || steps.length === 0) return null;
  try {
    const v = computeWeightedTps(steps, mode);
    if (isFiniteNum(v)) return roundNum(v, 2);
    if (v === null) return null;
  } catch { /* fallback */ }
  let totalTok = 0;
  let totalSec = 0;
  for (const s of steps) {
    const tps = mode === 'decode' ? s.tps_decode : s.tps_e2e;
    const durMs = mode === 'decode' ? s.decode_ms : s.latency_ms;
    const genTok = s.visible_output + s.thinking;
    if (isFiniteNum(tps) && tps > 0 && isFiniteNum(durMs) && durMs > 0 && genTok > 0) {
      totalTok += genTok;
      totalSec += durMs / 1000;
    }
  }
  return totalSec > 0 ? roundNum(totalTok / totalSec, 2) : null;
}

function safeRecentSpeed(steps, nowMs) {
  try {
    const res = computeRecentSpeed(steps, nowMs);
    if (res && typeof res === 'object') {
      return {
        recent_15m_tps_e2e: toNullableNum(res.recent_15m_tps_e2e ?? res.tps_e2e, 2),
        recent_15m_tps_decode: toNullableNum(res.recent_15m_tps_decode ?? res.tps_decode, 2),
        recent_15m_samples: toInt(res.recent_15m_samples ?? res.samples, 0),
        recent_fallback_used: Boolean(res.recent_fallback_used ?? res.fallback_used),
      };
    }
  } catch { /* fallback */ }

  const windowMs = Number(SPEED_CONSTANTS?.RECENT_SPEED_WINDOW_MS) || 900_000;
  const valid = steps
    .filter(s => isFiniteNum(s.tps_e2e) || isFiniteNum(s.tps_decode))
    .sort((a, b) => a.ts_ms - b.ts_ms);
  const inWindow = valid.filter(s => s.ts_ms >= nowMs - windowMs && s.ts_ms <= nowMs + 60_000);
  if (inWindow.length > 0) {
    return {
      recent_15m_tps_e2e: safeWeightedTps(inWindow, 'e2e'),
      recent_15m_tps_decode: safeWeightedTps(inWindow, 'decode'),
      recent_15m_samples: inWindow.length,
      recent_fallback_used: false,
    };
  }
  if (valid.length > 0) {
    const last20 = valid.slice(-20);
    return {
      recent_15m_tps_e2e: safeWeightedTps(last20, 'e2e'),
      recent_15m_tps_decode: safeWeightedTps(last20, 'decode'),
      recent_15m_samples: last20.length,
      recent_fallback_used: true,
    };
  }
  return {
    recent_15m_tps_e2e: null,
    recent_15m_tps_decode: null,
    recent_15m_samples: 0,
    recent_fallback_used: false,
  };
}

function aggregateCacheDiagnostics(records, allRecordsForPool, nowMs = Date.now(), filteredStepsBySession = null) {
  const counts = {
    ttl_expired: 0,
    likely_ttl_expired: 0,
    evicted: 0,
    prefix_mutated: 0,
    unknown: 0,
    wasted_tokens_est: 0,
  };
  const pooledObs = [];

  for (const rec of records) {
    const allRecSteps = Array.isArray(rec.steps) ? rec.steps.filter(s => !s.is_fork_deduped) : [];
    const sessionHasStepAnnotations = allRecSteps.some(
      s => CACHE_BUST_EVENTS.has(s?.cache_event) || toInt(s?.wasted_tokens_est, 0) > 0,
    );

    if (sessionHasStepAnnotations) {
      const stepsToCount = filteredStepsBySession instanceof Map
        ? (filteredStepsBySession.get(rec.session_id) || [])
        : allRecSteps;
      for (const s of stepsToCount) {
        const ev = s?.cache_event;
        if (ev === 'ttl_expired') counts.ttl_expired += 1;
        else if (ev === 'likely_ttl_expired') counts.likely_ttl_expired += 1;
        else if (ev === 'evicted') counts.evicted += 1;
        else if (ev === 'prefix_mutated') counts.prefix_mutated += 1;
        else if (ev === 'unknown') counts.unknown += 1;
        if (CACHE_BUST_EVENTS.has(ev)) {
          counts.wasted_tokens_est += toInt(s?.wasted_tokens_est, 0);
        }
      }
    } else {
      const d = rec.contextPayload?.cache_diagnostics;
      if (d && typeof d === 'object') {
        counts.ttl_expired += toInt(d.ttl_expired, 0);
        counts.likely_ttl_expired += toInt(d.likely_ttl_expired, 0);
        counts.evicted += toInt(d.evicted, 0);
        counts.prefix_mutated += toInt(d.prefix_mutated, 0);
        counts.unknown += toInt(d.unknown, 0);
        counts.wasted_tokens_est += toInt(d.wasted_tokens_est, 0);
      }
    }
  }

  // Keep pooledObs strictly for estimateTtlProfile; build survival_curve from per-session curves
  // across filtered records so rapid 0-15s turns remain counted in the '0-1m' bin.
  for (const rec of allRecordsForPool) {
    const obs = rec.contextPayload?.ttl_observations;
    if (Array.isArray(obs)) {
      for (const item of obs) pooledObs.push(item);
    }
  }

  let ttlProfile = null;
  try {
    ttlProfile = estimateTtlProfile(pooledObs, { nowMs });
  } catch {
    ttlProfile = null;
  }

  const binMap = new Map();
  for (const def of defaultSurvivalCurve()) {
    binMap.set(def.bin, { bin: def.bin, hits: 0, samples: 0 });
  }
  for (const rec of records) {
    const curve = rec.contextPayload?.cache_diagnostics?.survival_curve;
    if (!Array.isArray(curve)) continue;
    for (const pt of curve) {
      const key = String(pt?.bin || '');
      if (!key) continue;
      if (!binMap.has(key)) binMap.set(key, { bin: key, hits: 0, samples: 0 });
      const acc = binMap.get(key);
      const n = toInt(pt?.samples, 0);
      if (n <= 0) continue;
      const rate = isFiniteNum(pt?.hit_rate) ? Math.min(100, Math.max(0, pt.hit_rate)) : 0;
      const hits = Math.min(n, Math.max(0, Math.round((rate / 100) * n)));
      acc.samples += n;
      acc.hits += hits;
    }
  }
  const survivalCurve = [...binMap.values()].map(b => ({
    bin: b.bin,
    hit_rate: b.samples > 0 ? roundNum((b.hits / b.samples) * 100, 2) : 0.0,
    samples: b.samples,
  }));

  return {
    cacheDiagnostics: {
      ...counts,
      survival_curve: survivalCurve,
    },
    ttlProfile,
  };
}

function refreshActiveContextTtl(activeContext, lastStepTsMs, allRecordsForPool, nowMs, ttlOverrideSec = 0) {
  if (!activeContext || !activeContext.session_id || !isFiniteNum(lastStepTsMs) || lastStepTsMs <= 0) {
    return activeContext;
  }
  const compactedPending = activeContext.ttl_remaining_sec === null && activeContext.precision_total === 'estimated';
  if (compactedPending) return activeContext;
  if (isFiniteNum(ttlOverrideSec) && ttlOverrideSec >= 60 && ttlOverrideSec <= 3600) {
    try {
      const sec = computeTtlRemainingSec(lastStepTsMs, Math.round(ttlOverrideSec) * 1000, nowMs, false);
      return {
        ...activeContext,
        ttl_remaining_sec: sec === null ? null : Math.max(0, Math.round(sec)),
        ttl_source: 'manual',
      };
    } catch {
      return activeContext;
    }
  }
  try {
    const modelKey = safeModelKey(activeContext.model_id);
    const modelObs = [];
    const allObs = [];
    for (const rec of allRecordsForPool || []) {
      const obs = rec.contextPayload?.ttl_observations;
      if (!Array.isArray(obs)) continue;
      for (const item of obs) {
        allObs.push(item);
        const obsKey = item?.modelKey || safeModelKey(item?.model_id || '');
        if (!modelKey || !obsKey || obsKey === modelKey) {
          modelObs.push(item);
        }
      }
    }
    const profile = estimateTtlProfile(modelObs.length >= 2 ? modelObs : allObs, { nowMs });
    const ttlMs = isFiniteNum(profile?.safeTtlMs) && profile.safeTtlMs > 0
      ? profile.safeTtlMs
      : (isFiniteNum(profile?.ttlMs) && profile.ttlMs > 0 ? profile.ttlMs : 300_000);
    const sec = computeTtlRemainingSec(lastStepTsMs, ttlMs, nowMs, false);
    const src = typeof profile?.source === 'string' && profile.source
      ? profile.source
      : activeContext.ttl_source;
    return {
      ...activeContext,
      ttl_remaining_sec: sec === null ? null : Math.max(0, Math.round(sec)),
      ttl_source: safeSanitizeText(src, 24) || activeContext.ttl_source,
    };
  } catch {
    return activeContext;
  }
}

function pad2(n) {
  return String(n).padStart(2, '0');
}

function formatLocalDate(tsMs) {
  const d = new Date(tsMs);
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
}

function buildTimeSeries(steps, rangeInfo, nowMs) {
  const isHourly = rangeInfo.range === 'today' || rangeInfo.range === '24h';
  const buckets = new Map();

  if (isHourly) {
    const startMs = rangeInfo.range === 'today'
      ? rangeInfo.fromMs
      : Math.floor((nowMs - 23 * MS_PER_HOUR) / MS_PER_HOUR) * MS_PER_HOUR;
    const firstBucketTs = Math.floor(startMs / MS_PER_HOUR) * MS_PER_HOUR;
    const endHourMs = Math.floor(nowMs / MS_PER_HOUR) * MS_PER_HOUR;
    for (let ts = firstBucketTs; ts <= endHourMs; ts += MS_PER_HOUR) {
      const d = new Date(ts);
      const label = rangeInfo.range === 'today'
        ? `${pad2(d.getHours())}:00`
        : `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:00`;
      buckets.set(ts, { bucket_ts_ms: ts, label, steps: [] });
    }
    for (const s of steps) {
      let key = Math.floor(s.ts_ms / MS_PER_HOUR) * MS_PER_HOUR;
      if (key < firstBucketTs) {
        key = firstBucketTs;
      } else if (key > endHourMs && rangeInfo.range === '24h') {
        key = endHourMs;
      }
      if (!buckets.has(key)) {
        const d = new Date(key);
        const label = rangeInfo.range === 'today'
          ? `${pad2(d.getHours())}:00`
          : `${pad2(d.getMonth() + 1)}-${pad2(d.getDate())} ${pad2(d.getHours())}:00`;
        buckets.set(key, { bucket_ts_ms: key, label, steps: [] });
      }
      buckets.get(key).steps.push(s);
    }
  } else {
    const todayStart = new Date(nowMs);
    todayStart.setHours(0, 0, 0, 0);
    let firstSeededTs = null;
    let firstSeededLabel = null;
    let lastSeededTs = null;
    let lastSeededLabel = null;
    if (rangeInfo.range === '7d' || rangeInfo.range === '30d') {
      const days = rangeInfo.range === '7d' ? 7 : 30;
      for (let i = days - 1; i >= 0; i -= 1) {
        const d = new Date(todayStart.getTime() - i * MS_PER_DAY);
        d.setHours(0, 0, 0, 0);
        const ts = d.getTime();
        const label = formatLocalDate(ts);
        if (firstSeededTs === null) {
          firstSeededTs = ts;
          firstSeededLabel = label;
        }
        lastSeededTs = ts;
        lastSeededLabel = label;
        buckets.set(label, { bucket_ts_ms: ts, label, steps: [] });
      }
    }
    for (const s of steps) {
      const d = new Date(s.ts_ms);
      d.setHours(0, 0, 0, 0);
      const ts = d.getTime();
      let label = formatLocalDate(ts);
      if (firstSeededTs !== null && ts < firstSeededTs) {
        label = firstSeededLabel;
      } else if (lastSeededTs !== null && ts > lastSeededTs) {
        label = lastSeededLabel;
      }
      if (!buckets.has(label)) {
        buckets.set(label, { bucket_ts_ms: ts, label, steps: [] });
      }
      buckets.get(label).steps.push(s);
    }
  }

  return [...buckets.values()]
    .sort((a, b) => a.bucket_ts_ms - b.bucket_ts_ms)
    .map(b => {
      let freshInput = 0;
      let cacheWrite = 0;
      let cacheRead = 0;
      let output = 0;
      let thinking = 0;
      const ttfts = [];
      for (const s of b.steps) {
        freshInput += s.fresh_input;
        cacheWrite += s.cache_write;
        cacheRead += s.cache_read;
        output += s.visible_output;
        thinking += s.thinking;
        if (isFiniteNum(s.ttft_ms)) ttfts.push(s.ttft_ms);
      }
      return {
        bucket_ts_ms: b.bucket_ts_ms,
        label: b.label,
        total_tokens: freshInput + cacheWrite + cacheRead + output + thinking,
        fresh_input: freshInput,
        cache_read: cacheRead,
        output,
        thinking,
        ttft_p50_ms: safePercentile(ttfts, 50),
        tps_e2e: safeWeightedTps(b.steps, 'e2e'),
        tps_decode: safeWeightedTps(b.steps, 'decode'),
        requests: b.steps.length,
      };
    });
}

function buildHeatmap52w(steps, nowMs) {
  const todayStart = new Date(nowMs);
  todayStart.setHours(0, 0, 0, 0);
  const byDate = new Map();
  const dates = [];

  for (let i = HEATMAP_DAYS - 1; i >= 0; i -= 1) {
    const d = new Date(todayStart.getTime() - i * MS_PER_DAY);
    const key = formatLocalDate(d.getTime());
    dates.push(key);
    byDate.set(key, { date: key, total_tokens: 0, requests: 0 });
  }

  for (const s of steps) {
    const key = formatLocalDate(s.ts_ms);
    const cell = byDate.get(key);
    if (!cell) continue;
    cell.total_tokens += s.total_tokens;
    cell.requests += 1;
  }

  const nonZero = dates
    .map(d => byDate.get(d).total_tokens)
    .filter(v => v > 0)
    .sort((a, b) => a - b);

  let q1 = 0;
  let q2 = 0;
  let q3 = 0;
  if (nonZero.length >= 4) {
    q1 = nonZero[Math.floor(nonZero.length * 0.25)];
    q2 = nonZero[Math.floor(nonZero.length * 0.50)];
    q3 = nonZero[Math.floor(nonZero.length * 0.75)];
  } else if (nonZero.length > 0) {
    const maxV = nonZero[nonZero.length - 1];
    q1 = maxV * 0.25;
    q2 = maxV * 0.50;
    q3 = maxV * 0.75;
  }

  return dates.map(d => {
    const cell = byDate.get(d);
    let level = 0;
    if (cell.total_tokens > 0) {
      if (cell.total_tokens > q3) level = 4;
      else if (cell.total_tokens > q2) level = 3;
      else if (cell.total_tokens > q1) level = 2;
      else level = 1;
    }
    return {
      date: cell.date,
      total_tokens: cell.total_tokens,
      requests: cell.requests,
      level,
    };
  });
}

function buildModelsRanking(steps) {
  const byModel = new Map();
  for (const s of steps) {
    const key = safeModelKey(s.model_id || 'unknown');
    if (!byModel.has(key)) {
      byModel.set(key, {
        model_id: key,
        model_display: safeFormatModel(key),
        steps: [],
        fresh_input: 0,
        cache_write: 0,
        cache_read: 0,
        total_tokens: 0,
        cost_usd_est: 0,
        ttfts: [],
        efforts: new Map(),
      });
    }
    const g = byModel.get(key);
    g.steps.push(s);
    g.fresh_input += s.fresh_input;
    g.cache_write += s.cache_write;
    g.cache_read += s.cache_read;
    g.total_tokens += s.total_tokens;
    g.cost_usd_est += s.cost_usd_est;
    if (isFiniteNum(s.ttft_ms)) g.ttfts.push(s.ttft_ms);
    const eff = normalizeEffortValue(s.model_effort) || extractModelEffort(s.raw_model_id) || '';
    if (eff) {
      if (!g.efforts.has(eff)) {
        g.efforts.set(eff, { effort: eff, requests: 0, total_tokens: 0 });
      }
      const eb = g.efforts.get(eff);
      eb.requests += 1;
      eb.total_tokens += s.total_tokens;
    }
  }

  return [...byModel.values()]
    .map(g => {
      const denom = g.fresh_input + g.cache_write + g.cache_read;
      const effortsBreakdown = [...g.efforts.values()].sort(
        (a, b) => b.total_tokens - a.total_tokens || a.effort.localeCompare(b.effort),
      );
      return {
        model_id: g.model_id,
        model_display: g.model_display,
        requests: g.steps.length,
        total_tokens: g.total_tokens,
        cache_hit_rate: denom > 0 ? roundNum((g.cache_read / denom) * 100, 2) : 0.0,
        ttft_p50_ms: safePercentile(g.ttfts, 50),
        ttft_p95_ms: safePercentile(g.ttfts, 95),
        tps_e2e: safeWeightedTps(g.steps, 'e2e'),
        tps_decode: safeWeightedTps(g.steps, 'decode'),
        cost_usd_est: roundNum(g.cost_usd_est, 6),
        efforts_breakdown: effortsBreakdown,
      };
    })
    .sort((a, b) => b.total_tokens - a.total_tokens || b.requests - a.requests || a.model_id.localeCompare(b.model_id));
}

function safeBuildCongestionRadar(steps) {
  if (!Array.isArray(steps) || steps.length === 0) return [];
  try {
    const radar = buildCongestionRadar(steps);
    if (Array.isArray(radar)) {
      return radar.map(item => ({
        hour: Math.min(23, Math.max(0, toInt(item?.hour, 0))),
        model_id: String(item?.model_id || 'unknown'),
        ttft_p50_ms: toNullableNum(item?.ttft_p50_ms, 1),
        tps_e2e: toNullableNum(item?.tps_e2e, 2),
        samples: toInt(item?.samples, 0),
        level: item?.level === 'congested' || item?.level === 'elevated' ? item.level : 'normal',
      }));
    }
  } catch { /* fallback */ }

  const groups = new Map();
  const modelAllTtft = new Map();
  for (const s of steps) {
    const hour = new Date(s.ts_ms).getHours();
    const key = `${hour}::${s.model_id}`;
    if (!groups.has(key)) groups.set(key, { hour, model_id: s.model_id, steps: [], ttfts: [] });
    const g = groups.get(key);
    g.steps.push(s);
    if (isFiniteNum(s.ttft_ms)) {
      g.ttfts.push(s.ttft_ms);
      if (!modelAllTtft.has(s.model_id)) modelAllTtft.set(s.model_id, []);
      modelAllTtft.get(s.model_id).push(s.ttft_ms);
    }
  }

  return [...groups.values()]
    .map(g => {
      const p50 = safePercentile(g.ttfts, 50);
      const baseline = safePercentile(modelAllTtft.get(g.model_id) || [], 50);
      let level = 'normal';
      if (p50 !== null && baseline !== null && baseline > 0) {
        if (p50 >= baseline * 1.8) level = 'congested';
        else if (p50 >= baseline * 1.3) level = 'elevated';
      }
      return {
        hour: g.hour,
        model_id: g.model_id,
        ttft_p50_ms: p50,
        tps_e2e: safeWeightedTps(g.steps, 'e2e'),
        samples: g.steps.length,
        level,
      };
    })
    .sort((a, b) => a.hour - b.hour || a.model_id.localeCompare(b.model_id));
}

function summarizeModelsAndRoles(validSteps, totalTokens) {
  const modelMap = new Map();
  const plannerMap = new Map();
  const executorMap = new Map();
  let isOrchestrator = false;

  for (const s of validSteps) {
    const modelId = safeModelKey(s.model_id || 'unknown');
    const modelDisplay = safeFormatModel(modelId, s.model_display || '');
    const tok = toInt(s.total_tokens, 0);
    const cost = isFiniteNum(s.cost_usd_est) ? Math.max(0, s.cost_usd_est) : 0;
    const effort = normalizeEffortValue(s.model_effort) || extractModelEffort(s.raw_model_id) || '';
    const role = normalizeRoleValue(s.orchestrator_role);

    if (!modelMap.has(modelId)) {
      modelMap.set(modelId, {
        model_id: modelId,
        model_display: modelDisplay,
        steps_count: 0,
        total_tokens: 0,
        cost_usd_est: 0,
        efforts: new Set(),
      });
    }
    const entry = modelMap.get(modelId);
    entry.steps_count += 1;
    entry.total_tokens += tok;
    entry.cost_usd_est += cost;
    if (effort) entry.efforts.add(effort);

    if (role === 'planner' || role === 'executor') {
      isOrchestrator = true;
      const roleMap = role === 'planner' ? plannerMap : executorMap;
      if (!roleMap.has(modelId)) {
        roleMap.set(modelId, {
          model_id: modelId,
          model_display: modelDisplay,
          steps_count: 0,
          total_tokens: 0,
        });
      }
      const re = roleMap.get(modelId);
      re.steps_count += 1;
      re.total_tokens += tok;
    }
  }

  const modelsUsed = [...modelMap.values()]
    .sort((a, b) => b.total_tokens - a.total_tokens || b.steps_count - a.steps_count || a.model_id.localeCompare(b.model_id))
    .map(m => ({
      model_id: m.model_id,
      model_display: m.model_display,
      steps_count: m.steps_count,
      total_tokens: m.total_tokens,
      cost_usd_est: roundNum(m.cost_usd_est, 6),
      share_pct: totalTokens > 0 ? roundNum((m.total_tokens / totalTokens) * 100, 2) : 0.0,
      efforts: [...m.efforts].sort(compareEfforts),
    }));

  const pickTopRoleModel = (roleMap) => {
    if (roleMap.size === 0) return null;
    return [...roleMap.values()].sort(
      (a, b) => b.total_tokens - a.total_tokens || b.steps_count - a.steps_count || a.model_id.localeCompare(b.model_id),
    )[0];
  };

  let orchestratorRoles = null;
  if (isOrchestrator) {
    const topPlanner = pickTopRoleModel(plannerMap);
    const topExecutor = pickTopRoleModel(executorMap);
    orchestratorRoles = {
      planner_model_id: topPlanner ? topPlanner.model_id : null,
      planner_model_display: topPlanner ? topPlanner.model_display : null,
      executor_model_id: topExecutor ? topExecutor.model_id : null,
      executor_model_display: topExecutor ? topExecutor.model_display : null,
    };
  }

  return {
    distinct_model_count: modelsUsed.length,
    models_used: modelsUsed,
    is_orchestrator: isOrchestrator,
    orchestrator_roles: orchestratorRoles,
  };
}

function summarizeSessionRow(rec, stepsForRow, accountLabelById = null) {
  const validSteps = stepsForRow.filter(s => !s.is_fork_deduped);
  let freshInput = 0;
  let cacheWrite = 0;
  let cacheRead = 0;
  let totalTokens = 0;
  let costUsd = 0;
  let ttftSum = 0;
  let ttftCount = 0;
  for (const s of validSteps) {
    freshInput += s.fresh_input;
    cacheWrite += s.cache_write;
    cacheRead += s.cache_read;
    totalTokens += s.total_tokens;
    costUsd += s.cost_usd_est;
    if (isFiniteNum(s.ttft_ms)) {
      ttftSum += s.ttft_ms;
      ttftCount += 1;
    }
  }
  const denom = freshInput + cacheWrite + cacheRead;
  const lastStep = validSteps.length > 0 ? validSteps[validSteps.length - 1] : null;
  const lastMod = Math.max(
    toInt(rec.sessionMeta?.last_modified_ms, 0),
    lastStep ? lastStep.ts_ms : 0,
  );
  const segments = validSteps.length > 0
    ? buildAccountSegments(validSteps, accountLabelById)
    : (Array.isArray(rec.account_segments) ? rec.account_segments : []);
  const accountIds = computeAccountIds(segments);
  const rowAccountId = validSteps.length > 0
    ? computeDominantAccountId(segments)
    : (rec.account_id || 'unattributed');
  const modelMeta = summarizeModelsAndRoles(validSteps, totalTokens);

  return {
    session_id: rec.session_id,
    short_code: rec.short_code || String(rec.session_id || '').slice(0, 8).toLowerCase(),
    title: rec.title,
    workspace: rec.workspace,
    project_id: rec.project_id || '',
    project_label: rec.project_label || '',
    lifecycle_state: rec.lifecycle_state || (rec.source_present === false ? 'deleted_by_host' : 'idle'),
    source_present: rec.source_present !== false,
    account_id: rowAccountId,
    account_ids: accountIds,
    account_segments: segments,
    annotation: normalizeAnnotation(rec.annotation),
    model_display: safeFormatModel(
      rec.sessionMeta?.model_id || lastStep?.model_id,
      rec.sessionMeta?.model_display || lastStep?.model_display || 'Unknown',
    ),
    distinct_model_count: modelMeta.distinct_model_count,
    models_used: modelMeta.models_used,
    is_orchestrator: modelMeta.is_orchestrator,
    orchestrator_roles: modelMeta.orchestrator_roles,
    parent_session_id: rec.parent_session_id || null,
    subagent_count: toInt(rec.subagent_count, 0),
    disk_bytes: toInt(rec.sessionMeta?.disk_bytes, 0),
    last_modified_ms: lastMod,
    turns_count: toInt(rec.sessionMeta?.turns_count ?? rec.contextPayload?.turns?.length, 0),
    total_tokens: totalTokens,
    rollup_total_tokens: totalTokens,
    cache_hit_rate: denom > 0 ? roundNum((cacheRead / denom) * 100, 2) : 0.0,
    avg_ttft_ms: ttftCount > 0 ? roundNum(ttftSum / ttftCount, 1) : null,
    tps_e2e: safeWeightedTps(validSteps, 'e2e'),
    tps_decode: safeWeightedTps(validSteps, 'decode'),
    current_context: toInt(rec.sessionMeta?.current_context ?? lastStep?.context_tokens, 0),
    cost_usd_est: roundNum(costUsd, 6),
    rollup_cost_usd_est: roundNum(costUsd, 6),
    is_fork_deduped: Boolean(rec.sessionMeta?.is_fork_deduped),
  };
}

function normalizeQuotaSnapshot(raw) {
  if (!raw || typeof raw !== 'object') return null;
  const accountId = typeof raw.account_id === 'string' ? raw.account_id.trim() : '';
  const windowName = raw.window === 'weekly' ? 'weekly' : '5h';
  const bucket = raw.bucket === '3p' ? '3p' : 'gemini';
  const rem = Number(raw.remaining_pct);
  if (!accountId || !Number.isFinite(rem)) return null;
  return {
    id: String(raw.id || `${accountId}-${bucket}-${windowName}-${toInt(raw.recorded_at_ms, 0)}`),
    account_id: accountId,
    bucket,
    window: windowName,
    remaining_pct: roundNum(Math.min(100, Math.max(0, rem)), 2),
    reset_time_iso: typeof raw.reset_time_iso === 'string' && raw.reset_time_iso.trim()
      ? raw.reset_time_iso.trim()
      : null,
    recorded_at_ms: toInt(raw.recorded_at_ms, 0),
    source: typeof raw.source === 'string' && raw.source.trim() ? raw.source.trim() : 'manual',
    last_seen_at_ms: isFiniteNum(Number(raw.last_seen_at_ms)) && Number(raw.last_seen_at_ms) > 0
      ? Math.floor(Number(raw.last_seen_at_ms))
      : null,
  };
}

const SOLO_WINDOW_LEAD_IN_MS = 10 * 60_000;
const THIRTY_DAYS_MS = 30 * 86_400_000;

function readBaselinePool(stats, bucket) {
  if (!stats || typeof stats !== 'object') return { cost: 0, tokens: 0 };
  if (bucket === '3p') {
    const cost = Number(stats.third_party_cost_usd ?? stats.third_party_cost_usd_est);
    const tokens = Number(stats.third_party_tokens ?? stats.third_party_tokens_total);
    return {
      cost: Number.isFinite(cost) && cost >= 0 ? cost : 0,
      tokens: Number.isFinite(tokens) && tokens >= 0 ? Math.floor(tokens) : 0,
    };
  }
  const hasGemCost = stats.gemini_cost_usd !== undefined && stats.gemini_cost_usd !== null;
  const hasGemTok = stats.gemini_tokens !== undefined && stats.gemini_tokens !== null;
  const rawCost = hasGemCost ? Number(stats.gemini_cost_usd) : Number(stats.cost_usd ?? stats.attributed_cost_usd_est);
  const rawTok = hasGemTok ? Number(stats.gemini_tokens) : Number(stats.tokens ?? stats.attributed_tokens_total);
  return {
    cost: Number.isFinite(rawCost) && rawCost >= 0 ? rawCost : 0,
    tokens: Number.isFinite(rawTok) && rawTok >= 0 ? Math.floor(rawTok) : 0,
  };
}

function medianSorted(vals) {
  const n = vals.length;
  if (n === 0) return 0;
  return (n & 1) === 1 ? vals[(n - 1) >> 1] : (vals[n / 2 - 1] + vals[n / 2]) / 2;
}

function collectSoloWindowSamplesNode(accountId, windowName, bucket, accSnaps, baselines, ledger) {
  const windowDurationMs = windowName === '5h' ? 5 * MS_PER_HOUR : 7 * MS_PER_DAY;
  const series = accSnaps
    .filter(s => s.window === windowName && s.bucket === bucket && s.source === 'cli')
    .sort((a, b) => a.recorded_at_ms - b.recorded_at_ms);
  if (series.length < 2) return [];

  const seenPairs = new Set();
  const samples = [];
  const pushPair = (start, end) => {
    if (!start || !end || start.id === end.id) return;
    const key = `${start.id}::${end.id}`;
    if (seenPairs.has(key)) return;
    if (end.recorded_at_ms - start.recorded_at_ms > windowDurationMs) return;
    if (!sameResetCycle(start.reset_time_iso, end.reset_time_iso)) return;
    if (isRefillJump(start.reset_time_iso, start.remaining_pct, end.reset_time_iso, end.remaining_pct)) return;
    const deltaPoolPct = start.remaining_pct - end.remaining_pct;
    if (deltaPoolPct < 2.0) return;
    const pBl = baselines[start.id];
    const cBl = baselines[end.id];
    if (!pBl || !cBl) return;
    const p = readBaselinePool(pBl, bucket);
    const c = readBaselinePool(cBl, bucket);
    const deltaCost = Math.max(0, c.cost - p.cost);
    const deltaTok = Math.max(0, c.tokens - p.tokens);
    const deltaUsd = deltaCost > 0 ? deltaCost : (deltaTok > 0 ? (deltaTok / 1_000_000) * 3.0 : 0);
    if (!Number.isFinite(deltaUsd) || deltaUsd <= 0) return;
    seenPairs.add(key);
    samples.push({ deltaPoolPct, deltaUsd, tsMs: end.recorded_at_ms });
  };

  for (const sw of Array.isArray(ledger.solo_windows) ? ledger.solo_windows : []) {
    if (!sw || sw.account_id !== accountId) continue;
    const sMs = Number(sw.start_ms);
    const eMs = Number(sw.end_ms);
    if (!Number.isFinite(sMs) || !Number.isFinite(eMs) || sMs >= eMs) continue;
    const inside = series.filter(s => s.recorded_at_ms >= sMs && s.recorded_at_ms <= eMs);
    const leadIn = series.filter(s => s.recorded_at_ms >= sMs - SOLO_WINDOW_LEAD_IN_MS && s.recorded_at_ms < sMs);
    if (leadIn.length > 0) inside.unshift(leadIn[leadIn.length - 1]);
    if (inside.length < 2) continue;
    let segStart = inside[0];
    let segPrev = inside[0];
    for (let i = 1; i < inside.length; i += 1) {
      const curr = inside[i];
      const split =
        curr.recorded_at_ms - segStart.recorded_at_ms > windowDurationMs ||
        !sameResetCycle(segStart.reset_time_iso, curr.reset_time_iso) ||
        isRefillJump(segPrev.reset_time_iso, segPrev.remaining_pct, curr.reset_time_iso, curr.remaining_pct);
      if (split) {
        pushPair(segStart, segPrev);
        segStart = curr;
      }
      segPrev = curr;
    }
    pushPair(segStart, segPrev);
  }

  const claimed = new Set(Array.isArray(ledger.solo_claimed_snapshot_ids) ? ledger.solo_claimed_snapshot_ids : []);
  if (claimed.size > 0) {
    let i = 1;
    while (i < series.length) {
      const curr = series[i];
      if (!claimed.has(curr.id)) {
        i += 1;
        continue;
      }
      const start = series[i - 1];
      if (
        curr.recorded_at_ms - start.recorded_at_ms > windowDurationMs ||
        !sameResetCycle(start.reset_time_iso, curr.reset_time_iso) ||
        isRefillJump(start.reset_time_iso, start.remaining_pct, curr.reset_time_iso, curr.remaining_pct)
      ) {
        i += 1;
        continue;
      }
      let endIdx = i;
      while (endIdx + 1 < series.length) {
        const prevInRun = series[endIdx];
        const next = series[endIdx + 1];
        if (!claimed.has(next.id)) break;
        if (
          next.recorded_at_ms - start.recorded_at_ms > windowDurationMs ||
          !sameResetCycle(start.reset_time_iso, next.reset_time_iso) ||
          isRefillJump(prevInRun.reset_time_iso, prevInRun.remaining_pct, next.reset_time_iso, next.remaining_pct)
        ) {
          break;
        }
        endIdx += 1;
      }
      pushPair(start, series[endIdx]);
      i = endIdx + 1;
    }
  }
  return samples;
}

function fitWlsOriginCapacityNode(samples, tRefMs) {
  if (!Array.isArray(samples) || samples.length === 0) return null;
  const weightedCap = items => {
    let num = 0;
    let den = 0;
    for (const { s, w } of items) {
      num += w * s.deltaPoolPct * s.deltaUsd;
      den += w * s.deltaPoolPct * s.deltaPoolPct;
    }
    if (den <= 0 || !Number.isFinite(num) || !Number.isFinite(den)) return null;
    const cap = 100 * (num / den);
    return Number.isFinite(cap) && cap > 0 ? cap : null;
  };
  const allItems = samples.map(s => {
    const age = Math.max(0, tRefMs - s.tsMs);
    const timeW = Math.max(0.1, 0.5 ** (age / THIRTY_DAYS_MS));
    const x2 = s.deltaPoolPct * s.deltaPoolPct;
    return { s, w: timeW * (x2 / (x2 + 4.0)) };
  });
  const c0 = weightedCap(allItems);
  if (!c0) return null;
  let contaminated = false;
  const clean = [];
  const downweighted = [];
  if (samples.length >= 2) {
    const caps = allItems
      .map(item => 100 * (item.s.deltaUsd / item.s.deltaPoolPct))
      .sort((a, b) => a - b);
    const medianCap = medianSorted(caps);
    for (const item of allItems) {
      const capI = 100 * (item.s.deltaUsd / item.s.deltaPoolPct);
      if (capI < 0.65 * medianCap) {
        contaminated = true;
        downweighted.push({ s: item.s, w: item.w * 0.1 });
      } else {
        clean.push(item);
        downweighted.push(item);
      }
    }
  } else {
    clean.push(...allItems);
    downweighted.push(...allItems);
  }
  const capacity = contaminated
    ? (clean.length >= 2 ? weightedCap(clean) : weightedCap(downweighted))
    : c0;
  return capacity ? { capacity, contaminated } : null;
}

function estimateWeeklyTo5hRatioNode(accSnaps, bucket) {
  const s5 = accSnaps
    .filter(s => s.window === '5h' && s.bucket === bucket && s.source === 'cli')
    .sort((a, b) => a.recorded_at_ms - b.recorded_at_ms);
  const sw = accSnaps
    .filter(s => s.window === 'weekly' && s.bucket === bucket && s.source === 'cli')
    .sort((a, b) => a.recorded_at_ms - b.recorded_at_ms);
  if (s5.length < 2 || sw.length < 2) return 4.0;
  const paired = [];
  for (const a of s5) {
    let best = null;
    let bestDiff = Infinity;
    for (const w of sw) {
      const diff = Math.abs(w.recorded_at_ms - a.recorded_at_ms);
      if (diff <= 60_000 && diff < bestDiff) {
        best = w;
        bestDiff = diff;
      }
    }
    if (best) paired.push([a, best]);
  }
  const ratios = [];
  for (let i = 1; i < paired.length; i += 1) {
    const [a5, aw] = paired[i - 1];
    const [b5, bw] = paired[i];
    if (b5.recorded_at_ms - a5.recorded_at_ms > 5 * MS_PER_HOUR) continue;
    if (!sameResetCycle(a5.reset_time_iso, b5.reset_time_iso) || !sameResetCycle(aw.reset_time_iso, bw.reset_time_iso)) continue;
    if (isRefillJump(a5.reset_time_iso, a5.remaining_pct, b5.reset_time_iso, b5.remaining_pct)) continue;
    if (isRefillJump(aw.reset_time_iso, aw.remaining_pct, bw.reset_time_iso, bw.remaining_pct)) continue;
    const d5 = a5.remaining_pct - b5.remaining_pct;
    const dw = aw.remaining_pct - bw.remaining_pct;
    if (d5 >= 2.0 && dw >= 1.0) {
      const r = d5 / dw;
      if (Number.isFinite(r) && r >= 1.0 && r <= 20.0) ratios.push(r);
    }
  }
  if (ratios.length === 0) return 4.0;
  ratios.sort((a, b) => a - b);
  return medianSorted(ratios);
}

function referenceWindowCapacityUsd(tier, windowName) {
  if (tier === 'ultra') return windowName === '5h' ? 100.0 : 400.0;
  if (tier === 'pro') return windowName === '5h' ? 15.0 : 60.0;
  return windowName === '5h' ? 50.0 : 200.0;
}

function sameResetCycle(a, b) {
  if (!a || !b) return true;
  const ta = Date.parse(a);
  const tb = Date.parse(b);
  if (!Number.isFinite(ta) || !Number.isFinite(tb)) return true;
  return Math.abs(ta - tb) <= 15 * 60_000;
}

function isRefillJump(prevIso, prevRem, nextIso, nextRem) {
  return !sameResetCycle(prevIso, nextIso) || (nextRem - prevRem) >= 10.0;
}

function computeFamilyShareForWindow(account, accountSnapshots, accountSteps, liveTokensOrTotals, liveCostUsd, ledger, windowName) {
  if (!account.is_family_pool) return null;

  const baselines = ledger.snapshot_baselines && typeof ledger.snapshot_baselines === 'object'
    ? ledger.snapshot_baselines
    : {};
  const windowDurationMs = windowName === '5h' ? 5 * MS_PER_HOUR : 7 * MS_PER_DAY;
  let best = null;

  for (const bucket of ['gemini', '3p']) {
    const series = accountSnapshots
      .filter(s => s.window === windowName && s.bucket === bucket)
      .sort((a, b) => a.recorded_at_ms - b.recorded_at_ms);
    if (series.length < 2) continue;

    const latest = series[series.length - 1];
    let baseline = latest;
    for (let i = series.length - 2; i >= 0; i -= 1) {
      const cand = series[i];
      if (latest.recorded_at_ms - cand.recorded_at_ms > windowDurationMs) break;
      if (!sameResetCycle(cand.reset_time_iso, latest.reset_time_iso)) break;
      if (isRefillJump(cand.reset_time_iso, cand.remaining_pct, baseline.reset_time_iso, baseline.remaining_pct)) break;
      baseline = cand;
    }
    if (baseline.id === latest.id) continue;
    const delta = Math.max(0, baseline.remaining_pct - latest.remaining_pct);
    if (
      !best ||
      latest.recorded_at_ms > best.latest.recorded_at_ms ||
      (latest.recorded_at_ms === best.latest.recorded_at_ms && delta > best.delta)
    ) {
      best = { baseline, latest, delta, bucket };
    }
  }

  if (!best) return null;

  const { baseline, latest, bucket } = best;
  const poolRaw = Math.min(100, Math.max(0, baseline.remaining_pct - latest.remaining_pct));
  const baseStats = baselines[baseline.id];
  const currStats = baselines[latest.id];

  let effectiveDeltaUsd = 0;
  if (baseStats && typeof baseStats === 'object') {
    const basePool = readBaselinePool(baseStats, bucket);
    const liveTotals = liveTokensOrTotals && typeof liveTokensOrTotals === 'object'
      ? liveTokensOrTotals
      : {
          tokens: Number(liveTokensOrTotals) || 0,
          cost_usd: Number(liveCostUsd) || 0,
          gemini_tokens: Number(liveTokensOrTotals) || 0,
          gemini_cost_usd: Number(liveCostUsd) || 0,
          third_party_tokens: 0,
          third_party_cost_usd: 0,
        };
    const hasSplit3pBase = (baseStats.third_party_cost_usd !== undefined && baseStats.third_party_cost_usd !== null)
      || (baseStats.third_party_cost_usd_est !== undefined && baseStats.third_party_cost_usd_est !== null)
      || (baseStats.third_party_tokens !== undefined && baseStats.third_party_tokens !== null)
      || (baseStats.third_party_tokens_total !== undefined && baseStats.third_party_tokens_total !== null);
    const currPool = currStats && typeof currStats === 'object'
      ? readBaselinePool(currStats, bucket)
      : (bucket === '3p'
          ? (hasSplit3pBase
              ? { cost: liveTotals.third_party_cost_usd || 0, tokens: liveTotals.third_party_tokens || 0 }
              : { cost: 0, tokens: 0 })
          : { cost: liveTotals.gemini_cost_usd ?? liveTotals.cost_usd ?? 0, tokens: liveTotals.gemini_tokens ?? liveTotals.tokens ?? 0 });
    const deltaCost = Math.max(0, currPool.cost - basePool.cost);
    const deltaTok = Math.max(0, currPool.tokens - basePool.tokens);
    effectiveDeltaUsd = deltaCost > 0 ? deltaCost : (deltaTok > 0 ? (deltaTok / 1_000_000) * 3.0 : 0);
  } else {
    const windowStartMs = baseline.recorded_at_ms;
    const windowEndMs = latest.recorded_at_ms;
    let winCost = 0;
    let winTok = 0;
    for (const s of accountSteps) {
      if (s.ts_ms >= windowStartMs && s.ts_ms <= windowEndMs) {
        if (classifyQuotaBucket(s.model_id || s.raw_model_id || '') !== bucket) continue;
        winCost += s.cost_usd_est;
        winTok += s.total_tokens;
      }
    }
    effectiveDeltaUsd = winCost > 0 ? winCost : (winTok > 0 ? (winTok / 1_000_000) * 3.0 : 0);
  }

  let capacity = referenceWindowCapacityUsd(account.tier, windowName);
  let formulaId = 'builtin_default';
  const tRefMs = accountSnapshots.reduce((acc, s) => Math.max(acc, s.recorded_at_ms || 0), 0);
  const winSamples = collectSoloWindowSamplesNode(account.id, windowName, bucket, accountSnapshots, baselines, ledger);
  const fit = fitWlsOriginCapacityNode(winSamples, tRefMs);
  if (fit) {
    capacity = fit.capacity;
    formulaId = 'solo_window_calibrated';
  } else if (windowName === 'weekly') {
    const s5 = collectSoloWindowSamplesNode(account.id, '5h', bucket, accountSnapshots, baselines, ledger);
    const fit5 = fitWlsOriginCapacityNode(s5, tRefMs);
    if (fit5) {
      capacity = fit5.capacity * estimateWeeklyTo5hRatioNode(accountSnapshots, bucket);
      formulaId = 'solo_5h_derived_weekly';
    }
  }
  const myRawUnclamped = capacity > 0 ? (effectiveDeltaUsd / capacity) * 100.0 : 0;
  const truncatedByPoolCap = myRawUnclamped > poolRaw + 0.5;
  const myRaw = Math.min(poolRaw, Math.max(0, myRawUnclamped));
  const poolUsedDeltaPct = roundNum(poolRaw, 1);
  const myEstPct = Math.min(poolUsedDeltaPct, roundNum(myRaw, 1));
  const othersEstPct = roundNum(Math.max(0, poolUsedDeltaPct - myEstPct), 1);
  const budgetPct = roundNum(account.share_budget_pct, 2);

  let level = 'ok';
  if (budgetPct <= 0) {
    level = myEstPct > 0 ? 'over' : 'ok';
  } else if (myEstPct >= budgetPct) {
    level = 'over';
  } else if (myEstPct >= budgetPct * 0.8) {
    level = 'warn';
  }

  return {
    share: {
      window: windowName,
      pool_used_delta_pct: poolUsedDeltaPct,
      my_est_pct: myEstPct,
      others_est_pct: othersEstPct,
      budget_pct: budgetPct,
      level,
      precision: 'estimated',
      formula_id: formulaId,
      truncated_by_pool_cap: truncatedByPoolCap,
    },
    bucket,
  };
}

function pickLatestQuota(snaps, windowName, bucketFilter = null) {
  let best = null;
  for (let i = 0; i < snaps.length; i += 1) {
    const s = snaps[i];
    if (s.window !== windowName) continue;
    if (bucketFilter && s.bucket !== bucketFilter) continue;
    if (!best) {
      best = { snap: s, idx: i };
      continue;
    }
    if (s.recorded_at_ms > best.snap.recorded_at_ms) {
      best = { snap: s, idx: i };
    } else if (s.recorded_at_ms === best.snap.recorded_at_ms) {
      if (!bucketFilter && best.snap.bucket !== 'gemini' && s.bucket === 'gemini') {
        best = { snap: s, idx: i };
      } else if (s.bucket === best.snap.bucket && i > best.idx) {
        best = { snap: s, idx: i };
      }
    }
  }
  return best ? best.snap : null;
}

function buildEnrichedLedger(allRecords, env) {
  const { config, ledger, validAccountIds, detectedFp, detectedAccountId } = env;
  const agg = aggregateLedgerFromRecords(allRecords, config, validAccountIds);

  const normalizedSnaps = ledger.quota_snapshots
    .map((raw, origIdx) => ({ snap: normalizeQuotaSnapshot(raw), origIdx }))
    .filter(item => Boolean(item.snap))
    .sort((a, b) => a.snap.recorded_at_ms - b.snap.recorded_at_ms || a.origIdx - b.origIdx)
    .map(item => item.snap);

  const accounts = config.accounts.map(acc => {
    const accSnaps = normalizedSnaps.filter(s => s.account_id === acc.id);
    const latestGemini5h = pickLatestQuota(accSnaps, '5h', 'gemini');
    const latestGeminiWeekly = pickLatestQuota(accSnaps, 'weekly', 'gemini');
    const latest3p5h = pickLatestQuota(accSnaps, '5h', '3p');
    const latest3pWeekly = pickLatestQuota(accSnaps, 'weekly', '3p');
    const latest5h = pickLatestQuota(accSnaps, '5h');
    const latestWeekly = pickLatestQuota(accSnaps, 'weekly');
    const liveTokens = agg.tokensByAccount.get(acc.id) || 0;
    const liveCostUsd = agg.costByAccount.get(acc.id) || 0;
    const livePoolTotals = {
      tokens: liveTokens,
      cost_usd: liveCostUsd,
      gemini_tokens: agg.geminiTokensByAccount.get(acc.id) || 0,
      gemini_cost_usd: agg.geminiCostByAccount.get(acc.id) || 0,
      third_party_tokens: agg.thirdPartyTokensByAccount.get(acc.id) || 0,
      third_party_cost_usd: agg.thirdPartyCostByAccount.get(acc.id) || 0,
    };
    const accSteps = agg.stepsByAccount.get(acc.id) || [];
    const share5h = computeFamilyShareForWindow(acc, accSnaps, accSteps, livePoolTotals, liveCostUsd, ledger, '5h');
    const shareWeekly = computeFamilyShareForWindow(acc, accSnaps, accSteps, livePoolTotals, liveCostUsd, ledger, 'weekly');

    return {
      id: acc.id,
      label: acc.label,
      tier: acc.tier,
      is_family_pool: Boolean(acc.is_family_pool),
      share_budget_pct: roundNum(acc.share_budget_pct, 2),
      auto_match_fingerprint: acc.auto_match_fingerprint || '',
      attributed_tokens_total: liveTokens,
      attributed_cost_usd_est: roundNum(liveCostUsd, 6),
      latest_quota_5h: latest5h,
      latest_quota_weekly: latestWeekly,
      latest_quota_gemini_5h: latestGemini5h,
      latest_quota_gemini_weekly: latestGeminiWeekly,
      latest_quota_3p_5h: latest3p5h,
      latest_quota_3p_weekly: latest3pWeekly,
      family_share: share5h?.share ?? shareWeekly?.share ?? null,
      family_share_5h: share5h?.share ?? null,
      family_share_weekly: shareWeekly?.share ?? null,
      family_share_5h_bucket: share5h?.bucket ?? null,
      family_share_weekly_bucket: shareWeekly?.bucket ?? null,
    };
  });

  return {
    active_account_id: config.active_account_id || '',
    quota_auto_cli: Boolean(config.quota_auto_cli),
    usd_cny_rate: roundNum(config.usd_cny_rate, 4),
    pricing_overrides: config.pricing_overrides.map(o => ({
      model_pattern: String(o?.model_pattern ?? ''),
      input_per_m: Number(o?.input_per_m ?? 0) || 0,
      cache_write_per_m: Number(o?.cache_write_per_m ?? 0) || 0,
      cache_read_per_m: Number(o?.cache_read_per_m ?? 0) || 0,
      output_per_m: Number(o?.output_per_m ?? 0) || 0,
    })),
    detected_fingerprint: detectedFp ?? null,
    detected_account_id: detectedAccountId ?? null,
    unclaimed_fingerprints: agg.unclaimedFingerprints,
    accounts,
    unattributed_sessions: agg.unattributedSessions,
    unattributed_tokens: agg.unattributedTokens,
    quota_snapshots: normalizedSnaps.slice().sort((a, b) => b.recorded_at_ms - a.recorded_at_ms),
    solo_claimed_snapshot_ids: ledger.solo_claimed_snapshot_ids,
    solo_windows: ledger.solo_windows,
  };
}

function pickActiveSessionRecord(records, preferredSessionId = '') {
  if (!Array.isArray(records) || records.length === 0) return null;
  if (preferredSessionId) {
    const exact = records.find(r => r.session_id === preferredSessionId);
    if (exact) return exact;
  }
  const topLevel = records.filter(r => !r.parent_session_id);
  const pool = topLevel.length > 0 ? topLevel : records;
  return pool.slice().sort((a, b) => (b.sessionMeta?.last_modified_ms || 0) - (a.sessionMeta?.last_modified_ms || 0))[0] || null;
}

function buildKpis(filteredSteps, sessionsCount, cacheWastedTokensEst, usdCnyRate, nowMs) {
  let freshInput = 0;
  let cacheWrite = 0;
  let cacheRead = 0;
  let visibleOutput = 0;
  let thinking = 0;
  let billedOutput = 0;
  let costUsd = 0;
  let cacheSavedUsd = 0;
  let filteredSpeedSamples = 0;
  const ttfts = [];
  const latencies = [];

  let latestTtftTs = -Infinity;
  let latestTtftStepIdx = -Infinity;
  let ttftLatestMs = null;

  for (const s of filteredSteps) {
    freshInput += s.fresh_input;
    cacheWrite += s.cache_write;
    cacheRead += s.cache_read;
    visibleOutput += s.visible_output;
    thinking += s.thinking;
    billedOutput += s.billed_output;
    costUsd += s.cost_usd_est;
    cacheSavedUsd += s.cache_saved_usd_est;
    if (s.is_filtered_sample || s.filter_reason) filteredSpeedSamples += 1;

    if (isFiniteNum(s.ttft_ms)) {
      ttfts.push(s.ttft_ms);
      if (s.ts_ms > latestTtftTs || (s.ts_ms === latestTtftTs && s.step_index >= latestTtftStepIdx)) {
        latestTtftTs = s.ts_ms;
        latestTtftStepIdx = s.step_index;
        ttftLatestMs = roundNum(s.ttft_ms, 1);
      }
    }
    if (isFiniteNum(s.latency_ms)) {
      latencies.push(s.latency_ms);
    }
  }

  const totalTokens = freshInput + cacheWrite + cacheRead + visibleOutput + thinking;
  const cacheDenom = freshInput + cacheWrite + cacheRead;
  const cacheHitRate = cacheDenom > 0 ? roundNum((cacheRead / cacheDenom) * 100, 2) : 0.0;
  const recent = safeRecentSpeed(filteredSteps, nowMs);
  const roundedCostUsd = roundNum(costUsd, 6);

  return {
    precision_tokens: 'exact',
    precision_cost: 'estimated',
    sessions_count: sessionsCount,
    requests_count: filteredSteps.length,
    fresh_input_tokens: freshInput,
    cache_write_tokens: cacheWrite,
    cache_read_tokens: cacheRead,
    visible_output_tokens: visibleOutput,
    thinking_tokens: thinking,
    billed_output_tokens: billedOutput,
    total_tokens: totalTokens,
    cache_hit_rate: cacheHitRate,
    cache_saved_tokens: cacheRead,
    ttft_latest_ms: ttftLatestMs,
    ttft_p50_ms: safePercentile(ttfts, 50),
    ttft_p95_ms: safePercentile(ttfts, 95),
    latency_p50_ms: safePercentile(latencies, 50),
    tps_e2e_weighted: safeWeightedTps(filteredSteps, 'e2e'),
    tps_decode_weighted: safeWeightedTps(filteredSteps, 'decode'),
    recent_15m_tps_e2e: recent.recent_15m_tps_e2e,
    recent_15m_tps_decode: recent.recent_15m_tps_decode,
    recent_15m_samples: recent.recent_15m_samples,
    recent_fallback_used: recent.recent_fallback_used,
    cost_usd_est: roundedCostUsd,
    cost_cny_est: roundNum(roundedCostUsd * usdCnyRate, 6),
    cache_saved_usd_est: roundNum(cacheSavedUsd, 6),
    cache_wasted_tokens_est: toInt(cacheWastedTokensEst, 0),
    filtered_speed_samples: filteredSpeedSamples,
  };
}

/**
 * 1. Full multi-dimensional UsageDashboard (`契约.md` §4.1 & §8.3).
 */
export async function getUsageDashboard(opts = {}) {
  const env = resolveOptions(opts);
  const query = opts.query && typeof opts.query === 'object' ? opts.query : {};
  const forceRefresh = Boolean(query.force_refresh ?? opts.forceRefresh);
  const { records, indexStale } = await syncAndLoadIndex(env, {
    forceRefresh,
    lockTimeoutMs: opts.lockTimeoutMs,
  });

  const speedMode = query.speed_mode === 'decode'
    ? 'decode'
    : (query.speed_mode === 'e2e' ? 'e2e' : env.config.overlay_speed_mode);
  const rangeInfo = resolveTimeRange(query, env.nowMs);
  const filterModel = typeof query.model === 'string' ? query.model.trim() : '';
  const filterModelLower = filterModel.toLowerCase();
  const filterAccountId = typeof query.account_id === 'string' ? query.account_id.trim() : '';
  const filterWorkspace = typeof query.workspace === 'string' ? query.workspace.trim() : '';
  const filterSearch = typeof query.search === 'string' ? query.search.trim() : '';
  const filterSearchLower = filterSearch.toLowerCase();
  const rawLifecycle = typeof query.lifecycle_state === 'string' ? query.lifecycle_state.trim() : 'all';
  const filterLifecycleState = ALLOWED_LIFECYCLE_STATES.has(rawLifecycle) ? rawLifecycle : 'all';
  const filterTag = typeof query.tag === 'string' ? query.tag.trim() : '';
  const filterTagLower = filterTag.toLowerCase();
  const includeExcluded = Boolean(query.include_excluded);

  // Available filter options across all indexed sessions (including excluded & archived).
  const availableModelsSet = new Set();
  const availableWorkspacesSet = new Set();
  const availableTagsSet = new Set();
  const availableProjectsMap = new Map();
  for (const rec of records) {
    if (rec.workspace) availableWorkspacesSet.add(rec.workspace);
    if (rec.project_id || rec.project_label) {
      const pKey = rec.project_id || `ws:${rec.project_label}`;
      if (!availableProjectsMap.has(pKey)) {
        availableProjectsMap.set(pKey, {
          project_id: rec.project_id || '',
          label: rec.project_label || rec.workspace || rec.project_id.slice(0, 8),
        });
      }
    }
    if (Array.isArray(rec.annotation?.tags)) {
      for (const t of rec.annotation.tags) {
        if (t) availableTagsSet.add(t);
      }
    }
    for (const s of rec.steps) {
      if (s.model_display && s.model_display !== 'Unknown') availableModelsSet.add(s.model_display);
    }
    if (rec.sessionMeta?.model_display && rec.sessionMeta.model_display !== 'Unknown') {
      availableModelsSet.add(rec.sessionMeta.model_display);
    }
  }

  const includedRecords = records.filter(r => !r.annotation?.exclude_from_totals);

  // Filter sessions & steps directly from authoritative `ledger_steps`.
  // Excluded sessions NEVER count into KPIs, models, series, radar, heatmap, cache diagnostics, or ledger totals.
  const nonTimeMatchedSteps = [];
  const filteredIncludedRecords = [];
  const filteredSteps = [];
  const filteredStepsBySession = new Map();
  const sessionSummaries = [];

  for (const rec of records) {
    const isExcluded = Boolean(rec.annotation?.exclude_from_totals);
    if (isExcluded && !includeExcluded) continue;

    if (!recordMatchesNonTimeFilters(rec, {
      workspace: filterWorkspace,
      searchLower: filterSearchLower,
      lifecycleState: filterLifecycleState,
      tagLower: filterTagLower,
    })) {
      continue;
    }

    const nonForkSteps = rec.steps.filter(s => !s.is_fork_deduped);
    const accountMatchedSteps = filterAccountId
      ? nonForkSteps.filter(s => (s.account_id || 'unattributed') === filterAccountId)
      : nonForkSteps;
    const modelMatchedSteps = filterModelLower
      ? accountMatchedSteps.filter(s => modelMatchesFilter(s.model_id, s.model_display, filterModelLower))
      : accountMatchedSteps;

    if (!isExcluded) {
      for (const s of modelMatchedSteps) {
        nonTimeMatchedSteps.push(s);
      }
    }

    const inRangeSteps = modelMatchedSteps.filter(s => s.ts_ms >= rangeInfo.fromMs && s.ts_ms <= rangeInfo.toMs);
    const hasSteps = nonForkSteps.length > 0;
    const emptyMatchesAccount = !filterAccountId || (rec.account_id || 'unattributed') === filterAccountId;
    const emptySessionInRange = !hasSteps &&
      emptyMatchesAccount &&
      modelMatchesFilter(rec.sessionMeta?.model_id, rec.sessionMeta?.model_display, filterModelLower) &&
      (rec.sessionMeta?.last_modified_ms || 0) >= rangeInfo.fromMs &&
      (rec.sessionMeta?.last_modified_ms || 0) <= rangeInfo.toMs;

    if (inRangeSteps.length === 0 && !emptySessionInRange) {
      continue;
    }

    sessionSummaries.push(summarizeSessionRow(rec, inRangeSteps, env.accountLabelById));
    if (!isExcluded) {
      filteredIncludedRecords.push(rec);
      filteredStepsBySession.set(rec.session_id, inRangeSteps);
      for (const s of inRangeSteps) filteredSteps.push(s);
    }
  }

  // Pinned sessions first, then last_modified_ms DESC, then session_id ASC.
  sessionSummaries.sort((a, b) => {
    const ap = a.annotation?.pinned ? 1 : 0;
    const bp = b.annotation?.pinned ? 1 : 0;
    if (ap !== bp) return bp - ap;
    return b.last_modified_ms - a.last_modified_ms || a.session_id.localeCompare(b.session_id);
  });

  // Pure display rollup (self + recursive non-excluded descendants matching step filters).
  // NEVER summed into global KPIs, models, series, radar, heatmap, ledger, or family share!
  const recordById = new Map(records.map(r => [r.session_id, r]));
  const rollupStepsCache = new Map();
  const matchingStepsForRollup = (rec) => {
    if (rollupStepsCache.has(rec.session_id)) {
      return rollupStepsCache.get(rec.session_id);
    }
    const precomputed = filteredStepsBySession.get(rec.session_id);
    if (precomputed) {
      rollupStepsCache.set(rec.session_id, precomputed);
      return precomputed;
    }
    const nonFork = rec.steps.filter(s => !s.is_fork_deduped);
    const accMatched = filterAccountId
      ? nonFork.filter(s => (s.account_id || 'unattributed') === filterAccountId)
      : nonFork;
    const modelMatched = filterModelLower
      ? accMatched.filter(s => modelMatchesFilter(s.model_id, s.model_display, filterModelLower))
      : accMatched;
    const out = modelMatched.filter(s => s.ts_ms >= rangeInfo.fromMs && s.ts_ms <= rangeInfo.toMs);
    rollupStepsCache.set(rec.session_id, out);
    return out;
  };
  for (const row of sessionSummaries) {
    const selfRec = recordById.get(row.session_id);
    const selfSteps = selfRec ? matchingStepsForRollup(selfRec) : [];
    const selfRawCost = selfSteps.reduce((acc, s) => acc + (isFiniteNum(s.cost_usd_est) ? Math.max(0, s.cost_usd_est) : 0), 0);
    let rollTokens = row.total_tokens;
    let rollCost = selfRawCost;
    const descIds = getRecursiveDescendantIds(row.session_id, recordById);
    for (const cid of descIds) {
      const desc = recordById.get(cid);
      if (!desc || desc.annotation?.exclude_from_totals) continue;
      const descSteps = matchingStepsForRollup(desc);
      for (const s of descSteps) {
        rollTokens += toInt(s.total_tokens, 0);
        rollCost += isFiniteNum(s.cost_usd_est) ? Math.max(0, s.cost_usd_est) : 0;
      }
    }
    row.rollup_total_tokens = rollTokens;
    row.rollup_cost_usd_est = roundNum(rollCost, 6);
  }

  const { cacheDiagnostics } = aggregateCacheDiagnostics(
    filteredIncludedRecords,
    includedRecords,
    env.nowMs,
    filteredStepsBySession,
  );
  const kpis = buildKpis(
    filteredSteps,
    filteredIncludedRecords.length,
    cacheDiagnostics.wasted_tokens_est,
    env.config.usd_cny_rate,
    env.nowMs,
  );

  const activeRec = pickActiveSessionRecord(
    filteredIncludedRecords.length > 0 ? filteredIncludedRecords : includedRecords,
  );
  let activeContext = makeEmptyActiveContext();
  if (activeRec) {
    activeContext = normalizeActiveContext(activeRec.contextPayload?.context_breakdown, {
      session_id: activeRec.session_id,
      model_id: activeRec.sessionMeta?.model_id,
      model_display: activeRec.sessionMeta?.model_display,
      current_tokens: activeRec.sessionMeta?.current_context,
      ...safeInferLimits(activeRec.sessionMeta?.model_id),
    });
    activeContext = refreshActiveContextTtl(
      activeContext,
      activeRec.sessionMeta?.last_step_ts_ms || activeRec.sessionMeta?.last_modified_ms,
      includedRecords,
      env.nowMs,
      env.config.ttl_override_sec,
    );
  }

  const enrichedLedger = buildEnrichedLedger(includedRecords, env);
  const availableProjects = [...availableProjectsMap.values()].sort(
    (a, b) => a.label.localeCompare(b.label) || a.project_id.localeCompare(b.project_id),
  );

  return {
    schema_version: 1,
    generated_at_ms: env.nowMs,
    index_stale: indexStale,
    speed_mode: speedMode,
    filters: {
      range: rangeInfo.range,
      model: filterModel,
      account_id: filterAccountId,
      workspace: filterWorkspace,
      search: filterSearch,
      lifecycle_state: filterLifecycleState,
      tag: filterTag,
      include_excluded: includeExcluded,
    },
    kpis,
    active_context: activeContext,
    cache_diagnostics: cacheDiagnostics,
    models: buildModelsRanking(filteredSteps),
    series: buildTimeSeries(filteredSteps, rangeInfo, env.nowMs),
    congestion_radar: safeBuildCongestionRadar(filteredSteps),
    heatmap_52w: buildHeatmap52w(nonTimeMatchedSteps, env.nowMs),
    sessions: sessionSummaries,
    available_models: [...availableModelsSet].sort((a, b) => a.localeCompare(b)),
    available_workspaces: [...availableWorkspacesSet].sort((a, b) => a.localeCompare(b)),
    available_tags: [...availableTagsSet].sort((a, b) => a.localeCompare(b)),
    available_projects: availableProjects,
    ledger: enrichedLedger,
  };
}

/**
 * 2. Full single-session detail (`契约.md` §4.2 & §8.3).
 * Uses metadata-only sync + single-subtree hydration so 300+ unrelated sessions are never parsed.
 */
function hydrateSubsetFromStore(store, sessionIds, env, summariesInfo) {
  const summariesMap = summariesInfo?.summaries instanceof Map ? summariesInfo.summaries : summariesInfo;
  const summariesStatus = summariesInfo?.summaries instanceof Map
    ? { summariesOk: Boolean(summariesInfo.summariesOk), ftsOk: Boolean(summariesInfo.ftsOk) }
    : { summariesOk: true, ftsOk: true };
  const uniqueIds = [...new Set(sessionIds.filter(Boolean))];
  const records = [];
  for (const sid of uniqueIds) {
    const row = store.getCachedSession(sid);
    if (!row) continue;
    const ledgerRows = store.getSessionLedgerSteps(sid);
    const attrRow = store.getAttribution(sid);
    const attrMap = attrRow ? new Map([[sid, attrRow]]) : new Map();
    const fallbackAcc = store.resolveAttributionReadOnly(
      sid,
      attrMap,
      env.ledger.session_accounts,
      env.validAccountIds,
    );
    const ann = store.getAnnotation(sid);
    records.push(
      hydrateCachedRow(
        row,
        ledgerRows,
        fallbackAcc,
        ann,
        env.accountLabelById,
        env.validAccountIds,
      ),
    );
  }
  attachSummariesAndHierarchy(records, summariesMap, env.accountLabelById, summariesStatus);
  return records;
}

export async function getUsageSession(opts = {}) {
  const env = resolveOptions(opts);
  const sessionId = typeof (opts.sessionId ?? opts.session_id) === 'string'
    ? String(opts.sessionId ?? opts.session_id).trim()
    : '';
  if (!sessionId) {
    throw makeUsageError('USAGE_SESSION_NOT_FOUND', '未找到指定会话。');
  }

  const forceRefresh = Boolean(opts.forceRefresh ?? opts.force_refresh);
  const files = scanConversationFiles(env.convDir, env.brainDir);
  const summariesInfo = safeLoadSummariesWithStatus(env.summariesDbPath);

  const inspectStore = (store, reparsedCount = 0) => {
    const parentMeta = store.getCachedSessionParentMeta();
    const { byId, childrenByParent } = buildParentChildIndexFromMeta(parentMeta, summariesInfo.summaries);
    if (!byId.has(sessionId)) {
      throw makeUsageError('USAGE_SESSION_NOT_FOUND', '未找到指定会话。');
    }
    const descIds = getDescendantIdsFromMeta(sessionId, childrenByParent);
    const subsetRecords = hydrateSubsetFromStore(store, [sessionId, ...descIds], env, summariesInfo);
    const recordById = new Map(subsetRecords.map(r => [r.session_id, r]));
    const target = recordById.get(sessionId);
    if (!target) {
      throw makeUsageError('USAGE_SESSION_NOT_FOUND', '未找到指定会话。');
    }

    const summary = summarizeSessionRow(target, target.steps, env.accountLabelById);

    // Pure display rollup (self + all non-fork steps of recursive non-excluded descendants).
    {
      let rollTokens = summary.total_tokens;
      let rollCost = target.steps
        .filter(s => !s.is_fork_deduped)
        .reduce((acc, s) => acc + (isFiniteNum(s.cost_usd_est) ? Math.max(0, s.cost_usd_est) : 0), 0);
      for (const cid of descIds) {
        const desc = recordById.get(cid);
        if (!desc || desc.annotation?.exclude_from_totals) continue;
        for (const s of desc.steps) {
          if (s.is_fork_deduped) continue;
          rollTokens += toInt(s.total_tokens, 0);
          rollCost += isFiniteNum(s.cost_usd_est) ? Math.max(0, s.cost_usd_est) : 0;
        }
      }
      summary.rollup_total_tokens = rollTokens;
      summary.rollup_cost_usd_est = roundNum(rollCost, 6);
    }

    let contextBreakdown = normalizeActiveContext(target.contextPayload?.context_breakdown, {
      session_id: target.session_id,
      model_id: target.sessionMeta?.model_id,
      model_display: target.sessionMeta?.model_display,
      current_tokens: target.sessionMeta?.current_context,
      ...safeInferLimits(target.sessionMeta?.model_id),
    });
    const ttlRes = applyCachedTtlToContext(
      contextBreakdown,
      target.sessionMeta?.last_step_ts_ms || target.sessionMeta?.last_modified_ms,
      store,
      env.stateDir,
      env.nowMs,
      env.config.ttl_override_sec,
      { invalidate: reparsedCount > 0 || forceRefresh, indexSig: getIndexFileSig(env.stateDir) },
    );
    contextBreakdown = ttlRes.context;

    // Separate subagent list — NEVER double-counted into parent tokens.
    const subagents = target.child_session_ids
      .map(cid => recordById.get(cid))
      .filter(Boolean)
      .map(child => {
        const childSummary = summarizeSessionRow(child, child.steps, env.accountLabelById);
        return {
          session_id: child.session_id,
          role: safeSanitizeText(child.role || child.agent_name || 'subagent', 32) || 'subagent',
          model_display: childSummary.model_display,
          total_tokens: childSummary.total_tokens,
          turns_count: childSummary.turns_count,
        };
      });

    const turns = normalizeTurns(target.contextPayload?.turns, target.steps);
    const compactions = normalizeCompactions(target.contextPayload?.compactions);
    const stepSeries = buildStepSeries(turns, target.steps);
    const lifecycleEvents = parseLifecycleEvents(store.getSessionEvents(sessionId), env.accountLabelById);

    return {
      ...summary,
      context_breakdown: contextBreakdown,
      compactions,
      subagents,
      turns,
      lifecycle_events: lifecycleEvents,
      step_series: stepSeries,
    };
  };

  try {
    return await withIndexLock(env.stateDir, async () => {
      const store = openUsageIndex(env.stateDir, { readOnly: false });
      try {
        const syncRes = syncAndLoadIndexLocked(store, env, files, summariesInfo, {
          forceRefresh,
          syncOnly: true,
        });
        return inspectStore(store, syncRes.reparsedCount);
      } finally {
        store.close();
      }
    }, { timeoutMs: opts.lockTimeoutMs });
  } catch (err) {
    if (err && err.code === 'INDEX_LOCK_BUSY' && !forceRefresh) {
      const roStore = openUsageIndex(env.stateDir, { readOnly: true });
      if (!roStore) {
        throw makeUsageError('USAGE_SESSION_NOT_FOUND', '未找到指定会话。');
      }
      try {
        return inspectStore(roStore, 0);
      } finally {
        roStore.close();
      }
    }
    throw err;
  }
}

function summarizeRecentTurn(turn) {
  const steps = Array.isArray(turn?.steps) ? turn.steps : [];
  let totalTokens = 0;
  let deltaContext = 0;
  let ttftMs = null;
  for (const s of steps) {
    totalTokens += toInt(s.total_tokens, 0);
    deltaContext += toSignedInt(s.delta_context, 0);
    if (isFiniteNum(s.ttft_ms)) ttftMs = roundNum(s.ttft_ms, 1);
  }
  return {
    turn_number: toInt(turn?.turn_number, 0),
    prompt_title: safeSanitizeText(turn?.prompt_title || `Turn ${toInt(turn?.turn_number, 0)}`, 48),
    ts_ms: toInt(turn?.ts_ms, 0),
    total_tokens: totalTokens,
    delta_context: deltaContext,
    ttft_ms: ttftMs,
    tps_e2e: safeWeightedTps(steps, 'e2e'),
    tps_decode: safeWeightedTps(steps, 'decode'),
  };
}

function compactQuotaForOverlay(q) {
  if (!q || typeof q !== 'object') return null;
  const out = {
    bucket: q.bucket,
    window: q.window,
    remaining_pct: q.remaining_pct,
  };
  if (q.reset_time_iso) out.reset_time_iso = q.reset_time_iso;
  return out;
}

function compactAccountForOverlay(a, includeDetails) {
  const base = {
    id: a.id,
    label: a.label,
    tier: a.tier,
    is_family_pool: Boolean(a.is_family_pool),
    share_budget_pct: a.share_budget_pct,
    attributed_tokens_total: a.attributed_tokens_total,
    attributed_cost_usd_est: a.attributed_cost_usd_est,
  };
  if (includeDetails) {
    if (a.latest_quota_5h) base.latest_quota_5h = compactQuotaForOverlay(a.latest_quota_5h);
    if (a.latest_quota_weekly) base.latest_quota_weekly = compactQuotaForOverlay(a.latest_quota_weekly);
    if (a.latest_quota_gemini_5h) base.latest_quota_gemini_5h = compactQuotaForOverlay(a.latest_quota_gemini_5h);
    if (a.latest_quota_gemini_weekly) base.latest_quota_gemini_weekly = compactQuotaForOverlay(a.latest_quota_gemini_weekly);
    if (a.latest_quota_3p_5h) base.latest_quota_3p_5h = compactQuotaForOverlay(a.latest_quota_3p_5h);
    if (a.latest_quota_3p_weekly) base.latest_quota_3p_weekly = compactQuotaForOverlay(a.latest_quota_3p_weekly);
    if (a.family_share) base.family_share = a.family_share;
    if (a.family_share_5h) base.family_share_5h = a.family_share_5h;
    if (a.family_share_weekly) base.family_share_weekly = a.family_share_weekly;
    if (a.family_share_5h_bucket) base.family_share_5h_bucket = a.family_share_5h_bucket;
    if (a.family_share_weekly_bucket) base.family_share_weekly_bucket = a.family_share_weekly_bucket;
  }
  return base;
}

function stripNonActiveAccountDetails(snapshot) {
  const ledger = snapshot.popover?.ledger;
  if (!ledger || !Array.isArray(ledger.accounts)) return;
  const activeId = ledger.active_account_id || ledger.detected_account_id || snapshot.capsule?.account_id || '';
  for (const acc of ledger.accounts) {
    if (!acc || acc.id === activeId) continue;
    delete acc.latest_quota_5h;
    delete acc.latest_quota_weekly;
    delete acc.latest_quota_gemini_5h;
    delete acc.latest_quota_gemini_weekly;
    delete acc.latest_quota_3p_5h;
    delete acc.latest_quota_3p_weekly;
    delete acc.family_share;
    delete acc.family_share_5h;
    delete acc.family_share_weekly;
    delete acc.family_share_5h_bucket;
    delete acc.family_share_weekly_bucket;
  }
}

function trimOverlaySnapshotToBudget(snapshot, maxBytes = OVERLAY_MAX_BYTES - 128) {
  const sizeOf = obj => Buffer.byteLength(JSON.stringify(obj), 'utf8');
  if (sizeOf(snapshot) <= maxBytes) return snapshot;

  // Step 0: drop quota/share details on non-active accounts first while preserving active dual-pool data
  stripNonActiveAccountDetails(snapshot);
  if (sizeOf(snapshot) <= maxBytes) return snapshot;

  // Step 1: trim recent_turns from 8 down to 4 -> 2 -> 0
  for (const cap of [4, 2, 0]) {
    if (sizeOf(snapshot) <= maxBytes) return snapshot;
    if (Array.isArray(snapshot.popover?.session?.recent_turns)) {
      snapshot.popover.session.recent_turns =
        cap === 0 ? [] : snapshot.popover.session.recent_turns.slice(-cap);
    }
  }
  // Step 2: trim top_hogs from 5 down to 3 -> 0
  for (const cap of [3, 1, 0]) {
    if (sizeOf(snapshot) <= maxBytes) return snapshot;
    if (Array.isArray(snapshot.popover?.context?.top_hogs)) {
      snapshot.popover.context.top_hogs = snapshot.popover.context.top_hogs.slice(0, cap);
    }
  }
  // Step 3: trim accounts list in popover ledger
  for (const cap of [6, 3, 1, 0]) {
    if (sizeOf(snapshot) <= maxBytes) return snapshot;
    if (Array.isArray(snapshot.popover?.ledger?.accounts)) {
      snapshot.popover.ledger.accounts = snapshot.popover.ledger.accounts.slice(0, cap);
    }
  }
  // Step 4: drop compat duplicate quota fields on remaining account if still over budget
  if (sizeOf(snapshot) > maxBytes && Array.isArray(snapshot.popover?.ledger?.accounts)) {
    for (const acc of snapshot.popover.ledger.accounts) {
      if (!acc) continue;
      delete acc.latest_quota_5h;
      delete acc.latest_quota_weekly;
      delete acc.family_share;
    }
  }
  // Step 5: trim family_summary & survival_curve if still somehow over budget
  if (sizeOf(snapshot) > maxBytes && Array.isArray(snapshot.popover?.ledger?.family_summary)) {
    snapshot.popover.ledger.family_summary = snapshot.popover.ledger.family_summary.slice(0, 1);
  }
  if (sizeOf(snapshot) > maxBytes && Array.isArray(snapshot.popover?.speed?.cache_diagnostics?.survival_curve)) {
    snapshot.popover.speed.cache_diagnostics.survival_curve = snapshot.popover.speed.cache_diagnostics.survival_curve.slice(0, 4);
  }
  return snapshot;
}

/**
 * 3. Lightweight UsageOverlaySnapshot (< 8 KB), atomically written to `<stateDir>/overlay-snapshot.json` (`契约.md` §4.3).
 * B10 fast path: dirty-check short-circuit (zero lock / zero disk writes on idle ticks),
 * persistent DatabaseSync reuse when `keepStoreOpen: true`, single-session hydration,
 * cached TTL profile, and SQL-aggregated ledger/recent-speed queries.
 */
export function closeUsageStore(stateDir = null) {
  closePersistentUsageStore(stateDir);
}

export { resetOverlayFastCache };

const LEDGER_FAST_HELPERS = {
  normalizeQuotaSnapshot,
  pickLatestQuota,
  computeFamilyShareForWindow,
};

export async function refreshOverlaySnapshot(opts = {}) {
  const env = resolveOptions(opts);
  const preferredSessionId = typeof (opts.sessionId ?? opts.session_id) === 'string'
    ? String(opts.sessionId ?? opts.session_id).trim()
    : '';
  const strictSessionMatch = Boolean(opts.strictSessionMatch ?? opts.strict_session_match);
  const writeFile = opts.writeFile !== false;
  const forceRefresh = Boolean(opts.forceRefresh);
  const keepStoreOpen = Boolean(opts.keepStoreOpen);

  const files = scanConversationFiles(env.convDir, env.brainDir);
  const signature = computeOverlayDirtySignature(env, files, preferredSessionId, strictSessionMatch);

  if (!forceRefresh) {
    const idleHit = tryGetIdleOverlaySnapshot(env.stateDir, signature, preferredSessionId, env.nowMs, writeFile);
    if (idleHit) {
      return idleHit;
    }
  }

  const summariesInfo = safeLoadSummariesWithStatus(env.summariesDbPath);

  const buildFromStore = (store, { reparsedCount = 0, deletedCount = 0, mutatedCount = 0 } = {}) => {
    const parentMeta = store.getCachedSessionParentMeta();
    const activeSid = pickActiveSessionIdFromMeta(
      parentMeta,
      summariesInfo.summaries,
      preferredSessionId,
      strictSessionMatch,
    );
    const activeRec = activeSid
      ? (hydrateSubsetFromStore(store, [activeSid], env, summariesInfo)[0] || null)
      : null;
    const activeSteps = activeRec ? activeRec.steps.filter(s => !s.is_fork_deduped) : [];

    // Compute cache diagnostics strictly for the active session without pooling all sessions twice.
    const { cacheDiagnostics } = aggregateCacheDiagnostics(activeRec ? [activeRec] : [], [], env.nowMs);
    let activeContext = makeEmptyActiveContext();
    let lastStepTsMs = 0;
    let effectiveTtlMs = 0;
    if (activeRec) {
      activeContext = normalizeActiveContext(activeRec.contextPayload?.context_breakdown, {
        session_id: activeRec.session_id,
        model_id: activeRec.sessionMeta?.model_id,
        model_display: activeRec.sessionMeta?.model_display,
        current_tokens: activeRec.sessionMeta?.current_context,
        ...safeInferLimits(activeRec.sessionMeta?.model_id),
      });
      lastStepTsMs = activeRec.sessionMeta?.last_step_ts_ms || activeRec.sessionMeta?.last_modified_ms || 0;
      const ttlRes = applyCachedTtlToContext(
        activeContext,
        lastStepTsMs,
        store,
        env.stateDir,
        env.nowMs,
        env.config.ttl_override_sec,
        {
          invalidate: forceRefresh || reparsedCount > 0 || deletedCount > 0,
          indexSig: signature.indexSig,
        },
      );
      activeContext = ttlRes.context;
      effectiveTtlMs = ttlRes.effectiveTtlMs;
      activeContext.top_hogs = activeContext.top_hogs.slice(0, 5);
    }

    const strictUnindexedSession = Boolean(strictSessionMatch && preferredSessionId && !activeRec);
    const recentRows = loadRecentSpeedRowsForWindow(store, env.nowMs, 15);
    const speedSteps = activeSteps.length > 0 ? activeSteps : (strictUnindexedSession ? [] : recentRows);
    const ttfts = speedSteps.map(s => s.ttft_ms).filter(isFiniteNum);
    const latestTtftStep = speedSteps.slice().reverse().find(s => isFiniteNum(s.ttft_ms));
    const recent = safeRecentSpeed(recentRows.length > 0 ? recentRows : speedSteps, env.nowMs);
    const sessionSummary = activeRec ? summarizeSessionRow(activeRec, activeSteps, env.accountLabelById) : null;

    const { agg, enrichedLedger } = buildEnrichedLedgerFromStore(store, env, LEDGER_FAST_HELPERS);
    const statsPath = path.join(env.stateDir, ACCOUNT_STATS_FILENAME);
    const prevStatsSig = getPrevStatsSig(env.stateDir, preferredSessionId);
    if (
      reparsedCount > 0 ||
      deletedCount > 0 ||
      mutatedCount > 0 ||
      forceRefresh ||
      prevStatsSig !== signature.statsSig ||
      !fs.existsSync(statsPath)
    ) {
      writeAccountStatsFromAggSafe(env.stateDir, agg, env.nowMs);
    }

    const activeAccountId = enrichedLedger.active_account_id || enrichedLedger.detected_account_id || activeRec?.account_id || '';
    const activeAccObj = enrichedLedger.accounts.find(a => a.id === activeAccountId) || null;
    const orderedAccounts = activeAccObj
      ? [activeAccObj, ...enrichedLedger.accounts.filter(a => a.id !== activeAccObj.id)]
      : enrichedLedger.accounts;
    const familySummary = [];
    for (const a of orderedAccounts) {
      if (a.family_share_5h) {
        familySummary.push({
          account_id: a.id,
          account_label: a.label,
          bucket: a.family_share_5h_bucket || null,
          ...a.family_share_5h,
        });
      }
      if (a.family_share_weekly) {
        familySummary.push({
          account_id: a.id,
          account_label: a.label,
          bucket: a.family_share_weekly_bucket || null,
          ...a.family_share_weekly,
        });
      }
    }
    const activeFamily =
      activeAccObj?.family_share_5h ||
      activeAccObj?.family_share_weekly ||
      activeAccObj?.family_share ||
      familySummary[0] ||
      null;
    const overlayAccounts = orderedAccounts
      .slice(0, 12)
      .map(a => compactAccountForOverlay(a, activeAccObj ? a.id === activeAccObj.id : false));

    const recentTurns = activeRec
      ? normalizeTurns(activeRec.contextPayload?.turns, activeRec.steps).slice(-8).map(summarizeRecentTurn)
      : [];

    const tpsE2e = safeWeightedTps(speedSteps, 'e2e');
    const tpsDecode = safeWeightedTps(speedSteps, 'decode');

    const snapshot = {
      schema_version: 1,
      updated_at_ms: env.nowMs,
      enabled: Boolean(env.config.enabled && env.config.overlay_enabled),
      overlay_slots: env.config.overlay_slots,
      speed_mode: env.config.overlay_speed_mode,
      compact_warn_pct: env.config.compact_warn_pct,
      ttl_warn_sec: env.config.ttl_warn_sec,
      ttl_override_sec: env.config.ttl_override_sec,
      capsule: {
        ctx_pct: activeRec ? activeContext.fill_pct : null,
        ctx_tokens: activeRec ? activeContext.current_tokens : 0,
        ctx_limit: activeContext.effective_limit,
        cache_hit_rate: sessionSummary ? sessionSummary.cache_hit_rate : 0.0,
        ttl_remaining_sec: activeContext.ttl_remaining_sec,
        tps_e2e: tpsE2e,
        tps_decode: tpsDecode,
        ttft_ms: latestTtftStep ? roundNum(latestTtftStep.ttft_ms, 1) : null,
        account_id: activeAccountId || 'unattributed',
        account_label: activeAccObj ? activeAccObj.label : (activeAccountId && activeAccountId !== 'unattributed' ? activeAccountId : '未归属'),
        family_my_pct: activeFamily ? activeFamily.my_est_pct : null,
        family_budget_pct: activeFamily ? activeFamily.budget_pct : null,
        family_level: activeFamily ? activeFamily.level : null,
      },
      popover: {
        context: activeContext,
        speed: {
          ttft_p50_ms: safePercentile(ttfts, 50),
          ttft_p95_ms: safePercentile(ttfts, 95),
          tps_e2e: tpsE2e,
          tps_decode: tpsDecode,
          recent_15m_tps_e2e: recent.recent_15m_tps_e2e,
          recent_15m_tps_decode: recent.recent_15m_tps_decode,
          cache_diagnostics: cacheDiagnostics,
        },
        session: {
          session_id: activeRec ? activeRec.session_id : (strictUnindexedSession ? preferredSessionId : ''),
          title: activeRec ? activeRec.title : '',
          turns_count: sessionSummary ? sessionSummary.turns_count : 0,
          recent_turns: recentTurns,
        },
        ledger: {
          active_account_id: enrichedLedger.active_account_id,
          detected_account_id: enrichedLedger.detected_account_id || null,
          accounts: overlayAccounts,
          family_summary: familySummary.slice(0, 4),
        },
      },
    };

    trimOverlaySnapshotToBudget(snapshot, OVERLAY_MAX_BYTES - 128);
    if (writeFile) {
      const outPath = path.join(env.stateDir, OVERLAY_SNAPSHOT_FILENAME);
      atomicWriteJson(outPath, snapshot);
    }
    const afterSig = computeOverlayDirtySignature(env, files, preferredSessionId, strictSessionMatch);
    storeCachedOverlaySnapshot(
      env.stateDir,
      preferredSessionId,
      afterSig,
      { snapshot, lastStepTsMs, effectiveTtlMs },
      writeFile,
    );
    return snapshot;
  };

  try {
    return await withIndexLock(env.stateDir, async () => {
      const handle = acquireUsageStore(env.stateDir, { readOnly: false, keepOpen: keepStoreOpen });
      try {
        const syncRes = syncAndLoadIndexLocked(handle.store, env, files, summariesInfo, {
          forceRefresh,
          syncOnly: true,
        });
        return buildFromStore(handle.store, syncRes);
      } finally {
        releaseUsageStore(handle, { keepOpen: keepStoreOpen });
      }
    }, { timeoutMs: opts.lockTimeoutMs });
  } catch (err) {
    if (err && err.code === 'INDEX_LOCK_BUSY' && !forceRefresh) {
      const roStore = openUsageIndex(env.stateDir, { readOnly: true });
      if (roStore) {
        try {
          return buildFromStore(roStore, {});
        } finally {
          roStore.close();
        }
      }
    }
    throw err;
  }
}

/**
 * 4. Invalidates only `source_present = 1` cache entries so archived rows, `ledger_steps`
 * attributions, `session_events`, and `session_annotations` are 100% preserved (`Contract §8.1`).
 */
export async function rebuildUsageIndex(opts = {}) {
  const started = Date.now();
  const env = resolveOptions(opts);
  const { records, preservedArchived } = await syncAndLoadIndex(env, {
    forceRefresh: true,
    invalidatePresentFirst: true,
    lockTimeoutMs: opts.lockTimeoutMs,
  });
  resetOverlayFastCache(env.stateDir);
  await refreshOverlaySnapshot({ ...opts, forceRefresh: true, nowMs: env.nowMs });
  return {
    indexed_sessions: records.length,
    preserved_archived: preservedArchived,
    duration_ms: Math.max(0, Date.now() - started),
  };
}

/**
 * 6. Assign account attribution to a full session or step range `[startStepIdx, endStepIdx]`.
 */
export async function assignUsageSteps(opts = {}) {
  const env = resolveOptions(opts);
  const sessionId = typeof (opts.sessionId ?? opts.session_id) === 'string'
    ? String(opts.sessionId ?? opts.session_id).trim()
    : '';
  const rawAccountId = typeof (opts.accountId ?? opts.account_id) === 'string'
    ? String(opts.accountId ?? opts.account_id).trim()
    : '';
  if (!sessionId) {
    throw makeUsageError('CONFIG_INVALID', '缺少 session_id。');
  }
  const cleanAccountId = rawAccountId || 'unattributed';
  if (cleanAccountId !== 'unattributed' && env.validAccountIds && !env.validAccountIds.has(cleanAccountId)) {
    throw makeUsageError('CONFIG_INVALID', `未知账号 ID: ${cleanAccountId}`);
  }

  const rawStart = opts.startStepIdx ?? opts.start_step_idx;
  const rawEnd = opts.endStepIdx ?? opts.end_step_idx;
  const hasStart = rawStart !== null && rawStart !== undefined && rawStart !== '';
  const hasEnd = rawEnd !== null && rawEnd !== undefined && rawEnd !== '';
  const hasRange = hasStart && hasEnd;
  let startIdx = null;
  let endIdx = null;
  if (hasRange) {
    startIdx = Number(rawStart);
    endIdx = Number(rawEnd);
    if (!Number.isInteger(startIdx) || !Number.isInteger(endIdx) || startIdx < 0 || endIdx < 0 || startIdx > endIdx) {
      throw makeUsageError('CONFIG_INVALID', 'start_step_idx 与 end_step_idx 必须为非负整数且 start_step_idx <= end_step_idx。');
    }
  } else if (hasStart !== hasEnd) {
    throw makeUsageError('CONFIG_INVALID', 'start_step_idx 与 end_step_idx 必须同时指定或同时省略。');
  }

  const rawCascade = opts.cascade_subagents ?? opts.cascadeSubagents;
  const cascadeSubagents = hasRange
    ? false
    : (rawCascade === undefined || rawCascade === null ? true : Boolean(rawCascade));

  const files = scanConversationFiles(env.convDir, env.brainDir);
  const summariesInfo = safeLoadSummariesWithStatus(env.summariesDbPath);

  return withIndexLock(env.stateDir, async () => {
    const store = openUsageIndex(env.stateDir, { readOnly: false });
    try {
      const { records: syncedRecords } = syncAndLoadIndexLocked(store, env, files, summariesInfo);
      const recordsById = new Map(syncedRecords.map(r => [r.session_id, r]));
      let updatedSteps = 0;
      let updatedSessionIds = [sessionId];

      store.beginTransaction();
      try {
        const appliedManual = parseAppliedManualMap(store.getMeta('applied_manual_session_accounts'));
        if (hasRange) {
          updatedSteps = store.assignStepRangeAccount(sessionId, startIdx, endIdx, cleanAccountId, 'manual');
          if (Object.prototype.hasOwnProperty.call(appliedManual, sessionId)) {
            delete appliedManual[sessionId];
            store.setMeta('applied_manual_session_accounts', JSON.stringify(appliedManual));
          }
          const stepsRows = store.getSessionLedgerSteps(sessionId);
          store.replaceSessionAccountSwitchEvents(sessionId, buildAccountSwitchEvents(stepsRows));
        } else {
          updatedSessionIds = cascadeSubagents
            ? [sessionId, ...getRecursiveDescendantIds(sessionId, recordsById)]
            : [sessionId];
          for (const tid of updatedSessionIds) {
            updatedSteps += store.assignSessionStepsAccount(tid, cleanAccountId, 'manual');
            store.setAttributionDirect(tid, cleanAccountId, 'manual');
            appliedManual[tid] = cleanAccountId;
            const stepsRows = store.getSessionLedgerSteps(tid);
            store.replaceSessionAccountSwitchEvents(tid, buildAccountSwitchEvents(stepsRows));
          }
          store.setMeta('applied_manual_session_accounts', JSON.stringify(appliedManual));
        }
        store.commitTransaction();
      } catch (txErr) {
        store.rollbackTransaction();
        throw txErr;
      }
      const records = hydrateAllFromStore(store, env, summariesInfo);
      writeAccountStatsSafe(env.stateDir, records, env.config, env.validAccountIds, env.nowMs);
      resetOverlayFastCache(env.stateDir);
      return {
        updated_steps: updatedSteps,
        updated_session_ids: updatedSessionIds,
        ledger: buildEnrichedLedger(records.filter(r => !r.annotation?.exclude_from_totals), env),
      };
    } finally {
      store.close();
    }
  }, { timeoutMs: opts.lockTimeoutMs });
}

/**
 * 6b. Restore attribution for a session (and optionally descendant subagents)
 * strictly from each step's original `fp_hash` and `first_ledger_enable_ms` (`Contract §11.1`).
 */
export async function restoreUsageSessionAttribution(opts = {}) {
  const env = resolveOptions(opts);
  const sessionId = typeof (opts.sessionId ?? opts.session_id) === 'string'
    ? String(opts.sessionId ?? opts.session_id).trim()
    : '';
  if (!sessionId) {
    throw makeUsageError('CONFIG_INVALID', '缺少 session_id。');
  }
  const rawCascade = opts.cascade_subagents ?? opts.cascadeSubagents;
  const cascadeSubagents = rawCascade === undefined || rawCascade === null ? true : Boolean(rawCascade);

  const files = scanConversationFiles(env.convDir, env.brainDir);
  const summariesInfo = safeLoadSummariesWithStatus(env.summariesDbPath);

  return withIndexLock(env.stateDir, async () => {
    const store = openUsageIndex(env.stateDir, { readOnly: false });
    try {
      const { records: syncedRecords } = syncAndLoadIndexLocked(store, env, files, summariesInfo);
      const recordsById = new Map(syncedRecords.map(r => [r.session_id, r]));
      const targetSessionIds = cascadeSubagents
        ? [sessionId, ...getRecursiveDescendantIds(sessionId, recordsById)]
        : [sessionId];

      const rawBaseline = store.getMeta('first_ledger_enable_ms');
      const parsedBaseline = rawBaseline !== null ? Number(rawBaseline) : NaN;
      const firstLedgerEnableMs = Number.isFinite(parsedBaseline) && parsedBaseline > 0
        ? parsedBaseline
        : env.nowMs;

      let updatedSteps = 0;
      store.beginTransaction();
      try {
        const stmtUpdateStep = store.db.prepare(
          'UPDATE ledger_steps SET account_id = ?, fp_hash = ?, attr_source = ? WHERE session_id = ? AND step_idx = ?',
        );
        const stmtDeleteAttr = store.db.prepare(
          'DELETE FROM session_attribution WHERE session_id = ?',
        );
        const appliedManual = parseAppliedManualMap(store.getMeta('applied_manual_session_accounts'));

        for (const tid of targetSessionIds) {
          const stepsRows = store.getSessionLedgerSteps(tid);
          for (const row of stepsRows) {
            const fp = typeof row.fp_hash === 'string' ? row.fp_hash.trim().toLowerCase() : '';
            const tsMs = Number(row.ts_ms) || 0;
            let nextAcc;
            let nextFp = isValidFingerprint(fp) ? fp : null;
            let nextSrc;
            if (tsMs > 0 && tsMs < firstLedgerEnableMs) {
              nextAcc = 'unattributed';
              nextFp = null;
              nextSrc = 'historical_unattributed';
            } else if (isValidFingerprint(fp) && env.fpToAccountId.has(fp)) {
              nextAcc = env.fpToAccountId.get(fp);
              nextSrc = 'auto_fp';
            } else if (isValidFingerprint(fp)) {
              nextAcc = `draft:${fp.slice(0, 8)}`;
              nextSrc = 'draft_fp';
            } else {
              nextAcc = 'unattributed';
              nextSrc = 'unattributed';
            }
            stmtUpdateStep.run(nextAcc, nextFp, nextSrc, tid, row.step_idx);
            updatedSteps += 1;
          }
          stmtDeleteAttr.run(tid);
          if (Object.prototype.hasOwnProperty.call(appliedManual, tid)) {
            delete appliedManual[tid];
          }
          const restoredRows = store.getSessionLedgerSteps(tid);
          store.replaceSessionAccountSwitchEvents(tid, buildAccountSwitchEvents(restoredRows));
        }

        store.setMeta('applied_manual_session_accounts', JSON.stringify(appliedManual));
        store.commitTransaction();
      } catch (txErr) {
        store.rollbackTransaction();
        throw txErr;
      }

      const cleanSessionAccounts = { ...(env.ledger.session_accounts || {}) };
      for (const tid of targetSessionIds) {
        delete cleanSessionAccounts[tid];
      }
      const cleanEnv = {
        ...env,
        ledger: {
          ...env.ledger,
          session_accounts: cleanSessionAccounts,
        },
      };
      const records = hydrateAllFromStore(store, cleanEnv, summariesInfo);
      writeAccountStatsSafe(env.stateDir, records, env.config, env.validAccountIds, env.nowMs);
      resetOverlayFastCache(env.stateDir);
      return {
        updated_steps: updatedSteps,
        updated_session_ids: targetSessionIds,
        ledger: buildEnrichedLedger(records.filter(r => !r.annotation?.exclude_from_totals), cleanEnv),
      };
    } finally {
      store.close();
    }
  }, { timeoutMs: opts.lockTimeoutMs });
}

/**
 * 6c. Clear all 6 local ledger tables, establish a clean baseline at `resetAtMs`,
 * re-scan current host sessions honestly as `historical_unattributed`, and refresh
 * `account-stats.json` + `overlay-snapshot.json` (`Contract §11.1`).
 */
export async function resetUsageLedger(opts = {}) {
  const env = resolveOptions(opts);
  const rawResetAt = Number(opts.resetAtMs ?? opts.reset_at_ms);
  const resetAtMs = Number.isFinite(rawResetAt) && rawResetAt > 0
    ? Math.floor(rawResetAt)
    : env.nowMs;
  const cleanEnv = {
    ...env,
    nowMs: resetAtMs,
    ledger: {
      ...env.ledger,
      session_accounts: {},
      first_ledger_enable_ms: null,
    },
  };

  const files = scanConversationFiles(cleanEnv.convDir, cleanEnv.brainDir);
  const summariesInfo = safeLoadSummariesWithStatus(cleanEnv.summariesDbPath);

  const result = await withIndexLock(cleanEnv.stateDir, async () => {
    const store = openUsageIndex(cleanEnv.stateDir, { readOnly: false });
    try {
      const clearedSessions = Number(
        store.db.prepare('SELECT COUNT(*) AS cnt FROM cached_sessions').get()?.cnt || 0,
      );
      const clearedSteps = Number(
        store.db.prepare('SELECT COUNT(*) AS cnt FROM ledger_steps').get()?.cnt || 0,
      );

      store.beginTransaction();
      try {
        store.db.exec(`
          DELETE FROM cached_sessions;
          DELETE FROM ledger_steps;
          DELETE FROM session_attribution;
          DELETE FROM session_events;
          DELETE FROM session_annotations;
          DELETE FROM index_meta;
        `);
        store.setMeta('schema_version', '2');
        store.setMeta('parser_version', PARSER_VERSION);
        store.commitTransaction();
      } catch (txErr) {
        store.rollbackTransaction();
        throw txErr;
      }

      const { records } = syncAndLoadIndexLocked(store, cleanEnv, files, summariesInfo);
      writeAccountStatsSafe(cleanEnv.stateDir, records, cleanEnv.config, cleanEnv.validAccountIds, resetAtMs);
      resetOverlayFastCache(cleanEnv.stateDir);
      return {
        reset_at_ms: resetAtMs,
        cleared_sessions: clearedSessions,
        cleared_steps: clearedSteps,
        indexed_sessions: records.length,
        ledger: buildEnrichedLedger(records.filter(r => !r.annotation?.exclude_from_totals), cleanEnv),
      };
    } finally {
      store.close();
    }
  }, { timeoutMs: opts.lockTimeoutMs });

  await refreshOverlaySnapshot({ ...opts, ledger: cleanEnv.ledger, nowMs: resetAtMs });
  return result;
}

/**
 * 7. Batch assign steps by project_id, workspace, and/or time range (`only_unattributed` default true).
 */
export async function batchAssignUsageAccount(opts = {}) {
  const env = resolveOptions(opts);
  const rawAccountId = typeof (opts.accountId ?? opts.account_id) === 'string'
    ? String(opts.accountId ?? opts.account_id).trim()
    : '';
  const cleanAccountId = rawAccountId || 'unattributed';
  if (cleanAccountId !== 'unattributed' && env.validAccountIds && !env.validAccountIds.has(cleanAccountId)) {
    throw makeUsageError('CONFIG_INVALID', `未知账号 ID: ${cleanAccountId}`);
  }

  const projectId = typeof (opts.projectId ?? opts.project_id) === 'string'
    ? String(opts.projectId ?? opts.project_id).trim()
    : '';
  const workspace = typeof opts.workspace === 'string' ? opts.workspace.trim() : '';
  const rawFrom = opts.fromMs ?? opts.from_ms;
  const rawTo = opts.toMs ?? opts.to_ms;
  const fromMs = rawFrom !== null && rawFrom !== undefined && rawFrom !== '' && Number.isFinite(Number(rawFrom))
    ? Math.trunc(Number(rawFrom))
    : null;
  const toMs = rawTo !== null && rawTo !== undefined && rawTo !== '' && Number.isFinite(Number(rawTo))
    ? Math.trunc(Number(rawTo))
    : null;
  const onlyUnattributed = (opts.onlyUnattributed ?? opts.only_unattributed) !== false;

  if (!projectId && !workspace && fromMs === null && toMs === null) {
    throw makeUsageError('CONFIG_INVALID', '批量归属至少需要提供一个筛选条件（project_id / workspace / from_ms / to_ms）。');
  }

  const files = scanConversationFiles(env.convDir, env.brainDir);
  const summariesInfo = safeLoadSummariesWithStatus(env.summariesDbPath);

  return withIndexLock(env.stateDir, async () => {
    const store = openUsageIndex(env.stateDir, { readOnly: false });
    try {
      const { records: syncedRecords } = syncAndLoadIndexLocked(store, env, files, summariesInfo);
      let sessionIds = null;
      if (projectId || workspace) {
        sessionIds = syncedRecords
          .filter(rec => {
            if (projectId && rec.project_id !== projectId) return false;
            if (workspace && rec.workspace !== workspace) return false;
            return true;
          })
          .map(rec => rec.session_id);
      }

      let updRes = { updated_sessions: 0, updated_steps: 0, session_ids: [] };
      store.beginTransaction();
      try {
        updRes = store.batchAssignStepsAccount({
          accountId: cleanAccountId,
          sessionIds,
          fromMs,
          toMs,
          onlyUnattributed,
        });
        if (updRes.session_ids.length > 0) {
          const appliedManual = parseAppliedManualMap(store.getMeta('applied_manual_session_accounts'));
          let dirty = false;
          for (const sid of updRes.session_ids) {
            if (Object.prototype.hasOwnProperty.call(appliedManual, sid)) {
              delete appliedManual[sid];
              dirty = true;
            }
            const stepsRows = store.getSessionLedgerSteps(sid);
            store.replaceSessionAccountSwitchEvents(sid, buildAccountSwitchEvents(stepsRows));
          }
          if (dirty) {
            store.setMeta('applied_manual_session_accounts', JSON.stringify(appliedManual));
          }
        }
        store.commitTransaction();
      } catch (txErr) {
        store.rollbackTransaction();
        throw txErr;
      }

      const records = hydrateAllFromStore(store, env, summariesInfo);
      writeAccountStatsSafe(env.stateDir, records, env.config, env.validAccountIds, env.nowMs);
      resetOverlayFastCache(env.stateDir);
      return {
        updated_sessions: updRes.updated_sessions,
        updated_steps: updRes.updated_steps,
        updated_session_ids: updRes.session_ids,
        ledger: buildEnrichedLedger(records.filter(r => !r.annotation?.exclude_from_totals), env),
      };
    } finally {
      store.close();
    }
  }, { timeoutMs: opts.lockTimeoutMs });
}

/**
 * 8. Claim all `draft:<fp8>` steps belonging to a 16-hex SHA-256 fingerprint into an account.
 */
export async function claimUsageFingerprint(opts = {}) {
  const env = resolveOptions(opts);
  const fpHash = typeof (opts.fpHash ?? opts.fp_hash) === 'string'
    ? String(opts.fpHash ?? opts.fp_hash).trim().toLowerCase()
    : '';
  const accountId = typeof (opts.accountId ?? opts.account_id) === 'string'
    ? String(opts.accountId ?? opts.account_id).trim()
    : '';
  if (!isValidFingerprint(fpHash)) {
    throw makeUsageError('CONFIG_INVALID', 'fp_hash 必须是 16 位小写十六进制字符串。');
  }
  if (!accountId || accountId === 'unattributed' || accountId.startsWith('draft:')) {
    throw makeUsageError('CONFIG_INVALID', '认领指纹必须指定有效的账号 ID。');
  }
  if (env.validAccountIds && !env.validAccountIds.has(accountId)) {
    throw makeUsageError('CONFIG_INVALID', `未知账号 ID: ${accountId}`);
  }

  const files = scanConversationFiles(env.convDir, env.brainDir);
  const summariesInfo = safeLoadSummariesWithStatus(env.summariesDbPath);

  return withIndexLock(env.stateDir, async () => {
    const store = openUsageIndex(env.stateDir, { readOnly: false });
    try {
      syncAndLoadIndexLocked(store, env, files, summariesInfo);
      let claimRes = { updated_sessions: 0, updated_steps: 0, session_ids: [] };
      store.beginTransaction();
      try {
        claimRes = store.claimFingerprintSteps(fpHash, accountId);
        for (const sid of claimRes.session_ids) {
          const stepsRows = store.getSessionLedgerSteps(sid);
          store.replaceSessionAccountSwitchEvents(sid, buildAccountSwitchEvents(stepsRows));
        }
        store.commitTransaction();
      } catch (txErr) {
        store.rollbackTransaction();
        throw txErr;
      }

      const records = hydrateAllFromStore(store, env, summariesInfo);
      writeAccountStatsSafe(env.stateDir, records, env.config, env.validAccountIds, env.nowMs);
      resetOverlayFastCache(env.stateDir);
      return {
        updated_sessions: claimRes.updated_sessions,
        updated_steps: claimRes.updated_steps,
        ledger: buildEnrichedLedger(records.filter(r => !r.annotation?.exclude_from_totals), env),
      };
    } finally {
      store.close();
    }
  }, { timeoutMs: opts.lockTimeoutMs });
}

/**
 * 9. Save independent session annotations (partial patch semantics; decoupled from cache).
 */
export async function saveUsageAnnotation(opts = {}) {
  const env = resolveOptions(opts);
  const sessionId = typeof (opts.sessionId ?? opts.session_id) === 'string'
    ? String(opts.sessionId ?? opts.session_id).trim()
    : '';
  if (!sessionId) {
    throw makeUsageError('CONFIG_INVALID', '缺少 session_id。');
  }

  const patch = {};
  if (opts.tags !== undefined && opts.tags !== null) {
    patch.tags = validateAndNormalizeTags(opts.tags);
  }
  if (opts.note !== undefined && opts.note !== null) {
    patch.note = validateAndNormalizeNote(opts.note);
  }
  if (opts.pinned !== undefined && opts.pinned !== null) {
    patch.pinned = Boolean(opts.pinned);
  }
  const rawExclude = opts.exclude_from_totals !== undefined && opts.exclude_from_totals !== null
    ? opts.exclude_from_totals
    : opts.excludeFromTotals;
  if (rawExclude !== undefined && rawExclude !== null) {
    patch.exclude_from_totals = Boolean(rawExclude);
  }

  const rawCascade = opts.cascade_subagents ?? opts.cascadeSubagents;
  const cascadeSubagents = Boolean(rawCascade);
  const hasExplicitExclude = Object.prototype.hasOwnProperty.call(patch, 'exclude_from_totals');

  const summariesInfo = safeLoadSummariesWithStatus(env.summariesDbPath);

  return withIndexLock(env.stateDir, async () => {
    const store = openUsageIndex(env.stateDir, { readOnly: false });
    try {
      let annotation;
      store.beginTransaction();
      try {
        annotation = store.upsertAnnotation(sessionId, patch, env.nowMs);
        if (cascadeSubagents && hasExplicitExclude) {
          const currentRecords = hydrateAllFromStore(store, env, summariesInfo);
          const recordsById = new Map(currentRecords.map(r => [r.session_id, r]));
          const descIds = getRecursiveDescendantIds(sessionId, recordsById);
          for (const cid of descIds) {
            store.upsertAnnotation(cid, { exclude_from_totals: patch.exclude_from_totals }, env.nowMs);
          }
        }
        store.commitTransaction();
      } catch (txErr) {
        store.rollbackTransaction();
        throw txErr;
      }
      const records = hydrateAllFromStore(store, env, summariesInfo);
      writeAccountStatsSafe(env.stateDir, records, env.config, env.validAccountIds, env.nowMs);
      resetOverlayFastCache(env.stateDir);
      return { session_id: sessionId, annotation };
    } finally {
      store.close();
    }
  }, { timeoutMs: opts.lockTimeoutMs });
}

function escapeCsvCell(val) {
  if (val === null || val === undefined) return '';
  let str = String(val);
  // Mitigate CSV formula injection while preserving plain numeric values.
  if (/^[=+\-@\t\r]/.test(str) && !/^-?\d+(?:\.\d+)?$/.test(str)) {
    str = `'${str}`;
  }
  if (/[",\r\n]/.test(str)) {
    return `"${str.replace(/"/g, '""')}"`;
  }
  return str;
}

/**
 * 5. Sanitized metrics-only JSON / CSV export (`契约.md` §3 & §6).
 * Strictly NO conversation prose, tool args/outputs, credentials, emails, or full private paths.
 */
export async function exportUsageData(opts = {}) {
  const env = resolveOptions(opts);
  const format = String(opts.format || 'json').trim().toLowerCase();
  if (format !== 'json' && format !== 'csv') {
    throw makeUsageError('USAGE_INVALID_FORMAT', `不支持的导出格式: ${format}（仅支持 json 或 csv）。`);
  }

  const rawOut = opts.outPath ?? opts.out ?? opts.output_path ?? '';
  const outPath = typeof rawOut === 'string' && rawOut.trim()
    ? path.resolve(rawOut.trim())
    : path.join(env.stateDir, 'exports', `usage-export-${env.nowMs}.${format}`);

  const query = opts.query && typeof opts.query === 'object' ? opts.query : {};
  const rawRange = opts.range ?? query.range;
  const effectiveRange = typeof rawRange === 'string' && rawRange.trim() ? rawRange.trim() : 'all';
  const effectiveQuery = {
    range: effectiveRange,
    from_ms: opts.from_ms ?? query.from_ms,
    to_ms: opts.to_ms ?? query.to_ms,
    account_id: opts.account_id ?? query.account_id ?? '',
    model: opts.model ?? query.model ?? '',
    workspace: opts.workspace ?? query.workspace ?? '',
    search: opts.search ?? query.search ?? '',
    lifecycle_state: opts.lifecycle_state ?? query.lifecycle_state ?? 'all',
    tag: opts.tag ?? query.tag ?? '',
  };

  const { records } = await syncAndLoadIndex(env, {
    forceRefresh: Boolean(opts.forceRefresh),
    lockTimeoutMs: opts.lockTimeoutMs,
  });

  const rangeInfo = resolveTimeRange(effectiveQuery, env.nowMs);
  const filterAccountId = String(effectiveQuery.account_id || '').trim();
  const filterModelLower = String(effectiveQuery.model || '').trim().toLowerCase();
  const filterWorkspace = String(effectiveQuery.workspace || '').trim();
  const filterSearchLower = String(effectiveQuery.search || '').trim().toLowerCase();
  const rawLifecycle = String(effectiveQuery.lifecycle_state || 'all').trim();
  const filterLifecycleState = ALLOWED_LIFECYCLE_STATES.has(rawLifecycle) ? rawLifecycle : 'all';
  const filterTagLower = String(effectiveQuery.tag || '').trim().toLowerCase();

  const exportedSessions = [];
  const exportedRows = [];

  for (const rec of records) {
    if (rec.annotation?.exclude_from_totals) continue;
    if (!recordMatchesNonTimeFilters(rec, {
      workspace: filterWorkspace,
      searchLower: filterSearchLower,
      lifecycleState: filterLifecycleState,
      tagLower: filterTagLower,
    })) {
      continue;
    }

    const matchingSteps = rec.steps
      .filter(s => !s.is_fork_deduped)
      .filter(s => !filterAccountId || (s.account_id || 'unattributed') === filterAccountId)
      .filter(s => !filterModelLower || modelMatchesFilter(s.model_id, s.model_display, filterModelLower))
      .filter(s => s.ts_ms >= rangeInfo.fromMs && s.ts_ms <= rangeInfo.toMs);

    if (matchingSteps.length === 0) continue;

    // Strictly sanitized export: include account_segments, lifecycle, and sanitized tags;
    // NEVER emit `annotation.note`, raw conversation prose, plaintext email, or credential scope!
    const rowSummary = summarizeSessionRow(rec, matchingSteps, env.accountLabelById);
    const sanitizedTags = sanitizeExportTags(rec.annotation?.tags);
    const { annotation: _omittedAnnotation, ...safeSessionSummary } = rowSummary;
    exportedSessions.push({
      ...safeSessionSummary,
      tags: sanitizedTags,
    });

    const tagsCsv = sanitizedTags.join(';');
    const accountIdsCsv = rowSummary.account_ids.join(';');
    for (const s of matchingSteps) {
      const stepAccId = typeof s.account_id === 'string' && s.account_id.trim() ? s.account_id.trim() : 'unattributed';
      const stepFpShort = typeof s.fp_short === 'string' && s.fp_short.trim()
        ? s.fp_short.trim().slice(0, 8)
        : (typeof s.fp_hash === 'string' && s.fp_hash.trim() ? s.fp_hash.trim().slice(0, 8) : null);
      exportedRows.push({
        session_id: rec.session_id,
        short_code: rowSummary.short_code,
        title: safeSanitizeText(rec.title, 64),
        workspace: safeSanitizeText(rec.workspace, 48),
        project_id: safeSanitizeText(rowSummary.project_id, 64),
        project_label: safeSanitizeText(rowSummary.project_label, 64),
        lifecycle_state: rowSummary.lifecycle_state,
        source_present: rowSummary.source_present,
        account_id: stepAccId,
        fp_short: format === 'csv' ? (stepFpShort || '') : stepFpShort,
        account_ids: format === 'csv' ? accountIdsCsv : rowSummary.account_ids,
        tags: format === 'csv' ? tagsCsv : sanitizedTags,
        parent_session_id: rec.parent_session_id || null,
        step_index: s.step_index,
        ts_ms: s.ts_ms,
        model_id: s.model_id,
        model_display: safeSanitizeText(s.model_display, 64),
        fresh_input: s.fresh_input,
        cache_write: s.cache_write,
        cache_read: s.cache_read,
        visible_output: s.visible_output,
        thinking: s.thinking,
        billed_output: s.billed_output,
        total_tokens: s.total_tokens,
        context_tokens: s.context_tokens,
        delta_context: s.delta_context,
        ttft_ms: s.ttft_ms,
        decode_ms: s.decode_ms,
        latency_ms: s.latency_ms,
        tps_e2e: s.tps_e2e,
        tps_decode: s.tps_decode,
        speed_regime_used: s.speed_regime_used,
        filter_reason: s.filter_reason,
        cache_event: s.cache_event,
        wasted_tokens_est: s.wasted_tokens_est,
        cost_usd_est: roundNum(s.cost_usd_est, 6),
        is_fork_deduped: Boolean(s.is_fork_deduped),
      });
    }
  }

  if (format === 'json') {
    const payload = {
      schema_version: 1,
      exported_at_ms: env.nowMs,
      sanitized: true,
      filters: {
        range: rangeInfo.range,
        account_id: filterAccountId,
        model: String(effectiveQuery.model || '').trim(),
        workspace: filterWorkspace,
        lifecycle_state: filterLifecycleState,
        tag: String(effectiveQuery.tag || '').trim(),
      },
      sessions: exportedSessions,
      steps: exportedRows,
    };
    atomicWriteJson(outPath, payload);
    return { path: outPath, rows: exportedRows.length, format };
  }

  const columns = [
    'session_id',
    'short_code',
    'title',
    'workspace',
    'project_id',
    'project_label',
    'lifecycle_state',
    'source_present',
    'account_id',
    'fp_short',
    'account_ids',
    'tags',
    'parent_session_id',
    'step_index',
    'ts_ms',
    'model_id',
    'model_display',
    'fresh_input',
    'cache_write',
    'cache_read',
    'visible_output',
    'thinking',
    'billed_output',
    'total_tokens',
    'context_tokens',
    'delta_context',
    'ttft_ms',
    'decode_ms',
    'latency_ms',
    'tps_e2e',
    'tps_decode',
    'speed_regime_used',
    'filter_reason',
    'cache_event',
    'wasted_tokens_est',
    'cost_usd_est',
    'is_fork_deduped',
  ];

  const lines = [columns.join(',')];
  for (const row of exportedRows) {
    lines.push(columns.map(col => escapeCsvCell(row[col])).join(','));
  }
  atomicWriteText(outPath, lines.join('\n') + '\n');
  return { path: outPath, rows: exportedRows.length, format };
}
