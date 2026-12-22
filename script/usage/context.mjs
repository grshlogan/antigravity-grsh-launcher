// @ts-check
// Adapted from antigravity-context-intelligence v1.5.4 (MIT License, Copyright (c) 2026 souhhcong).
// Transcript JSONL reader, 10-category + unexposedBaseline context attribution, tool output subsplit,
// sanitized Top Context Hogs, cache diagnostics reconciliation, compaction ROI, and turn grouping.

import { existsSync, readFileSync } from 'node:fs';
import {
  EDIT_TOOLS,
  classifyToolCategory,
  classifyToolOutputSubsplit,
  cleanPromptTitleSanitized,
  describeToolCallSanitized,
  sanitizeDisplayText,
} from './tools.mjs';
import {
  DEFAULT_TTL_MS,
  attributeCacheBreak,
  buildCacheDiagnostics,
  classifyUnattributedMiss,
  computeTtlRemainingSec,
  defaultCacheCauseLabel,
  estimateTtlProfile,
} from './cache.mjs';
import { detectAndSummarizeCompactions } from './compaction.mjs';
import {
  extractModelEffort,
  formatModelName as formatModelDisplay,
  normalizeModelKey,
} from './models.mjs';

const MAX_VALID_TOKENS = 1_000_000_000;
const COMPACTION_SHRINK = 0.7;
const AUTO_COMPACT_SLACK = 1.1;
const AUTO_LIMIT_TIERS = [128_000, 200_000, 256_000, 400_000, 512_000, 1_000_000, 2_000_000];
const GEMINI_ELEMENT_RE = /(?:^|[-_])(?:neon|carbon|helium|hydrogen|argon)(?:[-_]|$)/i;
const HARNESS_REPROMPT_RE = /you did not call any tools|continue calling tools/i;
const PLAN_REVIEW_DUE_RE = /\[plan review due\]/i;

const DYNAMIC_KEYS = [
  'files',
  'skills',
  'terminal',
  'web',
  'mcpTools',
  'thinking',
  'assistant',
  'userMessages',
];

const SCALABLE_KEYS = [...DYNAMIC_KEYS, 'summary'];

const EXPOSED_INITIAL_KEYS = [
  'userMessages',
  'systemPrompt',
  'files',
  'skills',
  'terminal',
  'web',
  'mcpTools',
  'thinking',
  'assistant',
];

const SUBSPLIT_KEYS = ['command', 'file_read', 'search', 'mcp', 'other'];

const ALL_CATEGORY_KEYS = [
  'systemPrompt',
  'mcpTools',
  'skills',
  'userMessages',
  'assistant',
  'thinking',
  'files',
  'terminal',
  'web',
  'summary',
  'unexposedBaseline',
];

const STEP_STRING_FIELDS = ['type', 'created_at', 'model', 'status', 'source'];
const STEP_TOKEN_FIELDS = [
  'input_tokens',
  'cache_read_tokens',
  'cache_write_tokens',
  'output_tokens',
  'thinking_tokens',
];

/**
 * Validate a token count, discarding sentinel values (`> 1_000_000_000`), negatives, and NaN.
 * @param {unknown} v
 * @returns {number}
 */
function validTokenCount(v) {
  if (typeof v !== 'number' || !Number.isFinite(v)) return 0;
  if (v < 0 || v > MAX_VALID_TOKENS) return 0;
  return Math.round(v);
}

/**
 * Parse a timestamp (ms number or ISO string) into epoch ms, or 0 if unavailable.
 * @param {unknown} raw
 * @returns {number}
 */
function parseTsMs(raw) {
  if (typeof raw === 'number' && Number.isFinite(raw) && raw > 0) return Math.round(raw);
  if (typeof raw === 'string' && raw.trim()) {
    const ms = Date.parse(raw);
    if (Number.isFinite(ms) && ms > 0) return Math.round(ms);
  }
  return 0;
}

/**
 * Infer default context window limits when caller did not provide explicit `limits`.
 * @param {string} rawModel
 * @param {Record<string, any> | null | undefined} explicitLimits
 * @param {number} peakContext
 * @returns {{ effective_limit: number, auto_compact_limit: number, model_window_limit: number, limit_source: string }}
 */
function resolveContextLimits(rawModel, explicitLimits, peakContext) {
  if (explicitLimits && typeof explicitLimits === 'object') {
    const eff = Number(explicitLimits.effective_limit ?? explicitLimits.effectiveLimit);
    const autoC = Number(explicitLimits.auto_compact_limit ?? explicitLimits.autoCompactLimit);
    const win = Number(explicitLimits.model_window_limit ?? explicitLimits.modelWindowLimit);
    const src = String(explicitLimits.limit_source ?? explicitLimits.limitSource ?? 'default');
    const model_window_limit = Number.isFinite(win) && win > 0 ? Math.round(win) : 1_000_000;
    const auto_compact_limit =
      Number.isFinite(autoC) && autoC > 0 ? Math.round(autoC) : Math.min(512_000, model_window_limit);
    const effective_limit =
      Number.isFinite(eff) && eff > 0 ? Math.round(eff) : Math.min(256_000, auto_compact_limit);
    return {
      effective_limit,
      auto_compact_limit,
      model_window_limit,
      limit_source: src || 'default',
    };
  }

  const m = String(rawModel || '').toLowerCase().trim();
  let model_window_limit = 1_000_000;
  let auto_compact_limit = 512_000;
  let effective_limit = 256_000;
  let limit_source = 'default';

  if (m) {
    if (/gemini-1\.5-pro/.test(m)) {
      model_window_limit = 2_000_000;
      auto_compact_limit = 1_000_000;
      effective_limit = 1_000_000;
      limit_source = 'inferred';
    } else if (/gemini-(?:1\.5|2|2\.5|3|4)/.test(m) || GEMINI_ELEMENT_RE.test(m)) {
      model_window_limit = 1_000_000;
      auto_compact_limit = 512_000;
      effective_limit = 512_000;
      limit_source = 'inferred';
    } else if (/claude|(?:^|[-_])(?:opus|sonnet|haiku)(?:[-_]|$)/.test(m)) {
      if (/-1m\b/.test(m)) {
        model_window_limit = 1_000_000;
        auto_compact_limit = 512_000;
        effective_limit = 512_000;
      } else {
        model_window_limit = 200_000;
        auto_compact_limit = 200_000;
        effective_limit = 200_000;
      }
      limit_source = 'inferred';
    } else if (/gpt-4\.1/.test(m)) {
      model_window_limit = 1_000_000;
      auto_compact_limit = 512_000;
      effective_limit = 512_000;
      limit_source = 'inferred';
    } else if (/gpt-5/.test(m)) {
      model_window_limit = 400_000;
      auto_compact_limit = 400_000;
      effective_limit = 400_000;
      limit_source = 'inferred';
    } else if (/\bo[134](?:-|$)/.test(m)) {
      model_window_limit = 200_000;
      auto_compact_limit = 200_000;
      effective_limit = 200_000;
      limit_source = 'inferred';
    } else if (/gpt-4o/.test(m)) {
      model_window_limit = 128_000;
      auto_compact_limit = 128_000;
      effective_limit = 128_000;
      limit_source = 'inferred';
    }
  }

  if (peakContext > effective_limit * AUTO_COMPACT_SLACK) {
    if (peakContext <= model_window_limit) {
      effective_limit = model_window_limit;
    } else {
      const nextTier =
        AUTO_LIMIT_TIERS.find((t) => peakContext <= t) ||
        AUTO_LIMIT_TIERS[AUTO_LIMIT_TIERS.length - 1];
      effective_limit = Math.max(effective_limit, nextTier);
      model_window_limit = Math.max(model_window_limit, effective_limit);
    }
  }

  return {
    effective_limit,
    auto_compact_limit,
    model_window_limit,
    limit_source,
  };
}

/**
 * Allocate an integer `total` across `keys` proportionally to `weights`.
 * Uses floor division and assigns the remainder (`total - allocated`) to the key with the
 * largest weight so that `sum(Object.values(result)) === total` holds to the exact token.
 * @param {number} total
 * @param {Record<string, number>} weights
 * @param {string} fallbackKey
 * @param {readonly string[]} [keys]
 * @returns {Record<string, number>}
 */
export function allocateProportionally(total, weights, fallbackKey, keys = DYNAMIC_KEYS) {
  const intTotal = Math.max(0, Math.round(Number(total) || 0));
  /** @type {Record<string, number>} */
  const out = {};
  let sumWeights = 0;
  let maxKey = fallbackKey || (keys.length > 0 ? keys[0] : 'unexposedBaseline');
  let maxWeight = -1;

  for (const k of keys) {
    const rawW = weights && typeof weights === 'object' ? Number(weights[k]) : 0;
    const w = Number.isFinite(rawW) && rawW > 0 ? rawW : 0;
    sumWeights += w;
    if (w > maxWeight) {
      maxWeight = w;
      maxKey = k;
    }
    out[k] = 0;
  }

  if (intTotal <= 0) return out;
  if (sumWeights <= 0) {
    out[fallbackKey] = intTotal;
    return out;
  }

  let allocated = 0;
  for (const k of keys) {
    const rawW = weights && typeof weights === 'object' ? Number(weights[k]) : 0;
    const w = Number.isFinite(rawW) && rawW > 0 ? rawW : 0;
    const share = Math.floor((intTotal * w) / sumWeights);
    out[k] = share;
    allocated += share;
  }
  out[maxKey] = (out[maxKey] || 0) + (intTotal - allocated);
  return out;
}

/**
 * Normalize one parsed JSONL transcript object, dropping bad field types and sentinel tokens.
 * @param {unknown} obj
 * @returns {Record<string, any> | null}
 */
function normalizeTranscriptStep(obj) {
  if (!obj || typeof obj !== 'object' || Array.isArray(obj)) return null;
  const raw = /** @type {Record<string, any>} */ (obj);
  /** @type {Record<string, any>} */
  const out = { ...raw };

  for (const k of STEP_STRING_FIELDS) {
    if (out[k] != null && typeof out[k] !== 'string') {
      delete out[k];
    }
  }
  if (out.step_index != null && !(typeof out.step_index === 'number' && Number.isFinite(out.step_index))) {
    delete out.step_index;
  }
  for (const k of STEP_TOKEN_FIELDS) {
    if (out[k] != null) {
      if (typeof out[k] !== 'number' || !Number.isFinite(out[k]) || out[k] < 0 || out[k] > MAX_VALID_TOKENS) {
        out[k] = 0;
      } else {
        out[k] = Math.round(out[k]);
      }
    }
  }
  if (out.tool_calls != null) {
    if (!Array.isArray(out.tool_calls)) {
      delete out.tool_calls;
    } else {
      out.tool_calls = out.tool_calls.map((tc) => {
        if (!tc || typeof tc !== 'object' || Array.isArray(tc)) return {};
        if (tc.name != null && typeof tc.name !== 'string') {
          const { name: _drop, ...rest } = tc;
          return rest;
        }
        return tc;
      });
    }
  }
  return out;
}

/**
 * Strictly read-only JSONL reader for `transcript.jsonl`.
 * Ignores blank lines and torn trailing lines, normalizes step fields, and guards sentinel tokens `> 1_000_000_000`.
 * Returns `[]` if the file is missing or unreadable.
 * @param {string} transcriptPath
 * @returns {Array<Record<string, any>>}
 */
export function readTranscriptJsonl(transcriptPath) {
  if (!transcriptPath || typeof transcriptPath !== 'string') return [];
  let text = '';
  try {
    if (!existsSync(transcriptPath)) return [];
    text = readFileSync(transcriptPath, 'utf-8');
  } catch {
    return [];
  }
  if (!text) return [];

  /** @type {Array<Record<string, any>>} */
  const steps = [];
  const lines = text.split(/\r?\n/);
  for (const line of lines) {
    const trimmed = line.trim();
    if (!trimmed) continue;
    try {
      const parsed = JSON.parse(trimmed);
      const normalized = normalizeTranscriptStep(parsed);
      if (normalized) steps.push(normalized);
    } catch {
      // Ignore torn/incomplete JSONL line while writer is in flight.
    }
  }
  return steps;
}

/**
 * Whether a transcript step is a measured `PLANNER_RESPONSE` turn.
 * @param {Record<string, any> | null | undefined} step
 * @returns {boolean}
 */
function isMeasuredTranscriptStep(step) {
  if (!step || step.type !== 'PLANNER_RESPONSE') return false;
  return (
    validTokenCount(step.input_tokens) +
      validTokenCount(step.cache_write_tokens) +
      validTokenCount(step.cache_read_tokens) >
    0
  );
}

/**
 * Create a zeroed 11-key categories object matching `契约.md` §4.1.
 * @returns {Record<string, number>}
 */
function emptyCategories() {
  return {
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
  };
}

/**
 * Create a zeroed 5-way tool_output_subsplit object.
 * @returns {{ command: number, file_read: number, search: number, mcp: number, other: number }}
 */
function emptySubsplit() {
  return { command: 0, file_read: 0, search: 0, mcp: 0, other: 0 };
}

/**
 * Normalize a single DB step into exact token and latency fields.
 * @param {Record<string, any>} raw
 * @param {number} fallbackIdx
 * @param {string} fallbackModelId
 * @param {string} fallbackModelDisplay
 */
function normalizeDbStep(raw, fallbackIdx, fallbackModelId, fallbackModelDisplay) {
  const fresh_input = validTokenCount(raw.fresh_input ?? raw.input_tokens);
  const cache_write = validTokenCount(raw.cache_write ?? raw.cache_write_tokens);
  const cache_read = validTokenCount(raw.cache_read ?? raw.cache_read_tokens);
  const thinking = validTokenCount(raw.thinking ?? raw.thinking_tokens);
  const billed_output_raw = validTokenCount(raw.billed_output ?? raw.output_tokens);
  const hasVisible = raw.visible_output != null && typeof raw.visible_output === 'number' && Number.isFinite(raw.visible_output);
  const visible_output = hasVisible
    ? validTokenCount(raw.visible_output)
    : Math.max(0, billed_output_raw - Math.min(thinking, billed_output_raw));
  const billed_output = billed_output_raw > 0 ? billed_output_raw : visible_output + thinking;
  const totalRaw = validTokenCount(raw.total_tokens);
  const total_tokens =
    totalRaw > 0 ? totalRaw : fresh_input + cache_write + cache_read + visible_output + thinking;
  const ctxRaw = validTokenCount(raw.context_tokens);
  const context_tokens = ctxRaw > 0 ? ctxRaw : fresh_input + cache_write + cache_read;

  const stepIdxRaw = raw.step_index ?? raw.idx;
  const step_index =
    typeof stepIdxRaw === 'number' && Number.isFinite(stepIdxRaw) ? Math.round(stepIdxRaw) : fallbackIdx;
  const ts_ms = parseTsMs(raw.ts_ms ?? raw.created_at);
  const raw_model_id = String(raw.raw_model_id ?? raw.model_id ?? raw.model ?? '');
  const mId = String(raw.model_id ?? raw.model ?? fallbackModelId ?? '');
  const mDisplay = String(
    raw.model_display ?? raw.modelDisplay ?? (mId ? formatModelDisplay(mId) : fallbackModelDisplay) ?? '',
  );
  const rawEffort = typeof raw.model_effort === 'string' ? raw.model_effort.trim().toLowerCase() : '';
  const model_effort = rawEffort || extractModelEffort(raw_model_id) || extractModelEffort(mId) || '';
  const rawRole = typeof raw.orchestrator_role === 'string' ? raw.orchestrator_role.trim().toLowerCase() : '';
  const orchestrator_role = rawRole === 'planner' || rawRole === 'executor' ? rawRole : '';

  /** @param {unknown} v */
  const optNum = (v) => (typeof v === 'number' && Number.isFinite(v) ? v : null);
  /** @param {unknown} v */
  const optStr = (v) => (typeof v === 'string' && v.length > 0 ? v : null);

  return {
    step_index,
    ts_ms,
    raw_model_id,
    model_id: mId,
    model_display: mDisplay,
    model_effort,
    orchestrator_role,
    fresh_input,
    cache_write,
    cache_read,
    visible_output,
    thinking,
    billed_output,
    total_tokens,
    context_tokens,
    ttft_ms: optNum(raw.ttft_ms),
    decode_ms: optNum(raw.decode_ms),
    latency_ms: optNum(raw.latency_ms),
    tps_e2e: optNum(raw.tps_e2e),
    tps_decode: optNum(raw.tps_decode),
    speed_regime_used: optStr(raw.speed_regime_used),
    filter_reason: optStr(raw.filter_reason),
    turn_number:
      typeof raw.turn_number === 'number' && Number.isFinite(raw.turn_number) ? raw.turn_number : null,
  };
}

/**
 * Reconcile category bucket totals to guarantee `sum(Object.values(buckets)) === targetTotal`.
 * @param {Record<string, number>} buckets
 * @param {number} targetTotal
 */
function enforceExactCategorySum(buckets, targetTotal) {
  const target = Math.max(0, Math.round(targetTotal));
  let sum = 0;
  for (const k of ALL_CATEGORY_KEYS) {
    buckets[k] = Math.max(0, Math.round(buckets[k] || 0));
    sum += buckets[k];
  }
  const diff = target - sum;
  if (diff === 0) return;
  if (diff > 0) {
    buckets.unexposedBaseline += diff;
  } else {
    let need = -diff;
    for (const k of ['unexposedBaseline', ...SCALABLE_KEYS, 'systemPrompt']) {
      if (need <= 0) break;
      const take = Math.min(buckets[k], need);
      buckets[k] -= take;
      need -= take;
    }
  }
}

/**
 * Filter prior TTL observations to the active model key when modelKey tags are present.
 * @param {Array<Record<string, any>>} priorObservations
 * @param {string} activeModelKey
 */
function selectPriorObservations(priorObservations, activeModelKey) {
  if (!Array.isArray(priorObservations) || priorObservations.length === 0) return [];
  if (!activeModelKey) return priorObservations;
  const matching = priorObservations.filter((obs) => {
    if (!obs || typeof obs !== 'object') return false;
    const k = normalizeModelKey(obs.modelKey ?? obs.model_id ?? obs.model ?? '');
    return !k || k === activeModelKey;
  });
  return matching;
}

/**
 * Fallback analyzer when `transcript.jsonl` does not exist or has no measured turns.
 * Reconstructs `context_breakdown` (placing exact `current_tokens` into `unexposedBaseline`),
 * `cache_diagnostics`, `compactions`, and `turns` purely from `dbSteps`.
 * @param {{
 *   sessionId: string,
 *   normalizedDbSteps: Array<ReturnType<typeof normalizeDbStep>>,
 *   modelId: string,
 *   modelDisplay: string,
 *   limits: Record<string, any> | null | undefined,
 *   compactWarnPct: number,
 *   ttlWarnSec: number,
 *   nowMs: number,
 *   priorObservations: Array<Record<string, any>>
 * }} args
 */
function analyzeDbStepsFallback({
  sessionId,
  normalizedDbSteps,
  modelId,
  modelDisplay,
  limits,
  compactWarnPct,
  ttlWarnSec,
  nowMs,
  priorObservations,
}) {
  const categories = emptyCategories();
  const tool_output_subsplit = emptySubsplit();
  // ttlWarnSec is a UI countdown warning threshold, never the provider cache prior TTL.
  void ttlWarnSec;
  const priorMs = DEFAULT_TTL_MS;

  if (normalizedDbSteps.length === 0) {
    const resolvedLimits = resolveContextLimits(modelId, limits, 0);
    const activeModelKey = normalizeModelKey(modelId);
    const pooledObs = selectPriorObservations(priorObservations, activeModelKey);
    const ttlProfile = estimateTtlProfile(pooledObs, { nowMs, priorMs });
    const cache_diagnostics = buildCacheDiagnostics([], pooledObs, {
      ttlMs: ttlProfile.ttlMs,
      nowMs,
      priorMs,
    });
    const { compactions, compact_roi } = detectAndSummarizeCompactions([], [], {
      effectiveLimit: resolvedLimits.effective_limit,
      compactWarnPct,
    });
    return {
      context_breakdown: {
        session_id: sessionId,
        model_id: modelId,
        model_display: modelDisplay || formatModelDisplay(modelId),
        current_tokens: 0,
        ...resolvedLimits,
        fill_pct: 0.0,
        precision_total: 'exact',
        precision_breakdown: 'estimated',
        categories,
        tool_output_subsplit,
        top_hogs: [],
        ttl_remaining_sec: null,
        ttl_source: ttlProfile.source,
        compact_roi,
      },
      cache_diagnostics,
      compactions,
      turns: [],
      ttl_observations: [],
    };
  }

  /** @type {Map<string, { ctx: number, ts_ms: number, effort: string }>} */
  const lastByModel = new Map();
  /** @type {Array<Record<string, any>>} */
  const turnCacheRecords = [];
  /** @type {Array<{ gapMs: number, warm: boolean, effortSwitch?: boolean }>} */
  const survivalEvents = [];
  /** @type {Array<{ modelKey: string, model_id: string, gapMs: number, warm: boolean, observedAtMs: number }>} */
  const ttl_observations = [];
  /** @type {Array<Record<string, any>>} */
  const stepOutputs = [];

  let prevCtx = null;
  let prevModelKey = '';
  let peakContext = 0;

  for (let i = 0; i < normalizedDbSteps.length; i++) {
    const ds = normalizedDbSteps[i];
    const ctx = ds.context_tokens;
    if (ctx > peakContext) peakContext = ctx;
    const delta_context = prevCtx === null ? ctx : ctx - prevCtx;

    const mKey = normalizeModelKey(ds.model_id || ds.raw_model_id);
    const effort = ds.model_effort || extractModelEffort(ds.raw_model_id || ds.model_id);
    const prevSame = lastByModel.get(mKey) || null;
    const sameModel = i === 0 || !prevModelKey || !mKey || prevModelKey === mKey;
    const beforeForCompact = sameModel ? (prevCtx ?? 0) : (prevSame?.ctx ?? 0);
    const compacted = beforeForCompact > 0 && ctx < beforeForCompact * COMPACTION_SHRINK;

    const gapMs =
      prevSame && ds.ts_ms > 0 && prevSame.ts_ms > 0 && ds.ts_ms >= prevSame.ts_ms
        ? ds.ts_ms - prevSame.ts_ms
        : null;
    const retention =
      prevSame && prevSame.ctx > 0 ? Math.min(1, Math.max(0, ds.cache_read / prevSame.ctx)) : 0;
    const rebilledTokens = prevSame
      ? Math.max(0, Math.min(prevSame.ctx, ctx) - ds.cache_read)
      : 0;
    const isEffortSwitch = Boolean(
      !compacted &&
        sameModel &&
        prevSame &&
        effort &&
        prevSame.effort &&
        effort !== prevSame.effort,
    );

    /** @type {string | null} */
    let cache_event = null;
    let missUnattributed = false;
    let wasted_tokens_est = 0;

    if (compacted) {
      cache_event = 'compacted';
    } else if (i > 0 && prevModelKey && mKey && mKey !== prevModelKey) {
      cache_event = 'model_switch';
    } else if (isEffortSwitch && retention < 0.25) {
      cache_event = 'effort_switch';
    } else if (prevSame && prevSame.ctx >= 4096 && retention < 0.25) {
      missUnattributed = true;
      wasted_tokens_est = rebilledTokens;
    }

    if (!compacted && sameModel && prevSame && gapMs !== null && prevSame.ctx >= 4096) {
      if (isEffortSwitch) {
        survivalEvents.push({ gapMs, warm: retention >= 0.5, effortSwitch: true });
      } else if (retention >= 0.5 || retention < 0.1) {
        const warm = retention >= 0.5;
        survivalEvents.push({ gapMs, warm, effortSwitch: false });
        if (gapMs >= 15_000 && (warm || gapMs >= 30_000)) {
          ttl_observations.push({
            modelKey: mKey,
            model_id: ds.model_id,
            gapMs,
            warm,
            observedAtMs: ds.ts_ms || nowMs,
          });
        }
      }
    }

    const stepRecord = {
      step_index: ds.step_index,
      ts_ms: ds.ts_ms,
      model_id: ds.model_id,
      model_display: ds.model_display,
      model_effort: effort || '',
      orchestrator_role: ds.orchestrator_role || '',
      fresh_input: ds.fresh_input,
      cache_write: ds.cache_write,
      cache_read: ds.cache_read,
      visible_output: ds.visible_output,
      thinking: ds.thinking,
      billed_output: ds.billed_output,
      total_tokens: ds.total_tokens,
      context_tokens: ctx,
      delta_context,
      ttft_ms: ds.ttft_ms,
      decode_ms: ds.decode_ms,
      latency_ms: ds.latency_ms,
      tps_e2e: ds.tps_e2e,
      tps_decode: ds.tps_decode,
      speed_regime_used: ds.speed_regime_used,
      filter_reason: ds.filter_reason,
      cache_event,
      cache_cause_label: cache_event ? sanitizeDisplayText(defaultCacheCauseLabel(cache_event), 64) : '',
      wasted_tokens_est,
    };

    stepOutputs.push({
      stepRecord,
      missUnattributed,
      gapMs,
      turnHint: ds.turn_number,
    });

    turnCacheRecords.push({
      ctx,
      cacheRead: ds.cache_read,
      prevSameCtx: prevSame?.ctx ?? 0,
      gapMs,
      compacted,
      modelSwitch: cache_event === 'model_switch',
      effortSwitch: isEffortSwitch,
      cache_event,
      wasted_tokens_est,
    });

    lastByModel.set(mKey, { ctx, ts_ms: ds.ts_ms, effort });
    prevCtx = ctx;
    if (mKey) prevModelKey = mKey;
  }

  const lastDs = normalizedDbSteps[normalizedDbSteps.length - 1];
  const activeModelId = lastDs.model_id || modelId;
  const activeModelDisplay = lastDs.model_display || modelDisplay || formatModelDisplay(activeModelId);
  const activeModelKey = normalizeModelKey(activeModelId);
  const current_tokens = lastDs.context_tokens;
  categories.unexposedBaseline = current_tokens;

  const matchingOwnObs = activeModelKey
    ? ttl_observations.filter((o) => !o.modelKey || o.modelKey === activeModelKey)
    : ttl_observations;
  const pooledObs = [
    ...selectPriorObservations(priorObservations, activeModelKey),
    ...matchingOwnObs,
  ];
  const ttlProfile = estimateTtlProfile(pooledObs, { nowMs, priorMs });

  for (const item of stepOutputs) {
    if (item.missUnattributed) {
      const cls = classifyUnattributedMiss(item.gapMs, ttlProfile.ttlMs);
      item.stepRecord.cache_event = cls;
      item.stepRecord.cache_cause_label = sanitizeDisplayText(defaultCacheCauseLabel(cls), 64);
    }
  }

  const cache_diagnostics = buildCacheDiagnostics(turnCacheRecords, pooledObs, {
    ttlMs: ttlProfile.ttlMs,
    nowMs,
    priorMs,
    survivalEvents,
  });

  const resolvedLimits = resolveContextLimits(activeModelId, limits, peakContext);
  const { compactions, compact_roi } = detectAndSummarizeCompactions(
    stepOutputs.map((x) => x.stepRecord),
    [],
    { effectiveLimit: resolvedLimits.effective_limit, compactWarnPct },
  );

  // Group fallback DB steps into turns (honoring turn_number hints if present, else one turn per step).
  /** @type {Array<{ turn_number: number, prompt_title: string, ts_ms: number, steps: Array<Record<string, any>> }>} */
  const turns = [];
  const hasHints = stepOutputs.some((x) => x.turnHint != null);
  if (hasHints) {
    /** @type {Map<number, { turn_number: number, prompt_title: string, ts_ms: number, steps: Array<Record<string, any>> }>} */
    const byTurn = new Map();
    for (const item of stepOutputs) {
      const key = item.turnHint ?? 1;
      let grp = byTurn.get(key);
      if (!grp) {
        grp = { turn_number: turns.length + 1, prompt_title: '', ts_ms: item.stepRecord.ts_ms, steps: [] };
        byTurn.set(key, grp);
        turns.push(grp);
      }
      grp.steps.push(item.stepRecord);
    }
  } else {
    for (let idx = 0; idx < stepOutputs.length; idx++) {
      const item = stepOutputs[idx];
      turns.push({
        turn_number: idx + 1,
        prompt_title: '',
        ts_ms: item.stepRecord.ts_ms,
        steps: [item.stepRecord],
      });
    }
  }

  const fill_pct =
    resolvedLimits.effective_limit > 0
      ? Number(((current_tokens / resolvedLimits.effective_limit) * 100).toFixed(2))
      : 0.0;
  const ttl_remaining_sec = computeTtlRemainingSec(
    lastDs.ts_ms || null,
    ttlProfile.ttlMs,
    nowMs,
    false,
  );

  return {
    context_breakdown: {
      session_id: sessionId,
      model_id: activeModelId,
      model_display: activeModelDisplay,
      current_tokens,
      ...resolvedLimits,
      fill_pct,
      precision_total: 'exact',
      precision_breakdown: 'estimated',
      categories,
      tool_output_subsplit,
      top_hogs: [],
      ttl_remaining_sec,
      ttl_source: ttlProfile.source,
      compact_roi,
    },
    cache_diagnostics,
    compactions,
    turns,
    ttl_observations,
  };
}

/**
 * Analyze a session's `transcript.jsonl` reconciled with exact `dbSteps` from SQLite.
 * Produces contract-compliant `context_breakdown`, `cache_diagnostics`, `compactions`, `turns`,
 * and `ttl_observations` with strict sanitization and exact category sum invariant.
 * @param {{
 *   sessionId?: string,
 *   transcriptPath?: string,
 *   dbSteps?: Array<Record<string, any>>,
 *   modelId?: string,
 *   modelDisplay?: string,
 *   limits?: Record<string, any> | null,
 *   compactWarnPct?: number,
 *   ttlWarnSec?: number,
 *   nowMs?: number,
 *   priorObservations?: Array<Record<string, any>>
 * }} [options]
 */
export function analyzeSessionTranscript({
  sessionId = '',
  transcriptPath = '',
  dbSteps = [],
  modelId = '',
  modelDisplay = '',
  limits = null,
  compactWarnPct = 75,
  ttlWarnSec = 300,
  nowMs = Date.now(),
  priorObservations = [],
} = {}) {
  const safeNow = Number.isFinite(nowMs) ? nowMs : Date.now();
  // ttlWarnSec is a UI countdown warning threshold, never the provider cache prior TTL.
  const priorMs = DEFAULT_TTL_MS;
  const normalizedDbSteps = (Array.isArray(dbSteps) ? dbSteps : [])
    .filter((s) => s && typeof s === 'object')
    .map((s, idx) => normalizeDbStep(s, idx, modelId, modelDisplay));

  const transcriptSteps = transcriptPath ? readTranscriptJsonl(transcriptPath) : [];
  const measuredTranscriptIndices = [];
  for (let i = 0; i < transcriptSteps.length; i++) {
    if (isMeasuredTranscriptStep(transcriptSteps[i])) {
      measuredTranscriptIndices.push(i);
    }
  }

  // Graceful fallback when transcript.jsonl is missing or has no measured turns.
  if (measuredTranscriptIndices.length === 0) {
    return analyzeDbStepsFallback({
      sessionId,
      normalizedDbSteps,
      modelId,
      modelDisplay,
      limits,
      compactWarnPct,
      ttlWarnSec,
      nowMs: safeNow,
      priorObservations,
    });
  }

  // Build DB reconciliation strategy: prefer exact step_index matches when any overlap exists,
  // otherwise match measured PLANNER_RESPONSE turns sequentially.
  /** @type {Map<number, number>} */
  const dbIndexByStepIndex = new Map();
  for (let i = 0; i < normalizedDbSteps.length; i++) {
    const si = normalizedDbSteps[i].step_index;
    if (!dbIndexByStepIndex.has(si)) dbIndexByStepIndex.set(si, i);
  }
  const hasAnyExactMatch = measuredTranscriptIndices.some((ti) => {
    const si = transcriptSteps[ti].step_index;
    return typeof si === 'number' && Number.isFinite(si) && dbIndexByStepIndex.has(si);
  });
  const consumedDbIndices = new Set();
  let seqDbCursor = 0;

  /**
   * Match a measured transcript step to a normalized DB step (or null).
   * @param {Record<string, any>} step
   */
  const matchDbStep = (step) => {
    if (normalizedDbSteps.length === 0) return null;
    if (hasAnyExactMatch) {
      if (typeof step.step_index === 'number' && Number.isFinite(step.step_index)) {
        const dbPos = dbIndexByStepIndex.get(step.step_index);
        if (dbPos !== undefined && !consumedDbIndices.has(dbPos)) {
          consumedDbIndices.add(dbPos);
          return normalizedDbSteps[dbPos];
        }
      }
      return null;
    }
    while (seqDbCursor < normalizedDbSteps.length && consumedDbIndices.has(seqDbCursor)) {
      seqDbCursor += 1;
    }
    if (seqDbCursor < normalizedDbSteps.length) {
      const idx = seqDbCursor++;
      consumedDbIndices.add(idx);
      return normalizedDbSteps[idx];
    }
    return null;
  };

  const buckets = emptyCategories();
  const toolOutputBytes = emptySubsplit();

  /** @type {Array<{ label: string, detail: string, tool: string, category: string, tokens_est: number, turn: number, step_index: number }>} */
  const allHogs = [];
  /** @type {Array<{ turn_number: number, prompt_title: string, ts_ms: number, steps: Array<Record<string, any>> }>} */
  const userTurns = [];
  /** @type {{ turn_number: number, prompt_title: string, ts_ms: number, steps: Array<Record<string, any>> } | null} */
  let activeUserTurn = null;
  let nextTurnNumber = 1;

  /** @type {Array<{ stepRecord: Record<string, any>, missUnattributed: boolean, gapMs: number | null }>} */
  const measuredEntries = [];
  /** @type {Array<Record<string, any>>} */
  const turnCacheRecords = [];
  /** @type {Array<{ gapMs: number, warm: boolean, effortSwitch?: boolean }>} */
  const survivalEvents = [];
  /** @type {Array<{ modelKey: string, model_id: string, gapMs: number, warm: boolean, observedAtMs: number }>} */
  const ttl_observations = [];
  /** @type {Array<Record<string, any>>} */
  const checkpointsForCompaction = [];

  /** @type {Map<string, { stepIdx: number, stepIndex: number, ctx: number, turnStartMs: number, turnEndMs: number, hasTs: boolean, effort: string, toolCalls: Array<Record<string, any>> }>} */
  const lastByModelPhase = new Map();
  /** @type {Map<string, number>} */
  const lastCtxByModel = new Map();

  let prevTurnIdx = -1;
  let prevCtx = 0;
  let prevBilledOutput = 0;
  let prevVisibleOutput = 0;
  let prevThinking = 0;
  let prevModelIdentity = '';
  let prevModelKey = '';
  let prevPhase = 'plan';
  let inExecutionPhase = false;
  let executionInterrupted = false;
  let plannerModel = '';
  let executorModel = '';
  let rawModel = modelId;
  let peakContext = 0;
  let lastTurnMs = 0;

  /**
   * @type {{
   *   step_index: number,
   *   ts_ms: number,
   *   summary_tokens: number,
   *   before_tokens: number,
   *   transcriptIdx: number,
   *   series_index: number
   * } | null}
   */
  let pendingCheckpoint = null;

  for (let i = 0; i < transcriptSteps.length; i++) {
    const step = transcriptSteps[i];

    const isUserStep = step.type === 'USER_INPUT' || step.source === 'USER_EXPLICIT';
    if (isUserStep) {
      if (inExecutionPhase) executionInterrupted = true;
      inExecutionPhase = false;
      const contentStr = typeof step.content === 'string' ? step.content : '';
      if (!HARNESS_REPROMPT_RE.test(contentStr)) {
        const promptTitle = cleanPromptTitleSanitized(contentStr, 64);
        const tsMs = parseTsMs(step.created_at);
        if (activeUserTurn && activeUserTurn.steps.length === 0) {
          // Consecutive user prompt before any model turn: keep latest sanitized title.
          if (promptTitle) activeUserTurn.prompt_title = promptTitle;
          if (tsMs > 0) activeUserTurn.ts_ms = tsMs;
        } else {
          activeUserTurn = {
            turn_number: nextTurnNumber++,
            prompt_title: promptTitle,
            ts_ms: tsMs,
            steps: [],
          };
          userTurns.push(activeUserTurn);
        }
      }
      continue;
    }

    if (
      executionInterrupted &&
      step.type === 'SYSTEM_MESSAGE' &&
      PLAN_REVIEW_DUE_RE.test(String(step.content || ''))
    ) {
      inExecutionPhase = true;
      executionInterrupted = false;
    }

    if (step.type === 'CHECKPOINT') {
      const contentLen = typeof step.content === 'string' ? step.content.length : 0;
      const outTok = validTokenCount(step.output_tokens);
      const done = step.status === 'DONE' || outTok > 0 || contentLen > 0;
      if (!done) continue;

      lastByModelPhase.clear();
      lastCtxByModel.clear();
      const summaryTokens = outTok > 0 ? outTok : Math.ceil(contentLen / 3.8);
      for (const k of DYNAMIC_KEYS) buckets[k] = 0;
      for (const k of SUBSPLIT_KEYS) toolOutputBytes[k] = 0;
      buckets.summary = summaryTokens;
      allHogs.length = 0;

      const cpStepIndex =
        typeof step.step_index === 'number' && Number.isFinite(step.step_index)
          ? Math.round(step.step_index)
          : i;
      const currentTurnNum = activeUserTurn ? activeUserTurn.turn_number : Math.max(1, userTurns.length);
      if (summaryTokens >= 50) {
        allHogs.push({
          label: 'Compaction summary',
          detail: 'Compacted conversation summary',
          tool: 'CHECKPOINT',
          category: 'summary',
          tokens_est: summaryTokens,
          turn: currentTurnNum,
          step_index: cpStepIndex,
        });
      }

      pendingCheckpoint = {
        step_index: cpStepIndex,
        ts_ms: parseTsMs(step.created_at),
        summary_tokens: summaryTokens,
        before_tokens: pendingCheckpoint ? pendingCheckpoint.before_tokens : prevCtx,
        transcriptIdx: i,
        series_index: measuredEntries.length,
      };
      continue;
    }

    if (!isMeasuredTranscriptStep(step)) continue;

    const matchedDb = matchDbStep(step);
    const fresh_input = matchedDb ? matchedDb.fresh_input : validTokenCount(step.input_tokens);
    const cache_write = matchedDb ? matchedDb.cache_write : validTokenCount(step.cache_write_tokens);
    const cache_read = matchedDb ? matchedDb.cache_read : validTokenCount(step.cache_read_tokens);
    const thinking = matchedDb ? matchedDb.thinking : validTokenCount(step.thinking_tokens);
    const billed_output = matchedDb ? matchedDb.billed_output : validTokenCount(step.output_tokens);
    const visible_output = matchedDb
      ? matchedDb.visible_output
      : Math.max(0, billed_output - Math.min(thinking, billed_output));
    const total_tokens = matchedDb
      ? matchedDb.total_tokens
      : fresh_input + cache_write + cache_read + visible_output + thinking;
    const ctx = matchedDb
      ? matchedDb.context_tokens
      : fresh_input + cache_write + cache_read;

    if (ctx > peakContext) peakContext = ctx;

    if (
      executionInterrupted &&
      Array.isArray(step.tool_calls) &&
      step.tool_calls.some((tc) => tc?.name === 'enter_plan_mode')
    ) {
      inExecutionPhase = true;
    }
    executionInterrupted = false;

    const stepRawModel =
      (matchedDb && matchedDb.model_id) ||
      (typeof step.model === 'string' && step.model) ||
      '';
    if (stepRawModel) {
      rawModel = stepRawModel;
      if (inExecutionPhase) executorModel = stepRawModel;
      else plannerModel = stepRawModel;
    }
    const turnModel = (inExecutionPhase ? executorModel : plannerModel) || stepRawModel || modelId;
    if (turnModel) rawModel = turnModel;
    const unknownModel = `?${inExecutionPhase ? 'exec' : 'plan'}`;
    const modelIdentity = turnModel || unknownModel;
    const turnModelKey = normalizeModelKey(turnModel);
    const ctxKey = turnModel ? turnModelKey : unknownModel;
    const turnEffort =
      (matchedDb && matchedDb.model_effort) ||
      (matchedDb && extractModelEffort(matchedDb.raw_model_id)) ||
      (typeof step.model === 'string' && extractModelEffort(step.model)) ||
      (matchedDb && extractModelEffort(matchedDb.model_id)) ||
      extractModelEffort(turnModel);
    const phase = inExecutionPhase ? 'exec' : 'plan';
    const turnModelDisplay =
      (matchedDb && matchedDb.model_display) ||
      formatModelDisplay(turnModel) ||
      modelDisplay;

    const stepIndex =
      typeof step.step_index === 'number' && Number.isFinite(step.step_index)
        ? Math.round(step.step_index)
        : matchedDb
          ? matchedDb.step_index
          : i;
    const parsedStepTs = parseTsMs(step.created_at);
    const stepTsMs = (matchedDb && matchedDb.ts_ms > 0 ? matchedDb.ts_ms : parsedStepTs) || 0;
    const hasTurnTs = stepTsMs > 0;
    if (stepTsMs > 0) lastTurnMs = stepTsMs;

    if (!activeUserTurn) {
      activeUserTurn = {
        turn_number: nextTurnNumber++,
        prompt_title: '',
        ts_ms: stepTsMs,
        steps: [],
      };
      userTurns.push(activeUserTurn);
    } else if (activeUserTurn.ts_ms === 0 && stepTsMs > 0) {
      activeUserTurn.ts_ms = stepTsMs;
    }
    const currentTurnNumber = activeUserTurn.turn_number;

    const prevStep = !pendingCheckpoint && prevTurnIdx >= 0 ? transcriptSteps[prevTurnIdx] : null;
    const prevToolCalls = Array.isArray(prevStep?.tool_calls) ? prevStep.tool_calls : [];

    const betweenStart = pendingCheckpoint ? pendingCheckpoint.transcriptIdx + 1 : prevTurnIdx + 1;
    const between = transcriptSteps.slice(betweenStart, i);

    const est = {
      systemPrompt: 0,
      files: 0,
      skills: 0,
      terminal: 0,
      web: 0,
      mcpTools: 0,
      thinking: 0,
      assistant: 0,
      userMessages: 0,
    };

    /** @type {Array<{ label: string, detail: string, tool: string, category: string, estTokens: number, turn: number, step_index: number }>} */
    const pendingHogs = [];
    let toolResultIdx = 0;

    for (let k = 0; k < between.length; k++) {
      const s = between[k];
      const isUser = s.type === 'USER_INPUT' || s.source === 'USER_EXPLICIT';
      const contentStr = typeof s.content === 'string' ? s.content : '';
      const contentLen = contentStr.length;
      const betweenStepIdx =
        typeof s.step_index === 'number' && Number.isFinite(s.step_index)
          ? Math.round(s.step_index)
          : betweenStart + k;

      if (isUser) {
        const mediaCount = Array.isArray(s.media) ? s.media.length : 0;
        est.userMessages += Math.ceil(contentLen / 3.5) + mediaCount * 258;
      } else if (s.type === 'SYSTEM_MESSAGE') {
        if (contentLen > 0) {
          est.systemPrompt += Math.ceil(contentLen / 3.5);
        }
      } else if (
        s.type !== 'PLANNER_RESPONSE' &&
        s.type !== 'ERROR_MESSAGE' &&
        s.type !== 'CHECKPOINT'
      ) {
        const tc =
          prevToolCalls[toolResultIdx] ||
          (typeof s.tool_name === 'string'
            ? { name: s.tool_name, args: s.tool_args && typeof s.tool_args === 'object' ? s.tool_args : {} }
            : undefined);
        toolResultIdx += 1;
        const cat = classifyToolCategory(tc?.name, tc?.args);
        const subKey = classifyToolOutputSubsplit(tc?.name);
        const utf8Bytes = contentLen > 0 ? Buffer.byteLength(contentStr, 'utf8') : 0;
        toolOutputBytes[subKey] += utf8Bytes;

        const estTok = Math.ceil(contentLen / 3.2);
        est[cat] += estTok;
        if (estTok >= 40) {
          const desc = describeToolCallSanitized(tc);
          pendingHogs.push({
            label: desc.label,
            detail: desc.detail,
            tool: desc.tool,
            category: cat,
            estTokens: estTok,
            turn: currentTurnNumber,
            step_index: betweenStepIdx,
          });
        }
      }
    }

    if (prevStep) {
      const prevStepIdxVal =
        typeof prevStep.step_index === 'number' && Number.isFinite(prevStep.step_index)
          ? Math.round(prevStep.step_index)
          : prevTurnIdx;
      const rawThinkingLen = typeof prevStep.thinking === 'string' ? prevStep.thinking.length : 0;
      const contentLen = typeof prevStep.content === 'string' ? prevStep.content.length : 0;
      let assistantCallChars = 0;
      let planChars = 0;

      for (const tc of prevToolCalls) {
        let tcLen = 0;
        try {
          tcLen = JSON.stringify(tc).length;
        } catch {
          tcLen = 0;
        }
        if (tc?.name === 'exit_plan_mode') {
          planChars += tcLen;
          const planEst = Math.ceil(tcLen / 3.5);
          if (planEst >= 50) {
            pendingHogs.push({
              label: 'Execution plan',
              detail: 'exit_plan_mode plan',
              tool: 'exit_plan_mode',
              category: 'thinking',
              estTokens: planEst,
              turn: currentTurnNumber,
              step_index: prevStepIdxVal,
            });
          }
        } else {
          assistantCallChars += tcLen;
          if (EDIT_TOOLS.has(tc?.name)) {
            const editEst = Math.ceil(tcLen / 3.5);
            if (editEst >= 50) {
              const desc = describeToolCallSanitized(tc);
              pendingHogs.push({
                label: desc.label,
                detail: desc.detail,
                tool: desc.tool,
                category: 'assistant',
                estTokens: editEst,
                turn: currentTurnNumber,
                step_index: prevStepIdxVal,
              });
            }
          }
        }
      }

      const estAssistantChars = Math.ceil((contentLen + assistantCallChars) / 3.5);
      const estThinkingChars = Math.ceil((rawThinkingLen + planChars) / 3.5);
      const estAssistant = Math.max(estAssistantChars, prevVisibleOutput);
      const estThinkingBase = Math.max(estThinkingChars, prevThinking);
      const unprintedGap = Math.max(0, prevBilledOutput - estAssistant - estThinkingBase);
      est.assistant = estAssistant;
      est.thinking = estThinkingBase + unprintedGap;
    }

    let compacted = false;
    let delta = prevTurnIdx === -1 ? ctx : ctx - prevCtx;

    if (pendingCheckpoint) {
      compacted = true;
      delta = ctx - pendingCheckpoint.before_tokens;

      // Preserve baseline (`unexposedBaseline` + explicit `systemPrompt`) up to `ctx`.
      const priorBaseline = buckets.unexposedBaseline + buckets.systemPrompt;
      if (priorBaseline > ctx) {
        const scaledBase = allocateProportionally(
          ctx,
          buckets,
          'unexposedBaseline',
          ['unexposedBaseline', 'systemPrompt'],
        );
        buckets.unexposedBaseline = scaledBase.unexposedBaseline;
        buckets.systemPrompt = scaledBase.systemPrompt;
      }

      const remAfterBase = Math.max(0, ctx - buckets.unexposedBaseline - buckets.systemPrompt);
      for (const k of DYNAMIC_KEYS) buckets[k] = 0;

      if (remAfterBase <= buckets.summary) {
        buckets.summary = remAfterBase;
      } else {
        const extra = remAfterBase - buckets.summary;
        const allocKeys = est.systemPrompt > 0 ? [...DYNAMIC_KEYS, 'systemPrompt'] : DYNAMIC_KEYS;
        const nonSummaryEst = allocKeys.reduce((acc, k) => acc + est[k], 0);
        if (nonSummaryEst > 0) {
          const dynamicShare = Math.min(extra, nonSummaryEst);
          const additions = allocateProportionally(dynamicShare, est, 'userMessages', allocKeys);
          for (const k of DYNAMIC_KEYS) buckets[k] = additions[k];
          if (est.systemPrompt > 0) buckets.systemPrompt += additions.systemPrompt;
          buckets.summary += extra - dynamicShare;

          const scale = dynamicShare / nonSummaryEst;
          for (const hog of pendingHogs) {
            const tok = Math.round(hog.estTokens * scale);
            if (tok >= 50) {
              allHogs.push({
                label: hog.label,
                detail: hog.detail,
                tool: hog.tool,
                category: hog.category,
                tokens_est: tok,
                turn: hog.turn,
                step_index: hog.step_index,
              });
            }
          }
        } else {
          buckets.summary += extra;
        }
      }

      const summaryHogIdx = allHogs.findIndex(
        (h) => h.tool === 'CHECKPOINT' && h.category === 'summary',
      );
      if (buckets.summary >= 50) {
        if (summaryHogIdx >= 0) {
          allHogs[summaryHogIdx].tokens_est = buckets.summary;
          allHogs[summaryHogIdx].turn = currentTurnNumber;
        } else {
          allHogs.push({
            label: 'Compaction summary',
            detail: 'Compacted conversation summary',
            tool: 'CHECKPOINT',
            category: 'summary',
            tokens_est: buckets.summary,
            turn: currentTurnNumber,
            step_index: pendingCheckpoint.step_index,
          });
        }
      } else if (summaryHogIdx >= 0) {
        allHogs.splice(summaryHogIdx, 1);
      }

      checkpointsForCompaction.push({
        step_index: pendingCheckpoint.step_index,
        ts_ms: pendingCheckpoint.ts_ms || stepTsMs,
        before_tokens: pendingCheckpoint.before_tokens,
        after_tokens: ctx,
        summary_tokens: pendingCheckpoint.summary_tokens,
        series_index: measuredEntries.length,
      });
      pendingCheckpoint = null;
    } else if (prevTurnIdx === -1) {
      // CRITICAL Contract §5: Only allocate explicitly observed transcript text before turn 1;
      // place the remaining unexposed baseline into `unexposedBaseline` — never fabricate systemPrompt/mcpTools.
      const exposedEstSum = EXPOSED_INITIAL_KEYS.reduce((acc, k) => acc + est[k], 0);
      const exposedTokens = Math.min(ctx, exposedEstSum);
      if (exposedTokens > 0) {
        const initialAlloc = allocateProportionally(
          exposedTokens,
          est,
          'userMessages',
          EXPOSED_INITIAL_KEYS,
        );
        for (const k of EXPOSED_INITIAL_KEYS) {
          buckets[k] = initialAlloc[k];
        }
        const initScale = exposedEstSum > 0 ? exposedTokens / exposedEstSum : 1;
        for (const hog of pendingHogs) {
          const tok = Math.round(hog.estTokens * initScale);
          if (tok >= 50) {
            allHogs.push({
              label: hog.label,
              detail: hog.detail,
              tool: hog.tool,
              category: hog.category,
              tokens_est: tok,
              turn: hog.turn,
              step_index: hog.step_index,
            });
          }
        }
      }
      buckets.unexposedBaseline = Math.max(0, ctx - exposedTokens);
    } else if (delta >= 0) {
      const allocKeys = est.systemPrompt > 0 ? [...DYNAMIC_KEYS, 'systemPrompt'] : DYNAMIC_KEYS;
      const totalEst = allocKeys.reduce((acc, k) => acc + est[k], 0);
      if (totalEst > 0) {
        const additions = allocateProportionally(delta, est, 'thinking', allocKeys);
        for (const k of allocKeys) {
          buckets[k] += additions[k];
        }
        const scale = delta / totalEst;
        for (const hog of pendingHogs) {
          const tok = Math.round(hog.estTokens * scale);
          if (tok >= 50) {
            allHogs.push({
              label: hog.label,
              detail: hog.detail,
              tool: hog.tool,
              category: hog.category,
              tokens_est: tok,
              turn: hog.turn,
              step_index: hog.step_index,
            });
          }
        }
      } else if (delta > 0) {
        buckets.unexposedBaseline += delta;
      }
    } else {
      // Context shrank without an explicit CHECKPOINT.
      const sameModel =
        !prevModelIdentity ||
        modelIdentity === prevModelIdentity ||
        prevModelIdentity === unknownModel;
      const before = sameModel ? prevCtx : lastCtxByModel.get(ctxKey);
      compacted = before != null && before > 0 && ctx < before * COMPACTION_SHRINK;

      const priorBase = buckets.unexposedBaseline + buckets.systemPrompt;
      if (priorBase > ctx) {
        const scaledBase = allocateProportionally(
          ctx,
          buckets,
          'unexposedBaseline',
          ['unexposedBaseline', 'systemPrompt'],
        );
        buckets.unexposedBaseline = scaledBase.unexposedBaseline;
        buckets.systemPrompt = scaledBase.systemPrompt;
      }
      const rem = Math.max(0, ctx - buckets.unexposedBaseline - buckets.systemPrompt);
      const priorNonBase = SCALABLE_KEYS.reduce((acc, k) => acc + buckets[k], 0);
      if (priorNonBase > 0) {
        const nextScaled = allocateProportionally(rem, buckets, 'thinking', SCALABLE_KEYS);
        for (const k of SCALABLE_KEYS) buckets[k] = nextScaled[k];
      } else if (rem > 0) {
        buckets.unexposedBaseline += rem;
      }

      if (compacted && priorNonBase > 0) {
        const ratio = rem / priorNonBase;
        for (const hog of allHogs) {
          hog.tokens_est = Math.round(hog.tokens_est * ratio);
        }
      }
    }

    enforceExactCategorySum(buckets, ctx);

    // Compute cache timing and invalidation attribution for this measured turn.
    const modelPhaseKey = `${turnModelKey}:${phase}`;
    const prevSame = lastByModelPhase.get(modelPhaseKey) || null;

    let turnEndMs = stepTsMs;
    if (hasTurnTs && i + 1 < transcriptSteps.length) {
      const nextStep = transcriptSteps[i + 1];
      const isNextBoundary =
        nextStep.type === 'USER_INPUT' ||
        nextStep.source === 'USER_EXPLICIT' ||
        nextStep.type === 'PLANNER_RESPONSE' ||
        nextStep.type === 'CHECKPOINT';
      if (!isNextBoundary && nextStep.created_at) {
        const nextTs = parseTsMs(nextStep.created_at);
        if (nextTs >= stepTsMs) turnEndMs = nextTs;
      }
    }

    /** @type {number | null} */
    let turnGapMs = null;
    /** @type {number | null} */
    let idleMs = null;
    let prevRunMs = 0;
    if (prevSame && hasTurnTs && prevSame.hasTs && stepTsMs >= prevSame.turnStartMs) {
      turnGapMs = stepTsMs - prevSame.turnStartMs;
      prevRunMs =
        prevSame.turnEndMs > prevSame.turnStartMs
          ? prevSame.turnEndMs - prevSame.turnStartMs
          : 0;
      idleMs = Math.max(0, stepTsMs - prevSame.turnEndMs);
    }

    const isIncompleteTurn = typeof step.status === 'string' && step.status !== 'DONE';
    const isConsecutiveSameModelPhase =
      prevTurnIdx >= 0 && turnModelKey === prevModelKey && phase === prevPhase;
    const retention =
      prevSame && prevSame.ctx > 0 ? Math.min(1, Math.max(0, cache_read / prevSame.ctx)) : 0;
    const rebilledTokens = prevSame
      ? Math.max(0, Math.min(prevSame.ctx, ctx) - cache_read)
      : 0;

    const isEffortSwitch = Boolean(
      !compacted &&
        !isIncompleteTurn &&
        isConsecutiveSameModelPhase &&
        prevSame &&
        turnEffort &&
        prevSame.effort &&
        turnEffort !== prevSame.effort,
    );

    /** @type {{ kind: string, label: string, detail: string, isPrefixMutation: boolean } | null} */
    let breakCache = null;
    const getBreakInfo = () => {
      if (!breakCache) {
        breakCache = attributeCacheBreak({
          between,
          prevToolCalls: prevSame ? prevSame.toolCalls : prevToolCalls,
          prevStepIndex: prevSame ? prevSame.stepIndex : -1,
        });
      }
      return breakCache;
    };

    let selfEviction = false;
    if (
      !compacted &&
      !isIncompleteTurn &&
      isConsecutiveSameModelPhase &&
      prevSame &&
      turnGapMs !== null &&
      prevSame.ctx >= 4096
    ) {
      if (isEffortSwitch) {
        survivalEvents.push({ gapMs: turnGapMs, warm: retention >= 0.5, effortSwitch: true });
      } else {
        const isWarm = retention >= 0.5;
        const isCold = retention < 0.1;
        if (isWarm || (isCold && !getBreakInfo().isPrefixMutation)) {
          selfEviction = Boolean(!isWarm && prevRunMs >= 45_000 && idleMs !== null && idleMs <= 5_000);
          survivalEvents.push({ gapMs: turnGapMs, warm: isWarm, effortSwitch: false });
          if (turnGapMs >= 15_000) {
            if (isWarm) {
              ttl_observations.push({
                modelKey: turnModelKey,
                model_id: turnModel,
                gapMs: turnGapMs,
                warm: true,
                observedAtMs: stepTsMs || safeNow,
              });
            } else if (turnGapMs >= 30_000 && !selfEviction) {
              ttl_observations.push({
                modelKey: turnModelKey,
                model_id: turnModel,
                gapMs: turnGapMs,
                warm: false,
                observedAtMs: stepTsMs || safeNow,
              });
            }
          }
        }
      }
    }

    /** @type {string | null} */
    let cache_event = null;
    let cache_cause_label = '';
    let wasted_tokens_est = 0;
    let missUnattributed = false;
    let isPrefixMutation = false;

    if (compacted) {
      cache_event = 'compacted';
      cache_cause_label = defaultCacheCauseLabel('compacted');
    } else if (prevTurnIdx >= 0 && (turnModelKey !== prevModelKey || phase !== prevPhase)) {
      cache_event = 'model_switch';
      cache_cause_label = defaultCacheCauseLabel('model_switch');
    } else if (isEffortSwitch && retention < 0.25) {
      cache_event = 'effort_switch';
      cache_cause_label = defaultCacheCauseLabel('effort_switch');
    } else if (!isIncompleteTurn && prevSame && prevSame.ctx >= 4096 && retention < 0.25) {
      wasted_tokens_est = rebilledTokens;
      const brk = getBreakInfo();
      if (brk.isPrefixMutation) {
        cache_event = 'prefix_mutated';
        cache_cause_label = brk.label;
        isPrefixMutation = true;
      } else {
        missUnattributed = true;
      }
    }

    const stepRecord = {
      step_index: stepIndex,
      ts_ms: stepTsMs,
      model_id: turnModel,
      model_display: turnModelDisplay,
      model_effort: turnEffort || '',
      orchestrator_role: (matchedDb && matchedDb.orchestrator_role) || '',
      fresh_input,
      cache_write,
      cache_read,
      visible_output,
      thinking,
      billed_output,
      total_tokens,
      context_tokens: ctx,
      delta_context: delta,
      ttft_ms: matchedDb ? matchedDb.ttft_ms : null,
      decode_ms: matchedDb ? matchedDb.decode_ms : null,
      latency_ms: matchedDb ? matchedDb.latency_ms : null,
      tps_e2e: matchedDb ? matchedDb.tps_e2e : null,
      tps_decode: matchedDb ? matchedDb.tps_decode : null,
      speed_regime_used: matchedDb ? matchedDb.speed_regime_used : null,
      filter_reason: matchedDb ? matchedDb.filter_reason : null,
      cache_event,
      cache_cause_label: sanitizeDisplayText(cache_cause_label, 64),
      wasted_tokens_est,
    };

    activeUserTurn.steps.push(stepRecord);
    measuredEntries.push({ stepRecord, missUnattributed, gapMs: turnGapMs });

    turnCacheRecords.push({
      ctx,
      cacheRead: cache_read,
      prevSameCtx: prevSame?.ctx ?? 0,
      gapMs: turnGapMs,
      compacted,
      modelSwitch: cache_event === 'model_switch',
      effortSwitch: isEffortSwitch,
      isIncomplete: isIncompleteTurn,
      isPrefixMutation,
      cache_event,
      wasted_tokens_est,
    });

    if (!isIncompleteTurn) {
      lastCtxByModel.set(ctxKey, ctx);
      lastByModelPhase.set(modelPhaseKey, {
        stepIdx: i,
        stepIndex,
        ctx,
        turnStartMs: stepTsMs,
        turnEndMs,
        hasTs: hasTurnTs,
        effort: turnEffort,
        toolCalls: Array.isArray(step.tool_calls) ? step.tool_calls : [],
      });
    }

    if (Array.isArray(step.tool_calls)) {
      for (const tc of step.tool_calls) {
        if (tc?.name === 'exit_plan_mode') inExecutionPhase = true;
        else if (tc?.name === 'enter_plan_mode') inExecutionPhase = false;
      }
    }

    prevCtx = ctx;
    prevBilledOutput = billed_output;
    prevVisibleOutput = visible_output;
    prevThinking = thinking;
    prevModelIdentity = modelIdentity;
    if (!isIncompleteTurn) {
      prevModelKey = turnModelKey;
      prevPhase = phase;
    }
    prevTurnIdx = i;
  }

  // Handle a pending CHECKPOINT that occurred after the final measured turn.
  const compactedPending = Boolean(pendingCheckpoint);
  let current_tokens = prevCtx;
  if (pendingCheckpoint) {
    current_tokens = buckets.unexposedBaseline + buckets.systemPrompt + buckets.summary;
    enforceExactCategorySum(buckets, current_tokens);
    checkpointsForCompaction.push({
      step_index: pendingCheckpoint.step_index,
      ts_ms: pendingCheckpoint.ts_ms || lastTurnMs,
      before_tokens: pendingCheckpoint.before_tokens,
      after_tokens: current_tokens,
      summary_tokens: pendingCheckpoint.summary_tokens,
      series_index: measuredEntries.length,
    });
  }

  // Filter out empty user turn shells and assign sequential 1-based turn_number.
  const turns = userTurns
    .filter((t) => t.steps.length > 0)
    .map((t, idx) => ({
      turn_number: idx + 1,
      prompt_title: sanitizeDisplayText(t.prompt_title, 64),
      ts_ms: t.ts_ms,
      steps: t.steps,
    }));

  const activeModelId = rawModel || modelId;
  const activeModelDisplay =
    (measuredEntries.length > 0
      ? measuredEntries[measuredEntries.length - 1].stepRecord.model_display
      : '') ||
    modelDisplay ||
    formatModelDisplay(activeModelId);
  const activeModelKey = normalizeModelKey(activeModelId);

  // Estimate learned or prior TTL profile and classify unattributed misses.
  const matchingOwnObs = activeModelKey
    ? ttl_observations.filter((o) => !o.modelKey || o.modelKey === activeModelKey)
    : ttl_observations;
  const pooledObs = [
    ...selectPriorObservations(priorObservations, activeModelKey),
    ...matchingOwnObs,
  ];
  const ttlProfile = estimateTtlProfile(pooledObs, { nowMs: safeNow, priorMs });

  for (const entry of measuredEntries) {
    if (entry.missUnattributed) {
      const cls = classifyUnattributedMiss(entry.gapMs, ttlProfile.ttlMs);
      entry.stepRecord.cache_event = cls;
      entry.stepRecord.cache_cause_label = sanitizeDisplayText(defaultCacheCauseLabel(cls), 64);
    }
  }

  const cache_diagnostics = buildCacheDiagnostics(turnCacheRecords, pooledObs, {
    ttlMs: ttlProfile.ttlMs,
    nowMs: safeNow,
    priorMs,
    survivalEvents,
  });

  // Allocate tool_output_subsplit proportional to UTF-8 byte weights scaled to total tool-output tokens.
  const totalToolTokens =
    buckets.files + buckets.skills + buckets.terminal + buckets.web + buckets.mcpTools;
  const totalToolBytes = SUBSPLIT_KEYS.reduce((acc, k) => acc + toolOutputBytes[k], 0);
  const tool_output_subsplit =
    totalToolTokens > 0 && totalToolBytes > 0
      ? /** @type {{ command: number, file_read: number, search: number, mcp: number, other: number }} */ (
          allocateProportionally(totalToolTokens, toolOutputBytes, 'other', SUBSPLIT_KEYS)
        )
      : emptySubsplit();

  // Rank and sanitize Top Context Hogs (>= 50 est tokens, top 8 descending).
  const top_hogs = allHogs
    .filter((h) => Number.isFinite(h.tokens_est) && h.tokens_est >= 50)
    .sort((a, b) => b.tokens_est - a.tokens_est || b.step_index - a.step_index)
    .slice(0, 8)
    .map((h) => ({
      label: sanitizeDisplayText(h.label, 64),
      detail: sanitizeDisplayText(h.detail, 64),
      tool: sanitizeDisplayText(h.tool, 64) || 'tool',
      category: h.category,
      tokens_est: Math.round(h.tokens_est),
      turn: h.turn,
      step_index: h.step_index,
    }));

  const resolvedLimits = resolveContextLimits(activeModelId, limits, Math.max(peakContext, current_tokens));
  const { compactions, compact_roi } = detectAndSummarizeCompactions(
    measuredEntries.map((e) => e.stepRecord),
    checkpointsForCompaction,
    {
      effectiveLimit: resolvedLimits.effective_limit,
      compactWarnPct,
    },
  );

  const fill_pct =
    resolvedLimits.effective_limit > 0
      ? Number(((current_tokens / resolvedLimits.effective_limit) * 100).toFixed(2))
      : 0.0;
  const ttl_remaining_sec = computeTtlRemainingSec(
    lastTurnMs || null,
    ttlProfile.ttlMs,
    safeNow,
    compactedPending,
  );

  return {
    context_breakdown: {
      session_id: sessionId,
      model_id: activeModelId,
      model_display: activeModelDisplay,
      current_tokens,
      ...resolvedLimits,
      fill_pct,
      precision_total: compactedPending ? 'estimated' : 'exact',
      precision_breakdown: 'estimated',
      categories: { ...buckets },
      tool_output_subsplit,
      top_hogs,
      ttl_remaining_sec,
      ttl_source: ttlProfile.source,
      compact_roi,
    },
    cache_diagnostics,
    compactions,
    turns,
    ttl_observations,
  };
}
