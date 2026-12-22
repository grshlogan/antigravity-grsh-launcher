/**
 * Read-only Antigravity conversation SQLite session parser with /fork deduplication,
 * step/gen_metadata joining, dual-regime speed evaluation, and offline cost estimation.
 *
 * Adapted from VibeBar v0.1.18 (MIT License, Copyright (c) 2026 VibeBar Contributors).
 */

import fs from 'node:fs';
import path from 'node:path';
import {
  decodeGenMetadataRow,
  decodeParentReferenceUuids,
  decodeStepMetadata,
  decodeStepPayloadFlags,
} from './proto.mjs';
import {
  detectOrchestratorRole,
  estimateStepCostUsd,
  extractModelEffort,
  formatModelName,
  inferModelLimits,
  isClaudeModel,
  resolveAntigravityModelId,
  resolveModelPricing,
} from './models.mjs';
import {
  computePercentile,
  computeWeightedTps,
  evaluateStepSpeed,
} from './speed.mjs';
import {
  isSqliteLockError,
  openReadOnlySqlite,
  sanitizeLabel,
} from './subagents.mjs';

/**
 * Sanitize and truncate short display text to <= maxLen characters.
 *
 * @param {unknown} raw
 * @param {number} [maxLen=64]
 * @returns {string}
 */
export function sanitizeShortText(raw, maxLen = 64) {
  return sanitizeLabel(raw, maxLen);
}

/**
 * Parse a single Antigravity conversation SQLite database strictly read-only.
 *
 * Accepts either `parseSessionDb(dbPath, sessionId, options)` or
 * `parseSessionDb(dbPath, { sessionId, pricingOverrides, ... })`.
 *
 * @param {string} dbPath
 * @param {string | object} [sessionIdOrOptions]
 * @param {object} [maybeOptions={}]
 */
export function parseSessionDb(dbPath, sessionIdOrOptions, maybeOptions = {}) {
  let options = maybeOptions || {};
  let rawSessionId = '';
  if (sessionIdOrOptions && typeof sessionIdOrOptions === 'object') {
    options = sessionIdOrOptions;
    rawSessionId = options.sessionId ?? options.session_id ?? '';
  } else {
    rawSessionId = sessionIdOrOptions ?? '';
  }
  const sid =
    String(rawSessionId ?? '').trim() ||
    (typeof dbPath === 'string' && dbPath ? path.basename(dbPath, path.extname(dbPath)) : '');
  const db = openReadOnlySqlite(dbPath);
  if (!db) {
    return { skipped_locked: true, session_id: sid };
  }

  let disk_bytes = 0;
  let file_mtime_ms = 0;
  try {
    const st = fs.statSync(dbPath);
    disk_bytes = st.size;
    file_mtime_ms = Math.round(st.mtimeMs);
  } catch {
    // Ignore stat errors; DB handle is already open
  }

  const pricingOverrides = options.pricingOverrides ?? options.pricing_overrides ?? [];
  const limitOverride = options.contextLimitOverride ?? options.envOverride ?? '';

  try {
    const tableRows = db
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
      .all();
    const tables = new Set(tableRows.map((r) => String(r.name)));

    // 1. Decode gen_metadata rows keyed by idx
    const genMap = new Map();
    if (tables.has('gen_metadata')) {
      const genRows = db.prepare('SELECT idx, data FROM gen_metadata ORDER BY idx').all();
      for (const row of genRows) {
        if (!row.data) continue;
        const decoded = decodeGenMetadataRow(row.data);
        if (decoded) {
          genMap.set(Number(row.idx), decoded);
        }
      }
    }

    // 2. Decode optional parent_references UUIDs
    const parentRefSet = new Set();
    const parent_references = [];
    if (tables.has('parent_references')) {
      const refRows = db.prepare('SELECT idx, data FROM parent_references ORDER BY idx').all();
      for (const row of refRows) {
        if (!row.data) continue;
        const uuids = decodeParentReferenceUuids(row.data);
        for (const u of uuids) {
          if (!parentRefSet.has(u)) {
            parentRefSet.add(u);
            parent_references.push(u);
          }
        }
      }
    }

    // 3. Query completed planner steps (step_type = 15 AND status IN (3, 5)).
    // Includes status = 3 (DONE) and status = 5 (historical cleaned state after /compact
    // whose metadata and gen_metadata still retain full billed tokens), while excluding
    // status = 6/7 and other non-completed states.
    const steps = [];
    let is_fork_deduped = false;
    let fork_skipped_steps = 0;
    let lastResolvedModel = '';
    let prevContextTokens = null;
    let peakContext = 0;
    let lastStepTsMs = 0;

    if (tables.has('steps')) {
      const colRows = db.prepare('PRAGMA table_info(steps)').all();
      const cols = new Set(colRows.map((c) => String(c.name)));

      if (cols.has('idx') && cols.has('metadata')) {
        const hasStepPayload = cols.has('step_payload');
        const hasStepType = cols.has('step_type');
        const hasStatus = cols.has('status');

        const selectCols = hasStepPayload ? 'idx, metadata, step_payload' : 'idx, metadata';
        const whereParts = [];
        if (hasStepType) whereParts.push('step_type = 15');
        if (hasStatus) whereParts.push('status IN (3, 5)');
        const whereClause = whereParts.length > 0 ? `WHERE ${whereParts.join(' AND ')}` : '';

        const stepRows = db
          .prepare(`SELECT ${selectCols} FROM steps ${whereClause} ORDER BY idx`)
          .all();

        const sidLower = sid.toLowerCase();

        for (const row of stepRows) {
          const stepMeta = row.metadata ? decodeStepMetadata(row.metadata) : {
            tsMs: null,
            usage: null,
            hasGenRef: false,
            genIdx: null,
            sourceSession: '',
          };

          // /fork deduplication: skip steps originating from another session
          if (stepMeta.sourceSession && stepMeta.sourceSession.toLowerCase() !== sidLower) {
            is_fork_deduped = true;
            fork_skipped_steps++;
            continue;
          }

          const gen =
            stepMeta.hasGenRef && stepMeta.genIdx !== null
              ? genMap.get(stepMeta.genIdx) ?? null
              : null;

          const usage = gen?.usage ?? stepMeta.usage ?? null;
          if (!usage) continue;

          const resolved = gen ? resolveAntigravityModelId(gen.baseModel, gen.tieredModel) : '';
          if (resolved) {
            lastResolvedModel = resolved;
          }

          const model_id = resolved || lastResolvedModel || 'antigravity';
          const model_display = formatModelName(model_id) || 'Antigravity';
          const pickNonUnknown = (val) => {
            const s = String(val ?? '').trim();
            return s && s.toLowerCase() !== 'unknown' ? s : '';
          };
          const raw_model_id =
            (gen ? pickNonUnknown(gen.tieredModel) || pickNonUnknown(gen.baseModel) : '') || model_id;
          const model_effort =
            (gen ? extractModelEffort(gen.tieredModel) || extractModelEffort(gen.baseModel) : '') || '';
          const orchestrator_role = gen
            ? detectOrchestratorRole(gen.baseModel, gen.tieredModel, gen.kv)
            : '';
          const isClaude = isClaudeModel(model_id, gen?.kv?.used_claude ?? '');

          const context_tokens = usage.freshInput + usage.cacheWrite + usage.cacheRead;
          const delta_context =
            prevContextTokens === null ? context_tokens : context_tokens - prevContextTokens;
          prevContextTokens = context_tokens;
          if (context_tokens > peakContext) {
            peakContext = context_tokens;
          }

          const payloadFlags =
            hasStepPayload && row.step_payload ? decodeStepPayloadFlags(row.step_payload) : null;

          const speed = evaluateStepSpeed({
            visibleOutput: usage.visibleOutput,
            thinking: usage.thinking,
            ttftMs: gen?.ttftMs ?? null,
            decodeMs: gen?.decodeMs ?? null,
            latencyMs: gen?.latencyMs ?? null,
            rawDecodeZero: gen?.rawDecodeZero ?? false,
            isClaude,
            payloadFlags,
          });

          const pricing = resolveModelPricing(model_id, pricingOverrides);
          const cost = estimateStepCostUsd(usage, pricing);

          if (typeof stepMeta.tsMs === 'number' && stepMeta.tsMs > lastStepTsMs) {
            lastStepTsMs = stepMeta.tsMs;
          }

          steps.push({
            step_index: Number(row.idx),
            ts_ms: stepMeta.tsMs,
            raw_model_id,
            model_id,
            model_display,
            model_effort,
            orchestrator_role,
            is_claude: isClaude,
            fresh_input: usage.freshInput,
            cache_write: usage.cacheWrite,
            cache_read: usage.cacheRead,
            visible_output: usage.visibleOutput,
            thinking: usage.thinking,
            billed_output: usage.billedOutput,
            total_tokens: usage.totalTokens,
            gen_tokens: speed.gen_tokens,
            context_tokens,
            delta_context,
            ttft_ms: speed.ttft_ms,
            decode_ms: speed.decode_ms,
            latency_ms: speed.latency_ms,
            tps_e2e: speed.tps_e2e,
            tps_decode: speed.tps_decode,
            speed_regime_used: speed.speed_regime_used,
            filter_reason: speed.filter_reason,
            is_filtered_sample: speed.is_filtered_sample,
            cost_usd_est: cost.cost_usd_est,
            cache_saved_usd_est: cost.cache_saved_usd_est,
            has_tag10: usage.hasTag10,
            gen_idx: stepMeta.hasGenRef ? stepMeta.genIdx : null,
            kv: gen?.kv ?? {},
          });
        }
      }
    }

    // 4. Aggregate summary_totals
    let fresh_input_tokens = 0;
    let cache_write_tokens = 0;
    let cache_read_tokens = 0;
    let visible_output_tokens = 0;
    let thinking_tokens = 0;
    let billed_output_tokens = 0;
    let total_tokens = 0;
    let cost_usd_est = 0;
    let cache_saved_usd_est = 0;
    let filtered_speed_samples = 0;

    const ttftValues = [];
    const latencyValues = [];

    for (const s of steps) {
      fresh_input_tokens += s.fresh_input;
      cache_write_tokens += s.cache_write;
      cache_read_tokens += s.cache_read;
      visible_output_tokens += s.visible_output;
      thinking_tokens += s.thinking;
      billed_output_tokens += s.billed_output;
      total_tokens += s.total_tokens;
      cost_usd_est += s.cost_usd_est;
      cache_saved_usd_est += s.cache_saved_usd_est;
      if (s.is_filtered_sample) filtered_speed_samples++;
      if (s.ttft_ms !== null) ttftValues.push(s.ttft_ms);
      if (s.latency_ms !== null) latencyValues.push(s.latency_ms);
    }

    const cacheDenom = fresh_input_tokens + cache_write_tokens + cache_read_tokens;
    const cache_hit_rate = cacheDenom > 0 ? (cache_read_tokens / cacheDenom) * 100.0 : 0.0;
    const avg_ttft_ms =
      ttftValues.length > 0
        ? ttftValues.reduce((sum, v) => sum + v, 0) / ttftValues.length
        : null;
    const ttft_latest_ms = ttftValues.length > 0 ? ttftValues[ttftValues.length - 1] : null;
    const ttft_p50_ms = computePercentile(ttftValues, 0.5);
    const ttft_p95_ms = computePercentile(ttftValues, 0.95);
    const latency_p50_ms = computePercentile(latencyValues, 0.5);
    const tps_e2e = computeWeightedTps(steps, 'e2e');
    const tps_decode = computeWeightedTps(steps, 'decode');
    const current_context = prevContextTokens ?? 0;

    const primaryModelId = lastResolvedModel || 'antigravity';
    const primaryModelDisplay = formatModelName(primaryModelId) || 'Antigravity';
    const limits = inferModelLimits(primaryModelId, peakContext, limitOverride);

    return {
      skipped_locked: false,
      session_id: sid,
      model_id: primaryModelId,
      model_display: primaryModelDisplay,
      disk_bytes,
      file_mtime_ms,
      last_modified_ms: lastStepTsMs || file_mtime_ms,
      is_fork_deduped,
      fork_skipped_steps,
      parent_references,
      parent_ref_uuids: parent_references,
      limits,
      steps,
      summary_totals: {
        requests_count: steps.length,
        turns_count: steps.length,
        fresh_input_tokens,
        cache_write_tokens,
        cache_read_tokens,
        visible_output_tokens,
        thinking_tokens,
        billed_output_tokens,
        total_tokens,
        cache_hit_rate,
        cache_saved_tokens: cache_read_tokens,
        avg_ttft_ms,
        ttft_latest_ms,
        ttft_p50_ms,
        ttft_p95_ms,
        latency_p50_ms,
        tps_e2e,
        tps_decode,
        current_context,
        peak_context: peakContext,
        cost_usd_est,
        cache_saved_usd_est,
        filtered_speed_samples,
      },
    };
  } catch (err) {
    if (isSqliteLockError(err)) {
      return { skipped_locked: true, session_id: sid };
    }
    throw err;
  } finally {
    try {
      db.close();
    } catch {
      // Ignore close error
    }
  }
}
