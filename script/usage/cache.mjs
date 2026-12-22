// @ts-check
// Adapted from antigravity-context-intelligence v1.5.4 (MIT License, Copyright (c) 2026 souhhcong).
// Prompt-cache invalidation attribution, learned TTL MAP estimation, countdown, and survival curves.

import {
  FILE_READ_TOOLS,
  classifyToolCategory,
  cleanPromptTitleSanitized,
  describeToolCallSanitized,
  isToolsetMutationTool,
  sanitizeDisplayText,
} from './tools.mjs';

export const DEFAULT_TTL_MS = 300_000;
export const TTL_WARM_OUTLIER_MAX_MS = 25 * 60 * 1000;

const TTL_HALF_LIFE_MS = 14 * 24 * 60 * 60 * 1000;

// 41 log-spaced candidate TTLs spanning 60s..3600s.
const CANDIDATE_TTLS_SEC = Array.from({ length: 41 }, (_, i) =>
  Math.round(60 * Math.pow(60, i / 40)),
);

const CANDIDATE_SHARPNESS = [2, 4, 8, 16];

const LIKELY_TTL_FRACTION = 0.8;
const MIN_CACHE_CONTEXT_TOKENS = 4096;
const MISS_RETENTION_THRESHOLD = 0.25;

export const SURVIVAL_BINS = Object.freeze([
  Object.freeze({ id: '0-1m', label: '0-1m', minMs: 0, maxMs: 60_000 }),
  Object.freeze({ id: '1-2m', label: '1-2m', minMs: 60_000, maxMs: 120_000 }),
  Object.freeze({ id: '2-3m', label: '2-3m', minMs: 120_000, maxMs: 180_000 }),
  Object.freeze({ id: '3-4m', label: '3-4m', minMs: 180_000, maxMs: 240_000 }),
  Object.freeze({ id: '4-5m', label: '4-5m', minMs: 240_000, maxMs: 300_000 }),
  Object.freeze({ id: '5-10m', label: '5-10m', minMs: 300_000, maxMs: 600_000 }),
  Object.freeze({ id: '10-15m', label: '10-15m', minMs: 600_000, maxMs: 900_000 }),
  Object.freeze({ id: '>15m', label: '>15m', minMs: 900_000, maxMs: Infinity }),
]);

export const PREFIX_BREAK_KINDS = new Set([
  'rewind',
  'skill',
  'tools',
  'plan_mode',
  'system_message',
  'reprompt',
  'error',
]);

const HARNESS_REPROMPT_RE = /you did not call any tools|continue calling tools/i;

/**
 * Extract the inner text of a `<SYSTEM_MESSAGE>` block for classification only (never emitted raw).
 * @param {unknown} content
 * @returns {string}
 */
function systemMessageInner(content) {
  const s = String(content || '');
  const idx = s.lastIndexOf('<SYSTEM_MESSAGE>');
  const inner = idx >= 0 ? s.slice(idx + '<SYSTEM_MESSAGE>'.length) : s;
  return inner.replace(/<\/SYSTEM_MESSAGE>[\s\S]*$/, '').trim();
}

/**
 * Produce a static, safe category label for a harness SYSTEM_MESSAGE without leaking raw content.
 * @param {unknown} content
 * @returns {string}
 */
function describeSystemMessageSafe(content) {
  const inner = systemMessageInner(content);
  if (/^\[Context Intelligence\]/.test(inner)) return 'Context Intelligence nudge';
  if (/^Reminder: work efficiently/i.test(inner)) return 'efficiency reminder';
  if (/plan mode is (on|off)|\[plan review/i.test(inner)) return 'plan-mode notice';
  if (/BROWSER_HOST_FACTS/.test(inner)) return 'browser host facts';
  if (/All your (subagents|background tasks)/i.test(inner)) return 'background-task notice';
  if (/latest_browser_step_result/i.test(inner)) return 'browser step result';
  const sender = inner.match(/^\[Message\][^\n]*?\bsender=(\S+)/i)?.[1] || '';
  if (sender && sender !== 'system') {
    return /\/task-\d+/.test(sender) ? 'background task result' : 'subagent message';
  }
  return 'harness message';
}

/**
 * Attribute the most likely cause of a prompt-prefix cache break between two same-model turns.
 * Checks causes in priority order:
 * `rewind`, `skill`, `tools`, `system_message`, `reprompt`, `plan_mode`, `error`, `user`, `unknown`.
 * All returned strings are sanitized and `<= 64` code points.
 * @param {{ between?: Array<Record<string, any>>, prevToolCalls?: Array<Record<string, any>>, prevStepIndex?: number | null }} [options]
 * @returns {{ kind: string, label: string, detail: string, isPrefixMutation: boolean }}
 */
export function attributeCacheBreak({
  between = [],
  prevToolCalls = [],
  prevStepIndex = -1,
} = {}) {
  const safeBetween = Array.isArray(between) ? between : [];
  const safeCalls = Array.isArray(prevToolCalls) ? prevToolCalls : [];
  const prevIdx =
    typeof prevStepIndex === 'number' && Number.isFinite(prevStepIndex) && prevStepIndex >= 0
      ? prevStepIndex
      : -1;

  /** @type {Array<{ kind: string, label: string, detail: string }>} */
  const causes = [];
  /** @param {string} kind @param {string} label @param {string} detail */
  const add = (kind, label, detail) => {
    if (!causes.some((c) => c.kind === kind)) {
      causes.push({
        kind,
        label: sanitizeDisplayText(label, 64),
        detail: sanitizeDisplayText(detail, 64),
      });
    }
  };

  // 1. rewind: a user input step renumbered earlier than the previous turn's step_index.
  if (
    prevIdx >= 0 &&
    safeBetween.some(
      (s) =>
        (s?.type === 'USER_INPUT' || s?.source === 'USER_EXPLICIT') &&
        typeof s?.step_index === 'number' &&
        Number.isFinite(s.step_index) &&
        s.step_index < prevIdx,
    )
  ) {
    add('rewind', 'Rewind / edit', 'Conversation rewound to an earlier step');
  }

  // 2. skill: reading a skill file updates the prompt prefix.
  for (const tc of safeCalls) {
    if (FILE_READ_TOOLS.has(tc?.name) && classifyToolCategory(tc.name, tc.args) === 'skills') {
      const desc = describeToolCallSanitized(tc);
      add('skill', `Skill loaded: ${desc.label}`, desc.detail || desc.label);
    }
  }

  // 3. tools: toolset/plugin/MCP server mutation tool called.
  const toolsetTools = safeCalls
    .map((tc) => tc?.name)
    .filter((n) => typeof n === 'string' && isToolsetMutationTool(n));
  if (toolsetTools.length > 0) {
    const uniqueTools = [...new Set(toolsetTools)].join(', ');
    add('tools', 'Tool set changed', `Toolset mutation: ${uniqueTools}`);
  }

  // 4. system_message: harness injected a SYSTEM_MESSAGE step.
  for (const s of safeBetween) {
    if (s?.type === 'SYSTEM_MESSAGE') {
      const what = describeSystemMessageSafe(s.content);
      add('system_message', `Harness injection: ${what}`, `System message: ${what}`);
    }
  }

  // 5. reprompt: harness automatic re-prompt injected as user input.
  for (const s of safeBetween) {
    if (s?.type === 'USER_INPUT' || s?.source === 'USER_EXPLICIT') {
      const text = String(s.content || '');
      if (HARNESS_REPROMPT_RE.test(text)) {
        add('reprompt', 'Harness re-prompt', 'Harness prompted continuation after no tool calls');
      }
    }
  }

  // 6. plan_mode: enter_plan_mode / exit_plan_mode toggles the system prompt.
  if (
    safeCalls.some(
      (tc) => tc?.name === 'enter_plan_mode' || tc?.name === 'exit_plan_mode',
    )
  ) {
    add('plan_mode', 'Plan mode toggled', 'System prompt changes with plan mode');
  }

  // 7. error: API error / retry occurred between turns.
  if (safeBetween.some((s) => s?.type === 'ERROR_MESSAGE')) {
    add('error', 'API error / retry', 'Failed request retried before this turn');
  }

  // 8. user: normal new user message (appends rather than mutating prefix).
  for (const s of safeBetween) {
    if (s?.type === 'USER_INPUT' || s?.source === 'USER_EXPLICIT') {
      const text = String(s.content || '');
      if (!HARNESS_REPROMPT_RE.test(text)) {
        const cleanTitle = cleanPromptTitleSanitized(text, 64) || 'New user message';
        add('user', 'New user message', cleanTitle);
      }
    }
  }

  if (causes.length === 0) {
    return {
      kind: 'unknown',
      label: sanitizeDisplayText('No visible cause', 64),
      detail: sanitizeDisplayText('No visible prefix mutation in transcript', 64),
      isPrefixMutation: false,
    };
  }

  const first = causes[0];
  return {
    kind: first.kind,
    label: first.label,
    detail: first.detail,
    isPrefixMutation: PREFIX_BREAK_KINDS.has(first.kind),
  };
}

/**
 * Compute the conservative 75%-survival TTL safety window clamped to `[60_000, ttlMs]`.
 * @param {number} ttlMs
 * @param {number} sharpness
 * @returns {number}
 */
function computeSafeTtlMs(ttlMs, sharpness) {
  const T = ttlMs / 1000;
  const k = sharpness;
  const rawSafeMs = Math.round(T * Math.pow((1 - 0.75) / 0.75, 1 / k)) * 1000;
  return Math.min(ttlMs, Math.max(60_000, rawSafeMs));
}

/**
 * Estimate a per-model cache TTL profile from warm/cold gap observations via recency-weighted MAP.
 * Uses a 14-day half-life and grid search over 41 log-spaced candidate TTLs (60s..3600s)
 * and sharpness values `[2, 4, 8, 16]`.
 * @param {Array<{ gapMs?: number, warm?: boolean, observedAtMs?: number }>} [observations]
 * @param {{ nowMs?: number, priorMs?: number }} [options]
 * @returns {{ ttlMs: number, safeTtlMs: number, source: 'prior' | 'learned', regime: 'fixed' | 'variable', sharpness: number, sampleCount: number }}
 */
export function estimateTtlProfile(
  observations = [],
  { nowMs = Date.now(), priorMs = DEFAULT_TTL_MS } = {},
) {
  const safeNow = Number.isFinite(nowMs) ? nowMs : Date.now();
  const safePriorMs = Number.isFinite(priorMs) && priorMs > 0 ? priorMs : DEFAULT_TTL_MS;

  /** @type {Array<{ gapMs: number, gapSec: number, warm: boolean, weight: number }>} */
  const valid = [];
  for (const obs of observations || []) {
    if (!obs || !Number.isFinite(obs.gapMs) || obs.gapMs < 15_000 || typeof obs.warm !== 'boolean') {
      continue;
    }
    if (obs.warm === true && obs.gapMs > TTL_WARM_OUTLIER_MAX_MS) {
      continue;
    }
    const obsAt = Number.isFinite(obs.observedAtMs) ? Number(obs.observedAtMs) : safeNow;
    const ageMs = Math.max(0, safeNow - obsAt);
    const weight = Math.max(0.05, Math.pow(0.5, ageMs / TTL_HALF_LIFE_MS));
    valid.push({
      gapMs: obs.gapMs,
      gapSec: obs.gapMs / 1000,
      warm: obs.warm,
      weight,
    });
  }

  let warmCount = 0;
  let coldCount = 0;
  let allWarmMax = 0;
  let recentWarmMax = 0;
  let allColdMin = Infinity;
  let recentColdMin = Infinity;

  for (const item of valid) {
    if (item.warm) {
      warmCount += 1;
      if (item.gapMs > allWarmMax) allWarmMax = item.gapMs;
      if (item.weight >= 0.25 && item.gapMs > recentWarmMax) recentWarmMax = item.gapMs;
    } else {
      coldCount += 1;
      if (item.gapMs < allColdMin) allColdMin = item.gapMs;
      if (item.weight >= 0.25 && item.gapMs < recentColdMin) recentColdMin = item.gapMs;
    }
  }

  const sampleCount = valid.length;
  const longestWarmMs = recentWarmMax > 0 ? recentWarmMax : allWarmMax;
  const shortestColdMs = Number.isFinite(recentColdMin)
    ? recentColdMin
    : Number.isFinite(allColdMin)
      ? allColdMin
      : 0;

  if (sampleCount < 2) {
    return {
      ttlMs: safePriorMs,
      safeTtlMs: safePriorMs,
      source: 'prior',
      regime: 'fixed',
      sharpness: 8,
      sampleCount,
    };
  }

  if (coldCount === 0) {
    if (longestWarmMs > safePriorMs * 0.85) {
      const ttlMs = Math.min(3_600_000, Math.round(Math.max(safePriorMs, longestWarmMs * 1.15)));
      return {
        ttlMs,
        safeTtlMs: computeSafeTtlMs(ttlMs, 8),
        source: 'learned',
        regime: 'fixed',
        sharpness: 8,
        sampleCount,
      };
    }
    return {
      ttlMs: safePriorMs,
      safeTtlMs: safePriorMs,
      source: 'prior',
      regime: 'fixed',
      sharpness: 8,
      sampleCount,
    };
  }

  const recent = valid.filter((item) => item.weight >= 0.25);
  const fitPool =
    recent.some((item) => item.warm) && recent.some((item) => !item.warm) ? recent : valid;

  const priorSec = Math.max(1, safePriorMs / 1000);
  let bestScore = -Infinity;
  let bestT = Math.round(priorSec);
  let bestK = 8;

  for (const T of CANDIDATE_TTLS_SEC) {
    const tPriorPenalty = 0.6 * Math.pow(Math.log(T / priorSec), 2);
    for (const k of CANDIDATE_SHARPNESS) {
      let ll = 0;
      for (const item of fitPool) {
        const pRaw = 1 / (1 + Math.pow(item.gapSec / T, k));
        const p = Math.min(1 - 1e-6, Math.max(1e-6, pRaw));
        ll += item.weight * (item.warm ? Math.log(p) : Math.log(1 - p));
      }
      const score = ll - tPriorPenalty - 0.35 * Math.pow(Math.log(k / 8), 2);
      if (score > bestScore) {
        bestScore = score;
        bestT = T;
        bestK = k;
      }
    }
  }

  const regime =
    warmCount > 0 && coldCount > 0 && (longestWarmMs > shortestColdMs * 1.25 || bestK <= 3)
      ? 'variable'
      : 'fixed';

  const ttlMs = bestT * 1000;
  return {
    ttlMs,
    safeTtlMs: computeSafeTtlMs(ttlMs, bestK),
    source: 'learned',
    regime,
    sharpness: bestK,
    sampleCount,
  };
}

/**
 * Compute remaining seconds before the active prompt cache is expected to expire.
 * Returns `null` when timestamp is missing/invalid or the session just compacted.
 * @param {number | null | undefined} lastTurnMs
 * @param {number | null | undefined} ttlMs
 * @param {number} [nowMs]
 * @param {boolean} [compacted]
 * @returns {number | null}
 */
export function computeTtlRemainingSec(
  lastTurnMs,
  ttlMs,
  nowMs = Date.now(),
  compacted = false,
) {
  if (!lastTurnMs || !Number.isFinite(lastTurnMs) || lastTurnMs <= 0 || compacted) {
    return null;
  }
  const effectiveTtlMs =
    typeof ttlMs === 'number' && Number.isFinite(ttlMs) && ttlMs > 0 ? ttlMs : DEFAULT_TTL_MS;
  const safeNow = Number.isFinite(nowMs) ? nowMs : Date.now();
  const elapsedMs = Math.max(0, safeNow - lastTurnMs);
  return Math.max(0, Math.ceil((effectiveTtlMs - elapsedMs) / 1000));
}

/**
 * Classify an unattributed cache miss by its elapsed gap against `ttlMs`.
 * @param {number | null | undefined} gapMs
 * @param {number | null | undefined} ttlMs
 * @returns {'unknown' | 'ttl_expired' | 'likely_ttl_expired' | 'evicted'}
 */
export function classifyUnattributedMiss(gapMs, ttlMs) {
  if (gapMs == null || !Number.isFinite(gapMs)) return 'unknown';
  const effectiveTtl =
    typeof ttlMs === 'number' && Number.isFinite(ttlMs) && ttlMs > 0 ? ttlMs : DEFAULT_TTL_MS;
  if (gapMs >= effectiveTtl) return 'ttl_expired';
  if (gapMs >= effectiveTtl * LIKELY_TTL_FRACTION) return 'likely_ttl_expired';
  return 'evicted';
}

/**
 * Default sanitized human-readable cause label for a cache event.
 * @param {string | null | undefined} cacheEvent
 * @returns {string}
 */
export function defaultCacheCauseLabel(cacheEvent) {
  switch (cacheEvent) {
    case 'ttl_expired':
      return 'Cache TTL expired';
    case 'likely_ttl_expired':
      return 'Likely TTL expired';
    case 'evicted':
      return 'Provider cache eviction';
    case 'prefix_mutated':
      return 'Prompt prefix mutated';
    case 'unknown':
      return 'Unknown cache miss';
    case 'compacted':
      return 'Context compacted';
    case 'model_switch':
      return 'Model switched';
    case 'effort_switch':
      return 'Effort level changed';
    default:
      return '';
  }
}

/**
 * Build the contract `cache_diagnostics` payload (`UsageDashboard.cache_diagnostics`).
 * Classifies unattributed misses against the learned or provided TTL, counts prefix mutations,
 * accumulates wasted tokens, and builds the 8-bin `survival_curve` with finite `hit_rate` (0..100).
 * @param {Array<Record<string, any>>} [turnCacheRecords]
 * @param {Array<{ gapMs?: number, warm?: boolean, observedAtMs?: number }>} [observations]
 * @param {{ ttlMs?: number, nowMs?: number, priorMs?: number, survivalEvents?: Array<{ gapMs?: number, warm?: boolean, effortSwitch?: boolean }> }} [options]
 * @returns {{
 *   ttl_expired: number,
 *   likely_ttl_expired: number,
 *   evicted: number,
 *   prefix_mutated: number,
 *   unknown: number,
 *   wasted_tokens_est: number,
 *   survival_curve: Array<{ bin: string, hit_rate: number, samples: number }>
 * }}
 */
export function buildCacheDiagnostics(
  turnCacheRecords = [],
  observations = [],
  options = {},
) {
  const ttlProfile =
    typeof options.ttlMs === 'number' && Number.isFinite(options.ttlMs) && options.ttlMs > 0
      ? { ttlMs: options.ttlMs }
      : estimateTtlProfile(observations, {
          nowMs: options.nowMs ?? Date.now(),
          priorMs: options.priorMs ?? DEFAULT_TTL_MS,
        });
  const ttlMs = ttlProfile.ttlMs;

  let ttl_expired = 0;
  let likely_ttl_expired = 0;
  let evicted = 0;
  let prefix_mutated = 0;
  let unknown = 0;
  let wasted_tokens_est = 0;

  /** @type {Array<{ gapMs: number, warm: boolean }>} */
  const derivedSurvival = [];

  for (const r of turnCacheRecords || []) {
    if (!r || typeof r !== 'object') continue;
    const ctx = Math.max(0, Number(r.ctx ?? r.context_tokens ?? 0) || 0);
    const cacheRead = Math.max(0, Number(r.cacheRead ?? r.cache_read ?? 0) || 0);
    const prevSameCtx = Math.max(0, Number(r.prevSameCtx ?? r.prev_same_ctx ?? 0) || 0);
    const gapRaw = r.gapMs !== undefined ? r.gapMs : r.gap_ms;
    const gapMs = typeof gapRaw === 'number' && Number.isFinite(gapRaw) ? gapRaw : null;

    const retention =
      prevSameCtx > 0
        ? Math.min(1, Math.max(0, cacheRead / prevSameCtx))
        : typeof r.retention === 'number' && Number.isFinite(r.retention)
          ? Math.min(1, Math.max(0, r.retention))
          : 1;

    const computedWasted =
      typeof r.wasted_tokens_est === 'number' &&
      Number.isFinite(r.wasted_tokens_est) &&
      r.wasted_tokens_est > 0
        ? Math.round(r.wasted_tokens_est)
        : Math.max(0, Math.round(Math.min(prevSameCtx, ctx) - cacheRead));

    const preEvent = typeof r.cache_event === 'string' ? r.cache_event : null;
    const isPrefixMut =
      preEvent === 'prefix_mutated' ||
      Boolean(r.isPrefixMutation) ||
      PREFIX_BREAK_KINDS.has(r.breakKind);

    const isExpectedReset =
      Boolean(r.compacted) ||
      Boolean(r.modelSwitch) ||
      Boolean(r.effortSwitch) ||
      Boolean(r.isIncomplete) ||
      preEvent === 'compacted' ||
      preEvent === 'model_switch' ||
      preEvent === 'effort_switch';

    if (preEvent === 'prefix_mutated') {
      prefix_mutated += 1;
      wasted_tokens_est += computedWasted;
    } else if (!isExpectedReset && prevSameCtx >= MIN_CACHE_CONTEXT_TOKENS && retention < MISS_RETENTION_THRESHOLD) {
      if (isPrefixMut) {
        prefix_mutated += 1;
        wasted_tokens_est += computedWasted;
      } else {
        const cls = classifyUnattributedMiss(gapMs, ttlMs);
        if (cls === 'ttl_expired') ttl_expired += 1;
        else if (cls === 'likely_ttl_expired') likely_ttl_expired += 1;
        else if (cls === 'evicted') evicted += 1;
        else unknown += 1;
        wasted_tokens_est += computedWasted;
      }
    } else if (
      preEvent === 'ttl_expired' ||
      preEvent === 'likely_ttl_expired' ||
      preEvent === 'evicted' ||
      preEvent === 'unknown'
    ) {
      if (preEvent === 'ttl_expired') ttl_expired += 1;
      else if (preEvent === 'likely_ttl_expired') likely_ttl_expired += 1;
      else if (preEvent === 'evicted') evicted += 1;
      else unknown += 1;
      wasted_tokens_est += computedWasted;
    }

    // Collect survival curve samples when caller did not pass explicit survivalEvents.
    if (!Array.isArray(options.survivalEvents) && !isExpectedReset && !isPrefixMut && gapMs !== null && gapMs >= 0) {
      if (typeof r.warm === 'boolean') {
        derivedSurvival.push({ gapMs, warm: r.warm });
      } else if (prevSameCtx >= MIN_CACHE_CONTEXT_TOKENS && (retention >= 0.5 || retention < 0.1)) {
        derivedSurvival.push({ gapMs, warm: retention >= 0.5 });
      }
    }
  }

  /** @type {Array<{ gapMs: number, warm: boolean }>} */
  let survivalSource;
  if (Array.isArray(options.survivalEvents)) {
    survivalSource = options.survivalEvents.filter(
      (e) =>
        e &&
        !e.effortSwitch &&
        typeof e.gapMs === 'number' &&
        Number.isFinite(e.gapMs) &&
        e.gapMs >= 0 &&
        typeof e.warm === 'boolean',
    );
  } else if (derivedSurvival.length > 0) {
    survivalSource = derivedSurvival;
  } else {
    survivalSource = (observations || []).filter(
      (e) =>
        e &&
        typeof e.gapMs === 'number' &&
        Number.isFinite(e.gapMs) &&
        e.gapMs >= 0 &&
        typeof e.warm === 'boolean',
    );
  }

  const binStats = SURVIVAL_BINS.map((b) => ({
    id: b.id,
    minMs: b.minMs,
    maxMs: b.maxMs,
    hits: 0,
    samples: 0,
  }));

  for (const ev of survivalSource) {
    const bin = binStats.find((b) => ev.gapMs >= b.minMs && ev.gapMs < b.maxMs);
    if (!bin) continue;
    bin.samples += 1;
    if (ev.warm) bin.hits += 1;
  }

  const survival_curve = binStats.map((b) => ({
    bin: b.id,
    hit_rate: b.samples > 0 ? Number(((b.hits / b.samples) * 100).toFixed(2)) : 0.0,
    samples: b.samples,
  }));

  return {
    ttl_expired,
    likely_ttl_expired,
    evicted,
    prefix_mutated,
    unknown,
    wasted_tokens_est,
    survival_curve,
  };
}
