import test from 'node:test';
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { DatabaseSync } from 'node:sqlite';

import {
  MAX_SANITY_TOKENS,
  decodeDurationMs,
  decodeGenMetadataRow,
  decodeParentReferenceUuids,
  decodeStepMetadata,
  decodeStepPayloadFlags,
  decodeStepUsage,
  decodeTimestampMs,
  decodeVarint,
  parseProtoFields,
} from '../proto.mjs';

import {
  DEFAULT_MODEL_PRICING,
  classifyQuotaBucket,
  detectOrchestratorRole,
  estimateStepCostUsd,
  extractModelEffort,
  formatHeaderModelName,
  formatModelName,
  inferModelLimits,
  isClaudeModel,
  normalizeModelKey,
  resolveAntigravityModelId,
  resolveModelPricing,
} from '../models.mjs';

import {
  SPEED_CONSTANTS,
  buildCongestionRadar,
  computePercentile,
  computeRecentSpeed,
  computeWeightedTps,
  evaluateStepSpeed,
} from '../speed.mjs';

import {
  buildSubagentHierarchy,
  loadConversationSummaries,
  openReadOnlySqlite,
  parseWorkspaceLabel,
  sanitizeLabel,
} from '../subagents.mjs';

import { parseSessionDb, sanitizeShortText } from '../sessions.mjs';

// ---------------------------------------------------------------------------
// Protobuf encoding helpers for synthetic test fixtures
// ---------------------------------------------------------------------------

function encodeVarint(val) {
  let n = BigInt(val);
  if (n < 0n) {
    n = (1n << 64n) + n;
  }
  const bytes = [];
  do {
    let byte = Number(n & 0x7fn);
    n >>= 7n;
    if (n > 0n) byte |= 0x80;
    bytes.push(byte);
  } while (n > 0n);
  return Uint8Array.from(bytes);
}

function concatBytes(chunks) {
  const total = chunks.reduce((sum, c) => sum + c.length, 0);
  const out = new Uint8Array(total);
  let off = 0;
  for (const c of chunks) {
    out.set(c, off);
    off += c.length;
  }
  return out;
}

function fieldVarint(fieldNum, val) {
  const tag = (BigInt(fieldNum) << 3n) | 0n;
  return concatBytes([encodeVarint(tag), encodeVarint(val)]);
}

function fieldBytes(fieldNum, payload) {
  const buf = typeof payload === 'string' ? new TextEncoder().encode(payload) : payload;
  const tag = (BigInt(fieldNum) << 3n) | 2n;
  return concatBytes([encodeVarint(tag), encodeVarint(buf.length), buf]);
}

function fieldFixed64(fieldNum) {
  const tag = (BigInt(fieldNum) << 3n) | 1n;
  return concatBytes([encodeVarint(tag), new Uint8Array(8)]);
}

function fieldFixed32(fieldNum) {
  const tag = (BigInt(fieldNum) << 3n) | 5n;
  return concatBytes([encodeVarint(tag), new Uint8Array(4)]);
}

function encodeDuration(secs, nanos = 0) {
  const parts = [];
  if (secs !== 0) parts.push(fieldVarint(1, secs));
  if (nanos !== 0) parts.push(fieldVarint(2, nanos));
  return concatBytes(parts);
}

function encodeTimestamp(secs, nanos = 0) {
  const parts = [fieldVarint(1, secs)];
  if (nanos !== 0) parts.push(fieldVarint(2, nanos));
  return concatBytes(parts);
}

function encodeKvEntry(key, val) {
  return concatBytes([fieldBytes(1, key), fieldBytes(2, val)]);
}

function encodeStepUsageProto({
  modelEnum,
  freshInput,
  billedOutput,
  cacheWrite,
  cacheRead,
  thinking,
  visibleOutput,
}) {
  const parts = [];
  if (modelEnum !== undefined) parts.push(fieldVarint(1, modelEnum));
  if (freshInput !== undefined) parts.push(fieldVarint(2, freshInput));
  if (billedOutput !== undefined) parts.push(fieldVarint(3, billedOutput));
  if (cacheWrite !== undefined) parts.push(fieldVarint(4, cacheWrite));
  if (cacheRead !== undefined) parts.push(fieldVarint(5, cacheRead));
  if (thinking !== undefined) parts.push(fieldVarint(9, thinking));
  if (visibleOutput !== undefined) parts.push(fieldVarint(10, visibleOutput));
  return concatBytes(parts);
}

function encodeGenMetadataProto({
  usageBytes,
  ttftBytes,
  decodeBytes,
  baseModel,
  tieredModel,
  kv = {},
}) {
  const inner = [];
  if (usageBytes) inner.push(fieldBytes(4, usageBytes));
  if (ttftBytes !== undefined) inner.push(fieldBytes(11, ttftBytes));
  if (decodeBytes !== undefined) inner.push(fieldBytes(12, decodeBytes));
  if (baseModel !== undefined) inner.push(fieldBytes(19, baseModel));
  for (const [k, v] of Object.entries(kv)) {
    inner.push(fieldBytes(20, encodeKvEntry(k, v)));
  }
  if (tieredModel !== undefined) inner.push(fieldBytes(21, tieredModel));
  return fieldBytes(1, concatBytes(inner));
}

function encodeStepMetadataProto({ tsMs, usageBytes, hasGenRef = false, genIdx, sourceSession }) {
  const parts = [];
  if (tsMs !== undefined && tsMs !== null) {
    const secs = Math.floor(tsMs / 1000);
    const nanos = (tsMs % 1000) * 1_000_000;
    parts.push(fieldBytes(1, encodeTimestamp(secs, nanos)));
  }
  if (usageBytes) {
    parts.push(fieldBytes(9, usageBytes));
  }
  if (hasGenRef) {
    const refParts = [];
    if (genIdx !== undefined && genIdx !== null) {
      refParts.push(fieldVarint(3, genIdx));
    }
    if (sourceSession) {
      refParts.push(fieldBytes(4, sourceSession));
    }
    parts.push(fieldBytes(20, concatBytes(refParts)));
  }
  return concatBytes(parts);
}

function encodeStepPayloadProto({ text, thinkingSummary, toolCall = false }) {
  const inner = [];
  if (text !== undefined) inner.push(fieldBytes(1, text));
  if (thinkingSummary !== undefined) inner.push(fieldBytes(3, thinkingSummary));
  if (toolCall) inner.push(fieldBytes(7, 'tool_call_payload'));
  return fieldBytes(20, concatBytes(inner));
}

function sha256File(filePath) {
  return crypto.createHash('sha256').update(fs.readFileSync(filePath)).digest('hex');
}

// ---------------------------------------------------------------------------
// 1. proto.mjs tests
// ---------------------------------------------------------------------------

test('proto: decodeVarint BigInt, u64::MAX, and overflow rejection', () => {
  assert.equal(MAX_SANITY_TOKENS, 1_000_000_000);

  // Small & multi-byte values
  assert.deepEqual(decodeVarint(Uint8Array.from([0x00])), { value: 0n, nextOffset: 1 });
  assert.deepEqual(decodeVarint(Uint8Array.from([0xac, 0x02])), { value: 300n, nextOffset: 2 });

  // u64::MAX = 18446744073709551615n (9 x 0xff + 0x01)
  const u64MaxBytes = Uint8Array.from([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x01]);
  assert.deepEqual(decodeVarint(u64MaxBytes), {
    value: 18446744073709551615n,
    nextOffset: 10,
  });

  // u64 overflow: count === 9 && byte > 1
  const overflow1 = Uint8Array.from([0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x02]);
  assert.equal(decodeVarint(overflow1), null);

  // 11-byte varint rejected
  const overflow2 = Uint8Array.from([0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x01]);
  assert.equal(decodeVarint(overflow2), null);

  // Truncated varint rejected
  assert.equal(decodeVarint(Uint8Array.from([0x80, 0x80])), null);
  assert.equal(decodeVarint(Uint8Array.from([0x01]), 1), null);
});

test('proto: parseProtoFields wire types 0/1/2/5 and invalid field/wire rejection', () => {
  const buf = concatBytes([
    fieldVarint(1, 42),
    fieldFixed64(2),
    fieldBytes(3, 'hello'),
    fieldFixed32(4),
  ]);
  const fields = parseProtoFields(buf);
  assert.ok(fields);
  assert.equal(fields.length, 2);
  assert.deepEqual(fields[0], { fieldNum: 1, wireType: 0, varint: 42n });
  assert.equal(fields[1].fieldNum, 3);
  assert.equal(fields[1].wireType, 2);
  assert.equal(new TextDecoder().decode(fields[1].bytes), 'hello');

  // fieldNum === 0 -> null
  assert.equal(parseProtoFields(Uint8Array.from([0x00, 0x01])), null);
  // wireType 3 (deprecated start-group) -> null
  assert.equal(parseProtoFields(Uint8Array.from([(1 << 3) | 3])), null);
  // truncated fixed64 -> null
  assert.equal(parseProtoFields(Uint8Array.from([(1 << 3) | 1, 0, 0, 0])), null);
});

test('proto: decodeDurationMs & decodeTimestampMs boundaries', () => {
  assert.equal(decodeDurationMs(new Uint8Array(0)), 0);
  assert.equal(decodeDurationMs(encodeDuration(2, 345_999_999)), 2345);
  assert.equal(decodeDurationMs(encodeDuration(3600, 0)), 3_600_000);
  assert.equal(decodeDurationMs(encodeDuration(3600, 1_000_000)), null);
  assert.equal(decodeDurationMs(encodeDuration(1, 1_000_000_000)), null);
  assert.equal(decodeDurationMs(encodeDuration(-1, 0)), null);

  assert.equal(decodeTimestampMs(encodeTimestamp(1_700_000_000, 500_000_000)), 1_700_000_000_500);
  // nanos > 999_999_999 clamped
  assert.equal(decodeTimestampMs(encodeTimestamp(1_700_000_000, 1_500_000_000)), 1_700_000_000_999);
  // secs <= 0 rejected
  assert.equal(decodeTimestampMs(encodeTimestamp(0, 100)), null);
  assert.equal(decodeTimestampMs(encodeTimestamp(-5, 0)), null);
});

test('proto: decodeStepUsage 6-token decoding, tag10 fallback, and sentinel filtering', () => {
  // Full 6-token record including optional tag 4 (cacheWrite) and tag 10 (visibleOutput)
  const full = decodeStepUsage(
    encodeStepUsageProto({
      modelEnum: 19,
      freshInput: 1200,
      billedOutput: 700,
      cacheWrite: 300,
      cacheRead: 8500,
      thinking: 250,
      visibleOutput: 450,
    }),
  );
  assert.deepEqual(full, {
    modelEnum: 19,
    freshInput: 1200,
    billedOutput: 700,
    cacheWrite: 300,
    cacheRead: 8500,
    thinking: 250,
    visibleOutput: 450,
    totalTokens: 10700,
    hasTag10: true,
  });

  // Explicit tag10 === 0 (pure thinking step) must NOT trigger fallback
  const zeroVisible = decodeStepUsage(
    encodeStepUsageProto({
      freshInput: 500,
      billedOutput: 400,
      thinking: 400,
      visibleOutput: 0,
    }),
  );
  assert.equal(zeroVisible.hasTag10, true);
  assert.equal(zeroVisible.visibleOutput, 0);
  assert.equal(zeroVisible.thinking, 400);
  assert.equal(zeroVisible.totalTokens, 900);

  // Missing tag10 falls back to billedOutput - min(thinking, billedOutput)
  const fallback = decodeStepUsage(
    encodeStepUsageProto({
      freshInput: 1000,
      billedOutput: 600,
      thinking: 200,
    }),
  );
  assert.equal(fallback.hasTag10, false);
  assert.equal(fallback.visibleOutput, 400);
  assert.equal(fallback.thinking, 200);
  assert.equal(fallback.billedOutput, 600);
  assert.equal(fallback.totalTokens, 1600);

  // Missing tag10 with thinking > billedOutput clamps thinking to billedOutput
  const clamped = decodeStepUsage(
    encodeStepUsageProto({
      freshInput: 100,
      billedOutput: 150,
      thinking: 500,
    }),
  );
  assert.equal(clamped.hasTag10, false);
  assert.equal(clamped.thinking, 150);
  assert.equal(clamped.visibleOutput, 0);

  // Sentinel u64::MAX on tag10 triggers fallback; sentinel on cacheRead discarded
  const u64Max = 18446744073709551615n;
  const sentinel = decodeStepUsage(
    encodeStepUsageProto({
      modelEnum: 7,
      freshInput: 2000,
      billedOutput: 500,
      cacheRead: u64Max,
      thinking: 100,
      visibleOutput: 1_000_000_001n,
    }),
  );
  assert.equal(sentinel.cacheRead, 0);
  assert.equal(sentinel.hasTag10, false);
  assert.equal(sentinel.visibleOutput, 400);
  assert.equal(sentinel.thinking, 100);
  assert.equal(sentinel.totalTokens, 2500);

  // Only modelEnum + sentinel values -> returns null
  const onlySentinel = decodeStepUsage(
    encodeStepUsageProto({
      modelEnum: 99,
      freshInput: u64Max,
      billedOutput: u64Max,
    }),
  );
  assert.equal(onlySentinel, null);
});

test('proto: decodeGenMetadataRow, decodeStepMetadata, decodeStepPayloadFlags, decodeParentReferenceUuids', () => {
  const usageBytes = encodeStepUsageProto({
    modelEnum: 12,
    freshInput: 1000,
    billedOutput: 400,
    cacheRead: 5000,
    thinking: 100,
    visibleOutput: 300,
  });

  // Normal f11 + f12 pairing and f20 KV map
  const gen = decodeGenMetadataRow(
    encodeGenMetadataProto({
      usageBytes,
      ttftBytes: encodeDuration(1, 200_000_000),
      decodeBytes: encodeDuration(4, 500_000_000),
      baseModel: 'gemini-pro-orchestrator-neon',
      tieredModel: 'gemini-4-neon',
      kv: {
        model_enum: '12',
        used_claude: 'false',
        cascade_id: '11111111-2222-3333-4444-555555555555',
      },
    }),
  );
  assert.equal(gen.ttftMs, 1200);
  assert.equal(gen.decodeMs, 4500);
  assert.equal(gen.latencyMs, 5700);
  assert.equal(gen.rawDecodeZero, false);
  assert.equal(gen.baseModel, 'gemini-pro-orchestrator-neon');
  assert.equal(gen.tieredModel, 'gemini-4-neon');
  assert.equal(gen.kv.used_claude, 'false');
  assert.equal(gen.usage.totalTokens, 6400);

  // Decode duration === 0 -> rawDecodeZero = true, preserves latencyMs
  const zeroDec = decodeGenMetadataRow(
    encodeGenMetadataProto({
      usageBytes,
      ttftBytes: encodeDuration(2, 0),
      decodeBytes: new Uint8Array(0),
      baseModel: 'gemini-4-carbon',
    }),
  );
  assert.equal(zeroDec.ttftMs, null);
  assert.equal(zeroDec.decodeMs, null);
  assert.equal(zeroDec.latencyMs, 2000);
  assert.equal(zeroDec.rawDecodeZero, true);

  // Missing f12 or implausible total (< 100ms) -> null timing
  const missingF12 = decodeGenMetadataRow(
    encodeGenMetadataProto({
      usageBytes,
      ttftBytes: encodeDuration(1, 0),
    }),
  );
  assert.equal(missingF12.latencyMs, null);
  assert.equal(missingF12.rawDecodeZero, false);

  const tooFast = decodeGenMetadataRow(
    encodeGenMetadataProto({
      usageBytes,
      ttftBytes: encodeDuration(0, 40_000_000),
      decodeBytes: encodeDuration(0, 40_000_000),
    }),
  );
  assert.equal(tooFast.latencyMs, null);

  // decodeStepMetadata: proto3 default genIdx = 0 when f20 present without f3
  const stepMetaDefault = decodeStepMetadata(
    encodeStepMetadataProto({
      tsMs: 1_700_000_123_456,
      hasGenRef: true,
    }),
  );
  assert.equal(stepMetaDefault.tsMs, 1_700_000_123_456);
  assert.equal(stepMetaDefault.hasGenRef, true);
  assert.equal(stepMetaDefault.genIdx, 0);
  assert.equal(stepMetaDefault.sourceSession, '');

  // decodeStepPayloadFlags
  assert.deepEqual(
    decodeStepPayloadFlags(encodeStepPayloadProto({ text: '  \n\t ', thinkingSummary: 'plan', toolCall: true })),
    { hasText: false, hasThinkingSummary: true, hasToolCall: true },
  );
  assert.deepEqual(
    decodeStepPayloadFlags(encodeStepPayloadProto({ text: 'Hello world' })),
    { hasText: true, hasThinkingSummary: false, hasToolCall: false },
  );

  // decodeParentReferenceUuids
  const uuidA = 'AAAAAAAA-BBBB-CCCC-DDDD-EEEEEEEEEEEE';
  const uuidB = '11111111-2222-3333-4444-555555555555';
  const parentBuf = concatBytes([
    fieldBytes(1, uuidA),
    fieldBytes(2, '99999999-9999-9999-9999-999999999999'), // ignored field
    fieldBytes(6, uuidB),
    fieldBytes(6, uuidA.toLowerCase()), // deduped
    fieldBytes(1, 'not-a-uuid'),
  ]);
  assert.deepEqual(decodeParentReferenceUuids(parentBuf), [uuidA.toLowerCase(), uuidB]);
});

// ---------------------------------------------------------------------------
// 2. models.mjs tests
// ---------------------------------------------------------------------------

test('models: alias resolution, normalization, display formatting, and Claude detection', () => {
  assert.equal(resolveAntigravityModelId('gemini-pro-orchestrator-neon', ''), 'gemini-4-neon');
  assert.equal(formatModelName(resolveAntigravityModelId('gemini-pro-orchestrator-neon', '')), 'Gemini 4 Neon');
  assert.equal(
    resolveAntigravityModelId('gemini-pro-orchestrator-neon', 'gemini-pro-orchestrator'),
    'gemini-4-neon',
  );
  assert.equal(resolveAntigravityModelId('gemini-pro-orchestrator', 'gemini-flash'), 'gemini-4-carbon');
  assert.equal(resolveAntigravityModelId('gemini-flash-worker-agy', 'gemini-flash-worker-agy'), 'gemini-4-hydrogen');
  assert.equal(resolveAntigravityModelId('gemini-pro-orchestrator-g1-pro', ''), 'gemini-4-argon');
  assert.equal(resolveAntigravityModelId('gemini-pro-orchestrator-neon', 'claude-sonnet-4-5'), 'claude-sonnet-4-5');
  assert.equal(resolveAntigravityModelId('models/model_placeholder_m37', ''), 'model_placeholder_m37');
  assert.equal(resolveAntigravityModelId('model_placeholder_m37', ''), 'model_placeholder_m37');
  assert.equal(resolveAntigravityModelId('models/claude-sonnet-4-5', 'unknown'), 'claude-sonnet-4-5');

  assert.equal(normalizeModelKey('Gemini-4-Carbon-High'), 'gemini-4-carbon');
  assert.equal(extractModelEffort('claude-opus-4-6-xhigh'), 'xhigh');
  assert.equal(extractModelEffort('claude-opus-4-6'), '');

  assert.equal(formatModelName('gemini-4-carbon-high'), 'Gemini 4 Carbon');
  assert.equal(formatModelName('claude-sonnet-4-5'), 'Claude Sonnet 4.5');
  assert.equal(formatModelName('gpt-4o'), 'GPT 4o');
  assert.equal(formatModelName('antigravity'), 'Antigravity');
  assert.equal(formatHeaderModelName('gemini-4-carbon-high', 'gemini-4-carbon-low'), 'Gemini 4 Carbon');
  assert.equal(
    formatHeaderModelName('gemini-4-carbon', 'claude-sonnet-4-5'),
    'Gemini 4 Carbon / Claude Sonnet 4.5',
  );

  assert.equal(isClaudeModel('claude-sonnet-4-5'), true);
  assert.equal(isClaudeModel('opus-4-6'), true);
  assert.equal(isClaudeModel('gemini-4-carbon', 'true'), true);
  assert.equal(isClaudeModel('gemini-4-carbon', '1'), true);
  assert.equal(isClaudeModel('gemini-4-carbon', 'false'), false);
  assert.equal(isClaudeModel('octopus-1'), false);
});

test('models: context limits, 21-entry pricing table, longest-pattern overrides, and cost estimation', () => {
  assert.equal(DEFAULT_MODEL_PRICING.length, 21);

  const g4Low = inferModelLimits('gemini-4-carbon', 300_000);
  assert.deepEqual(g4Low, {
    effective_limit: 512_000,
    auto_compact_limit: 512_000,
    model_window_limit: 1_000_000,
    limit_source: 'default',
  });

  const g4High = inferModelLimits('gemini-4-carbon', 650_000);
  assert.equal(g4High.effective_limit, 1_000_000);

  const g4Override = inferModelLimits('gemini-4-carbon', 100_000, '256k');
  assert.equal(g4Override.auto_compact_limit, 256_000);
  assert.equal(g4Override.effective_limit, 256_000);
  assert.equal(g4Override.limit_source, 'override');

  const g4PctOverride = inferModelLimits('gemini-4-carbon', 100_000, '50%');
  assert.equal(g4PctOverride.auto_compact_limit, 500_000);

  const claudeStd = inferModelLimits('claude-sonnet-4-5', 250_000);
  assert.equal(claudeStd.model_window_limit, 200_000);
  assert.equal(claudeStd.effective_limit, 256_000);

  assert.equal(inferModelLimits('claude-sonnet-4-5-1m', 100_000).model_window_limit, 1_000_000);
  assert.equal(inferModelLimits('gemini-1.5-pro', 100_000).model_window_limit, 2_000_000);
  assert.equal(inferModelLimits('gpt-4.1', 100_000).model_window_limit, 1_000_000);
  assert.equal(inferModelLimits('gpt-5', 100_000).model_window_limit, 400_000);
  assert.equal(inferModelLimits('gpt-4o', 50_000).model_window_limit, 128_000);

  // Default pricing lookup
  const fable52 = resolveModelPricing('claude-fable-5-2');
  assert.equal(fable52.input_per_m, 8);
  assert.equal(fable52.output_per_m, 40);
  assert.equal(fable52.source, 'default');

  const neon = resolveModelPricing('gemini-pro-orchestrator-neon');
  assert.equal(neon.input_per_m, 4);
  assert.equal(neon.cache_read_per_m, 0.4);
  assert.equal(neon.output_per_m, 20);

  // Longest-pattern override priority
  const custom = resolveModelPricing('claude-sonnet-4-5', [
    { model_pattern: 'claude', input_per_m: 9, cache_write_per_m: 9, cache_read_per_m: 0.9, output_per_m: 90 },
    { model_pattern: 'claude-sonnet-4-5', input_per_m: 1.5, cache_write_per_m: 1.5, cache_read_per_m: 0.15, output_per_m: 7.5 },
  ]);
  assert.equal(custom.source, 'override');
  assert.equal(custom.input_per_m, 1.5);
  assert.equal(custom.output_per_m, 7.5);

  // Cost estimation + cache savings
  const cost = estimateStepCostUsd(
    {
      freshInput: 1_000_000,
      cacheWrite: 0,
      cacheRead: 1_000_000,
      visibleOutput: 500_000,
      thinking: 500_000,
      billedOutput: 0,
    },
    { input_per_m: 4, cache_write_per_m: 4, cache_read_per_m: 0.4, output_per_m: 20 },
  );
  assert.ok(Math.abs(cost.cost_usd_est - 24.4) < 1e-9);
  assert.ok(Math.abs(cost.cache_saved_usd_est - 3.6) < 1e-9);
});

// ---------------------------------------------------------------------------
// 3. speed.mjs tests
// ---------------------------------------------------------------------------

test('speed: dual-regime filtering, Claude exemption, collapse, burst, and thresholds', () => {
  assert.equal(SPEED_CONSTANTS.AGY_THINKING_MIN_DECODE_MS, 4_000);

  // Non-Claude < 4s thinking buffer downgrade
  const nonClaudeThink = evaluateStepSpeed({
    visibleOutput: 200,
    thinking: 150,
    ttftMs: 1200,
    decodeMs: 2500,
    latencyMs: 3700,
    isClaude: false,
  });
  assert.equal(nonClaudeThink.filter_reason, 'short_thinking_buffer');
  assert.equal(nonClaudeThink.is_filtered_sample, true);
  assert.equal(nonClaudeThink.ttft_ms, 1200);
  assert.equal(nonClaudeThink.decode_ms, null);
  assert.equal(nonClaudeThink.tps_decode, null);
  assert.ok(nonClaudeThink.tps_e2e > 90 && nonClaudeThink.tps_e2e < 100);
  assert.equal(nonClaudeThink.speed_regime_used, 'e2e');

  // Claude < 4s thinking exemption
  const claudeThink = evaluateStepSpeed({
    visibleOutput: 200,
    thinking: 150,
    ttftMs: 1200,
    decodeMs: 2500,
    latencyMs: 3700,
    isClaude: true,
  });
  assert.equal(claudeThink.filter_reason, null);
  assert.equal(claudeThink.is_filtered_sample, false);
  assert.equal(claudeThink.speed_regime_used, 'decode');
  assert.ok(Math.abs(claudeThink.tps_decode - 140) < 1e-6);

  // Non-Claude hidden reasoning prose downgrade
  const hiddenThink = evaluateStepSpeed({
    visibleOutput: 100,
    thinking: 80,
    ttftMs: 1000,
    decodeMs: 5000,
    latencyMs: 6000,
    isClaude: false,
    payloadFlags: { hasText: true, hasThinkingSummary: false, hasToolCall: false },
  });
  assert.equal(hiddenThink.filter_reason, 'short_thinking_buffer');
  assert.equal(hiddenThink.tps_decode, null);
  assert.equal(hiddenThink.speed_regime_used, 'e2e');

  // Pure buffered tool call (non-Claude)
  const toolOnly = evaluateStepSpeed({
    visibleOutput: 300,
    thinking: 0,
    ttftMs: 2000,
    decodeMs: 600,
    latencyMs: 2600,
    isClaude: false,
    payloadFlags: { hasText: false, hasThinkingSummary: false, hasToolCall: true },
  });
  assert.equal(toolOnly.filter_reason, 'buffered_tool_collapse');
  assert.equal(toolOnly.ttft_ms, null);
  assert.equal(toolOnly.decode_ms, null);
  assert.equal(toolOnly.tps_decode, null);
  assert.ok(toolOnly.tps_e2e > 100);
  assert.equal(toolOnly.speed_regime_used, 'e2e');

  // Collapse ratio (< 0.15 && > 350 tok/s) downgrades decode to e2e even on Claude
  const collapseRatio = evaluateStepSpeed({
    visibleOutput: 300,
    thinking: 0,
    ttftMs: 5000,
    decodeMs: 600,
    latencyMs: 5600,
    isClaude: true,
  });
  assert.equal(collapseRatio.filter_reason, 'buffered_tool_collapse');
  assert.equal(collapseRatio.tps_decode, null);
  assert.ok(collapseRatio.tps_e2e > 50);
  assert.equal(collapseRatio.speed_regime_used, 'e2e');

  // Burst artifact (> 1000 tok/s) discarded
  const burst = evaluateStepSpeed({
    visibleOutput: 1500,
    thinking: 0,
    ttftMs: 200,
    decodeMs: 600,
    latencyMs: 800,
    isClaude: true,
  });
  assert.equal(burst.filter_reason, 'burst_artifact');
  assert.equal(burst.tps_e2e, null);
  assert.equal(burst.tps_decode, null);
  assert.equal(burst.speed_regime_used, 'none');

  // < 100 tokens filtered
  const tooShortTok = evaluateStepSpeed({
    visibleOutput: 80,
    thinking: 0,
    ttftMs: 500,
    decodeMs: 1000,
    latencyMs: 1500,
    isClaude: true,
  });
  assert.equal(tooShortTok.tps_e2e, null);
  assert.equal(tooShortTok.tps_decode, null);
  assert.equal(tooShortTok.is_filtered_sample, true);

  // < 500ms duration filtered
  const tooShortDur = evaluateStepSpeed({
    visibleOutput: 120,
    thinking: 0,
    ttftMs: 150,
    decodeMs: 250,
    latencyMs: 400,
    isClaude: true,
  });
  assert.equal(tooShortDur.tps_e2e, null);
  assert.equal(tooShortDur.tps_decode, null);
  assert.equal(tooShortDur.is_filtered_sample, true);
});

test('speed: percentiles, weighted TPS, 15m window + 20-sample fallback, and congestion radar', () => {
  assert.equal(computePercentile([], 0.5), null);
  assert.equal(computePercentile([100, 200, 300, 400, 500], 0.5), 300);
  assert.equal(computePercentile([100, 200, 300, 400, 500], 0.95), 500);

  const now = 1_760_000_000_000;
  // 15m window active
  const recentSteps = [
    { ts_ms: now - 60_000, gen_tokens: 400, latency_ms: 4000, decode_ms: 2000, tps_e2e: 100, tps_decode: 200 },
    { ts_ms: now - 120_000, gen_tokens: 600, latency_ms: 6000, decode_ms: 4000, tps_e2e: 100, tps_decode: 150 },
    { ts_ms: now - 3_600_000, gen_tokens: 1000, latency_ms: 20000, decode_ms: 10000, tps_e2e: 50, tps_decode: 100 },
  ];
  const recentActive = computeRecentSpeed(recentSteps, now);
  assert.equal(recentActive.recent_fallback_used, false);
  assert.equal(recentActive.recent_15m_samples, 2);
  assert.ok(Math.abs(recentActive.recent_15m_tps_e2e - 100) < 1e-6);
  // Weighted decode: (400+600)*1000 / (2000+4000) = 166.6667
  assert.ok(Math.abs(recentActive.recent_15m_tps_decode - 1000 / 6) < 1e-6);

  // Empty 15m window falls back to latest <= 20 valid samples
  const oldSteps = Array.from({ length: 25 }, (_, i) => ({
    ts_ms: now - 7_200_000 + i * 1000,
    gen_tokens: 200,
    latency_ms: i >= 5 ? 2000 : 10000, // latest 20 are 100 tok/s, oldest 5 are 20 tok/s
    decode_ms: 1000,
    tps_e2e: i >= 5 ? 100 : 20,
    tps_decode: 200,
  }));
  const recentFallback = computeRecentSpeed(oldSteps, now);
  assert.equal(recentFallback.recent_fallback_used, true);
  assert.equal(recentFallback.recent_15m_samples, 20);
  assert.ok(Math.abs(recentFallback.recent_15m_tps_e2e - 100) < 1e-6);
  assert.equal(computeWeightedTps([], 'e2e'), null);

  // Congestion radar across normal / elevated / congested hours
  const dayStart = new Date(2026, 11, 20, 0, 0, 0, 0).getTime();
  const radarSteps = [
    // Hour 10: normal
    { ts_ms: dayStart + 10 * 3_600_000, model_id: 'gemini-4-carbon', ttft_ms: 1000, gen_tokens: 400, latency_ms: 5000, tps_e2e: 80 },
    { ts_ms: dayStart + 10 * 3_600_000 + 60_000, model_id: 'gemini-4-carbon', ttft_ms: 1100, gen_tokens: 400, latency_ms: 5000, tps_e2e: 80 },
    // Hour 15: elevated
    { ts_ms: dayStart + 15 * 3_600_000, model_id: 'gemini-4-carbon', ttft_ms: 4000, gen_tokens: 300, latency_ms: 8000, tps_e2e: 37.5 },
    // Hour 21: congested
    { ts_ms: dayStart + 21 * 3_600_000, model_id: 'gemini-4-carbon', ttft_ms: 9500, gen_tokens: 200, latency_ms: 20000, tps_e2e: 10 },
  ];
  const radar = buildCongestionRadar(radarSteps);
  assert.equal(radar.length, 3);
  assert.equal(radar.find((r) => r.hour === 10).level, 'normal');
  assert.equal(radar.find((r) => r.hour === 15).level, 'elevated');
  assert.equal(radar.find((r) => r.hour === 21).level, 'congested');
});

// ---------------------------------------------------------------------------
// 4. subagents.mjs & sessions.mjs SQLite read-only, /fork dedup & hierarchy tests
// ---------------------------------------------------------------------------

test('subagents: label sanitization and workspace basename extraction', () => {
  const dirty =
    '<system>Fix auth for user@example.com with Bearer secret_abc123 sk-1234567890abcdef AIzaSyDummyKey12345 https://host.test/api?token=xyz\u0007 and more text exceeding sixty four characters easily</system>';
  const cleaned = sanitizeLabel(dirty, 64);
  assert.ok(cleaned.length <= 64);
  assert.equal(cleaned.includes('<system>'), false);
  assert.equal(cleaned.includes('user@example.com'), false);
  assert.equal(cleaned.includes('Bearer'), false);
  assert.equal(cleaned.includes('sk-1234567890abcdef'), false);
  assert.equal(cleaned.includes('AIzaSyDummyKey12345'), false);
  assert.equal(cleaned.includes('?token=xyz'), false);
  assert.equal(sanitizeShortText(dirty, 64), cleaned);

  assert.equal(parseWorkspaceLabel('["file:///E%3A/DEV/my%20workspace"]'), 'my workspace');
  assert.equal(parseWorkspaceLabel('file:///C:/Users/Alice/antigravity/'), 'antigravity');
  assert.equal(parseWorkspaceLabel(''), '');
});

test('sessions: strictly read-only immutable open, zero WAL/SHM creation, /fork dedup, and lock skip', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-usage-s1-'));
  try {
    const parentSessionId = '11111111-1111-1111-1111-111111111111';
    const forkSessionId = '22222222-2222-2222-2222-222222222222';
    const dbPath = path.join(tmpDir, `${forkSessionId}.db`);

    const writer = new DatabaseSync(dbPath);
    writer.exec(`
      PRAGMA journal_mode = WAL;
      CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
      CREATE TABLE steps (
        idx INTEGER PRIMARY KEY,
        step_type INTEGER,
        status INTEGER,
        metadata BLOB,
        step_payload BLOB
      );
      CREATE TABLE parent_references (idx INTEGER PRIMARY KEY, data BLOB);
    `);

    const insGen = writer.prepare('INSERT INTO gen_metadata (idx, data) VALUES (?, ?)');
    const insStep = writer.prepare(
      'INSERT INTO steps (idx, step_type, status, metadata, step_payload) VALUES (?, ?, ?, ?, ?)',
    );
    const insRef = writer.prepare('INSERT INTO parent_references (idx, data) VALUES (?, ?)');

    // Gen 0: belongs to parent (will be skipped by /fork dedup)
    insGen.run(
      0,
      encodeGenMetadataProto({
        usageBytes: encodeStepUsageProto({
          freshInput: 5000,
          billedOutput: 1000,
          cacheRead: 10000,
          visibleOutput: 1000,
        }),
        ttftBytes: encodeDuration(1, 0),
        decodeBytes: encodeDuration(5, 0),
        baseModel: 'gemini-pro-orchestrator-neon',
      }),
    );

    // Gen 1: native step 1 (Gemini 4 Neon, cache_write + cache_read, non-Claude >= 4s decode)
    insGen.run(
      1,
      encodeGenMetadataProto({
        usageBytes: encodeStepUsageProto({
          freshInput: 1000,
          cacheWrite: 500,
          cacheRead: 8500,
          billedOutput: 600,
          thinking: 200,
          visibleOutput: 400,
        }),
        ttftBytes: encodeDuration(1, 0),
        decodeBytes: encodeDuration(5, 0),
        baseModel: 'gemini-pro-orchestrator-neon',
        tieredModel: 'gemini-pro-orchestrator',
      }),
    );

    // Gen 2: native step 2 (no base/tiered model -> carries forward gemini-4-neon; non-Claude <4s thinking downgrade)
    insGen.run(
      2,
      encodeGenMetadataProto({
        usageBytes: encodeStepUsageProto({
          freshInput: 2000,
          cacheRead: 10000,
          billedOutput: 300,
          thinking: 100,
          visibleOutput: 200,
        }),
        ttftBytes: encodeDuration(2, 0),
        decodeBytes: encodeDuration(2, 0),
      }),
    );

    // Forked step (sourceSession === parentSessionId !== forkSessionId) -> MUST be skipped
    insStep.run(
      0,
      15,
      3,
      encodeStepMetadataProto({
        tsMs: 1_760_000_000_000,
        hasGenRef: true,
        sourceSession: parentSessionId,
      }),
      encodeStepPayloadProto({ text: 'inherited response' }),
    );

    // Non-planner step (step_type = 14) -> ignored
    insStep.run(
      1,
      14,
      3,
      encodeStepMetadataProto({ tsMs: 1_760_000_005_000 }),
      encodeStepPayloadProto({ text: 'user prompt' }),
    );

    // Native step 1
    insStep.run(
      2,
      15,
      3,
      encodeStepMetadataProto({
        tsMs: 1_760_000_010_000,
        hasGenRef: true,
        genIdx: 1,
        sourceSession: forkSessionId,
      }),
      encodeStepPayloadProto({ text: 'answer 1', thinkingSummary: 'thought 1' }),
    );

    // Native step 2
    insStep.run(
      3,
      15,
      3,
      encodeStepMetadataProto({
        tsMs: 1_760_000_020_000,
        hasGenRef: true,
        genIdx: 2,
      }),
      encodeStepPayloadProto({ text: 'answer 2', thinkingSummary: 'thought 2' }),
    );

    insRef.run(0, fieldBytes(1, parentSessionId));
    writer.close();

    // Verify clean DB before read: zero -wal/-shm, snapshot hash & mtime
    assert.deepEqual(fs.readdirSync(tmpDir), [`${forkSessionId}.db`]);
    const hashBefore = sha256File(dbPath);
    const mtimeBefore = fs.statSync(dbPath).mtimeMs;

    const parsed = parseSessionDb(dbPath, forkSessionId);

    // Verify strictly read-only immutable behavior: no WAL/SHM created, zero disk mutation
    assert.deepEqual(fs.readdirSync(tmpDir), [`${forkSessionId}.db`]);
    assert.equal(sha256File(dbPath), hashBefore);
    assert.equal(fs.statSync(dbPath).mtimeMs, mtimeBefore);

    assert.equal(parsed.skipped_locked, false);
    assert.equal(parsed.is_fork_deduped, true);
    assert.equal(parsed.fork_skipped_steps, 1);
    assert.equal(parsed.steps.length, 2);
    assert.equal(parsed.model_id, 'gemini-4-neon');
    assert.equal(parsed.model_display, 'Gemini 4 Neon');
    assert.deepEqual(parsed.parent_references, [parentSessionId]);

    // Step 1 carried forward to Step 2
    assert.equal(parsed.steps[0].model_id, 'gemini-4-neon');
    assert.equal(parsed.steps[1].model_id, 'gemini-4-neon');
    assert.equal(parsed.steps[0].context_tokens, 10000);
    assert.equal(parsed.steps[0].delta_context, 10000);
    assert.equal(parsed.steps[1].context_tokens, 12000);
    assert.equal(parsed.steps[1].delta_context, 2000);

    // Step 1 full decode, Step 2 downgraded by < 4s thinking buffer
    assert.equal(parsed.steps[0].speed_regime_used, 'decode');
    assert.equal(parsed.steps[1].speed_regime_used, 'e2e');
    assert.equal(parsed.steps[1].filter_reason, 'short_thinking_buffer');

    const totals = parsed.summary_totals;
    assert.equal(totals.fresh_input_tokens, 3000);
    assert.equal(totals.cache_write_tokens, 500);
    assert.equal(totals.cache_read_tokens, 18500);
    assert.equal(totals.visible_output_tokens, 600);
    assert.equal(totals.thinking_tokens, 300);
    assert.equal(totals.total_tokens, 22900);
    assert.ok(Math.abs(totals.cache_hit_rate - (18500 / 22000) * 100) < 1e-6);
    assert.equal(totals.avg_ttft_ms, 1500);
    assert.equal(totals.current_context, 12000);
    assert.equal(totals.filtered_speed_samples, 1);
    assert.ok(totals.tps_e2e > 0);
    assert.ok(totals.tps_decode > 0);

    // Verify SQLITE_BUSY returns skipped_locked without blocking
    const lockedPath = path.join(tmpDir, 'locked.db');
    const lockHolder = new DatabaseSync(lockedPath);
    lockHolder.exec('CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, metadata BLOB);');
    lockHolder.exec('BEGIN EXCLUSIVE');
    lockHolder.prepare('INSERT INTO steps VALUES (1, 15, 3, NULL)').run();
    // Create a sibling -wal indicator so openReadOnlySqlite uses readOnly non-immutable path
    fs.writeFileSync(`${lockedPath}-wal`, '');
    const lockedRes = parseSessionDb(lockedPath, 'locked-session');
    assert.equal(lockedRes.skipped_locked, true);
    assert.equal(lockedRes.session_id, 'locked-session');
    lockHolder.exec('ROLLBACK');
    lockHolder.close();
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('subagents: conversation_summaries + parent_references hierarchy without double-counting or cycles', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-subagents-s1-'));
  try {
    const summariesPath = path.join(tmpDir, 'conversation_summaries.db');
    const db = new DatabaseSync(summariesPath);
    db.exec(`
      CREATE TABLE conversation_summaries (
        conversation_id TEXT PRIMARY KEY,
        title TEXT,
        workspace_uris TEXT,
        agent_name TEXT,
        parent_conversation_id TEXT,
        nesting_depth INTEGER,
        step_count INTEGER,
        last_modified_time TEXT
      );
      CREATE TABLE conversation_parents (
        conversation_id TEXT PRIMARY KEY,
        parent_id TEXT
      );
    `);

    const insSum = db.prepare(
      'INSERT INTO conversation_summaries VALUES (?, ?, ?, ?, ?, ?, ?, ?)',
    );
    const insPar = db.prepare('INSERT INTO conversation_parents VALUES (?, ?)');

    const rootId = 'aaaaaaaa-0000-0000-0000-000000000001';
    const child1Id = 'aaaaaaaa-0000-0000-0000-000000000002';
    const child2Id = 'aaaaaaaa-0000-0000-0000-000000000003';
    const child3Id = 'aaaaaaaa-0000-0000-0000-000000000004';
    const cycleA = 'bbbbbbbb-0000-0000-0000-000000000001';
    const cycleB = 'bbbbbbbb-0000-0000-0000-000000000002';

    insSum.run(
      rootId,
      'Main Orchestrator Task for admin@corp.test',
      '["file:///E%3A/DEV/antigravity"]',
      'orchestrator',
      '',
      0,
      10,
      '2026-12-20T12:00:00Z',
    );
    insSum.run(
      child1Id,
      'Subagent 1',
      '["file:///E%3A/DEV/antigravity"]',
      'code_explorer',
      rootId,
      1,
      4,
      '1766232000000',
    );
    insSum.run(
      child2Id,
      'Subagent 2 via parents table',
      '',
      'test_runner',
      '',
      1,
      3,
      '2026-12-20T12:05:00Z',
    );
    insPar.run(child2Id, rootId);
    // Cycle A <-> B
    insPar.run(cycleA, cycleB);
    insPar.run(cycleB, cycleA);
    db.close();

    // Ensure strictly read-only open leaves no WAL/SHM
    const hashBefore = sha256File(summariesPath);
    const summariesMap = loadConversationSummaries(summariesPath);
    assert.equal(sha256File(summariesPath), hashBefore);
    assert.deepEqual(fs.readdirSync(tmpDir), ['conversation_summaries.db']);

    assert.equal(summariesMap.get(rootId).workspace, 'antigravity');
    assert.equal(summariesMap.get(rootId).title.includes('admin@corp.test'), false);
    assert.equal(summariesMap.get(child1Id).parent_session_id, rootId);
    assert.equal(summariesMap.get(child2Id).parent_session_id, rootId);
    assert.ok(summariesMap.get(rootId).last_modified_ms > 0);
    assert.equal(summariesMap.get(child1Id).last_modified_ms, 1766232000000);

    const sessionsList = [
      { session_id: rootId, model_display: 'Gemini 4 Carbon', total_tokens: 50_000, turns_count: 5 },
      { session_id: child1Id, model_display: 'Gemini 4 Hydrogen', total_tokens: 12_000, turns_count: 4 },
      { session_id: child2Id, model_display: 'Claude Sonnet 4.5', total_tokens: 8_000, turns_count: 3 },
      { session_id: child3Id, model_display: 'Gemini 4 Neon', total_tokens: 6_000, turns_count: 2 },
      { session_id: cycleA, model_display: 'Antigravity', total_tokens: 1_000, turns_count: 1 },
      { session_id: cycleB, model_display: 'Antigravity', total_tokens: 2_000, turns_count: 1 },
    ];

    // child3 linked via parent_references UUID
    const parentRefMap = new Map([
      [child3Id, [rootId]],
      [rootId, [rootId]], // self-reference ignored
    ]);

    const { parentByChild, childrenByParent } = buildSubagentHierarchy(
      sessionsList,
      summariesMap,
      parentRefMap,
    );

    assert.equal(parentByChild.get(child1Id), rootId);
    assert.equal(parentByChild.get(child2Id), rootId);
    assert.equal(parentByChild.get(child3Id), rootId);
    assert.equal(parentByChild.has(rootId), false);

    // Cycle broken: cycleA and cycleB cannot BOTH point to each other
    assert.equal(
      parentByChild.get(cycleA) === cycleB && parentByChild.get(cycleB) === cycleA,
      false,
    );

    const rootChildren = childrenByParent.get(rootId);
    assert.equal(rootChildren.length, 3);
    assert.deepEqual(
      rootChildren.map((c) => c.session_id).sort(),
      [child1Id, child2Id, child3Id].sort(),
    );
    assert.equal(rootChildren.find((c) => c.session_id === child1Id).role, 'code_explorer');

    // Verify parent session's own total_tokens was NOT mutated or double-counted
    assert.equal(sessionsList[0].total_tokens, 50_000);

    // openReadOnlySqlite returns null for nonexistent file without creating it
    const missingPath = path.join(tmpDir, 'does-not-exist.db');
    assert.equal(openReadOnlySqlite(missingPath), null);
    assert.equal(fs.existsSync(missingPath), false);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('sessions: fallback to steps.metadata f9 without gen_metadata or step_payload yields null TTFT/TPS and default model', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-fallback-s1-'));
  try {
    const sid = '33333333-3333-3333-3333-333333333333';
    const dbPath = path.join(tmpDir, `${sid}.db`);
    const writer = new DatabaseSync(dbPath);
    writer.exec(`
      CREATE TABLE steps (
        idx INTEGER PRIMARY KEY,
        step_type INTEGER,
        status INTEGER,
        metadata BLOB
      );
    `);

    const insStep = writer.prepare(
      'INSERT INTO steps (idx, step_type, status, metadata) VALUES (?, ?, ?, ?)',
    );
    insStep.run(
      0,
      15,
      3,
      encodeStepMetadataProto({
        tsMs: 1_760_100_000_000,
        usageBytes: encodeStepUsageProto({
          freshInput: 400,
          billedOutput: 250,
          thinking: 50,
        }),
      }),
    );
    writer.close();

    const parsed = parseSessionDb(dbPath, sid);
    assert.equal(parsed.skipped_locked, false);
    assert.equal(parsed.model_id, 'antigravity');
    assert.equal(parsed.model_display, 'Antigravity');
    assert.equal(parsed.steps.length, 1);
    assert.equal(parsed.steps[0].visible_output, 200);
    assert.equal(parsed.steps[0].thinking, 50);
    assert.equal(parsed.steps[0].has_tag10, false);
    assert.equal(parsed.summary_totals.avg_ttft_ms, null);
    assert.equal(parsed.summary_totals.ttft_p50_ms, null);
    assert.equal(parsed.summary_totals.ttft_p95_ms, null);
    assert.equal(parsed.summary_totals.latency_p50_ms, null);
    assert.equal(parsed.summary_totals.tps_e2e, null);
    assert.equal(parsed.summary_totals.tps_decode, null);
    assert.equal(parsed.summary_totals.total_tokens, 650);
    assert.equal(parsed.summary_totals.cache_hit_rate, 0);

    // Also verify options-object 2nd-arg overload for S4b integration
    const parsedViaOpts = parseSessionDb(dbPath, { sessionId: sid });
    assert.equal(parsedViaOpts.session_id, sid);
    assert.equal(parsedViaOpts.summary_totals.total_tokens, 650);
    assert.deepEqual(parsedViaOpts.parent_ref_uuids, []);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('subagents: breaks 3-node cycles cleanly and supports inline parent_ref_uuids', () => {
  const sessionsList = [
    { session_id: 'c1', total_tokens: 100, turns_count: 1 },
    { session_id: 'c2', total_tokens: 200, turns_count: 1 },
    { session_id: 'c3', total_tokens: 300, turns_count: 1 },
    { session_id: 'p1', total_tokens: 500, turns_count: 2 },
    { session_id: 'ch1', parent_ref_uuids: ['p1'], agent_name: 'worker', total_tokens: 50, turns_count: 1 },
  ];
  const summariesMap = new Map([
    ['c1', { session_id: 'c1', parent_session_id: 'c2' }],
    ['c2', { session_id: 'c2', parent_session_id: 'c3' }],
    ['c3', { session_id: 'c3', parent_session_id: 'c1' }],
  ]);

  const { parentByChild, childrenByParent } = buildSubagentHierarchy(sessionsList, summariesMap);
  assert.equal(parentByChild.get('ch1'), 'p1');
  assert.equal(childrenByParent.get('p1').length, 1);
  assert.equal(childrenByParent.get('p1')[0].role, 'worker');
  // Every remaining cycle node must reach a root in <= 3 hops (acyclic)
  for (const node of ['c1', 'c2', 'c3']) {
    const seen = new Set();
    let cur = node;
    while (parentByChild.has(cur)) {
      assert.equal(seen.has(cur), false, `Cycle detected at ${cur}`);
      seen.add(cur);
      cur = parentByChild.get(cur);
    }
  }
});

test('subagents: loadConversationSummaries reads v1.1 lifecycle columns and conversations_fts archived/project metadata', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-subagents-v11-'));
  try {
    const summariesPath = path.join(tmpDir, 'conversation_summaries.db');
    const db = new DatabaseSync(summariesPath);
    db.exec(`
      CREATE TABLE conversation_summaries (
        conversation_id TEXT PRIMARY KEY,
        title TEXT,
        workspace_uris TEXT,
        agent_name TEXT,
        parent_conversation_id TEXT,
        nesting_depth INTEGER,
        step_count INTEGER,
        last_modified_time INTEGER,
        project_id TEXT,
        status TEXT,
        killed INTEGER,
        not_fully_idle INTEGER
      );
      CREATE TABLE conversations_fts (
        conversation_id TEXT,
        archived INTEGER,
        project TEXT,
        workspace TEXT
      );
    `);

    const insSum = db.prepare('INSERT INTO conversation_summaries VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)');
    const insFts = db.prepare('INSERT INTO conversations_fts VALUES (?, ?, ?, ?)');

    const s1 = 'cccc0000-0000-4000-8000-000000000001';
    const s2 = 'cccc0000-0000-4000-8000-000000000002';
    const s3 = 'cccc0000-0000-4000-8000-000000000003';
    insSum.run(s1, 'Active', '["file:///E:/work/one"]', '', '', 0, 2, 1766232000000, 'proj-1111-aaaa', 'RUNNING', 0, 1);
    insSum.run(s2, 'Killed', '', '', '', 0, 1, 1766232001000, 'proj-2222-bbbb', 'IDLE', 1, 0);
    insSum.run(s3, 'Archived', '["file:///E:/work/three"]', '', '', 0, 3, 1766232002000, 'proj-3333-cccc', 'IDLE', 0, 0);
    insFts.run(s1, 0, 'Proj One <tag>', 'one');
    insFts.run(s3, 1, '', 'three');
    insFts.run(s3, 0, '', 'three'); // MAX(archived) must still be 1
    db.close();

    const map = loadConversationSummaries(summariesPath);
    assert.equal(map.get(s1).project_id, 'proj-1111-aaaa');
    assert.equal(map.get(s1).project_label, 'Proj One');
    assert.equal(map.get(s1).status, 'RUNNING');
    assert.equal(map.get(s1).killed, false);
    assert.equal(map.get(s1).not_fully_idle, true);
    assert.equal(map.get(s1).archived, false);

    assert.equal(map.get(s2).project_id, 'proj-2222-bbbb');
    assert.equal(map.get(s2).project_label, 'proj-222');
    assert.equal(map.get(s2).killed, true);
    assert.equal(map.get(s2).archived, false);

    assert.equal(map.get(s3).project_label, 'three');
    assert.equal(map.get(s3).archived, true);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('models: spaced and parenthesized Gemini 4 names resolve 512k/1M limits without altering other families', () => {
  for (const name of [
    'gemini neon (xhigh)',
    'gemini carbon (medium)',
    'gemini helium (medium)',
    'Gemini Neon (High)',
    'Gemini 4 Carbon (High)',
    'gemini-4-pro',
  ]) {
    assert.deepEqual(
      inferModelLimits(name, 0),
      {
        effective_limit: 512_000,
        auto_compact_limit: 512_000,
        model_window_limit: 1_000_000,
        limit_source: 'default',
      },
      `Unexpected limits for "${name}"`,
    );
  }

  assert.deepEqual(inferModelLimits('gemini-2.5-pro', 0), {
    effective_limit: 1_000_000,
    auto_compact_limit: 1_000_000,
    model_window_limit: 1_000_000,
    limit_source: 'default',
  });
  assert.deepEqual(inferModelLimits('claude-sonnet-4-5', 0), {
    effective_limit: 200_000,
    auto_compact_limit: 200_000,
    model_window_limit: 200_000,
    limit_source: 'default',
  });
});

test('sessions: includes post-compact status = 5 steps while excluding status = 2/6/7 and enforcing /fork dedup and usage filtering', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-compact-s1-'));
  try {
    const parentSessionId = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
    const sid = 'bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb';
    const dbPath = path.join(tmpDir, `${sid}.db`);
    const writer = new DatabaseSync(dbPath);
    writer.exec(`
      CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
      CREATE TABLE steps (
        idx INTEGER PRIMARY KEY,
        step_type INTEGER,
        status INTEGER,
        metadata BLOB,
        step_payload BLOB
      );
    `);

    const insGen = writer.prepare('INSERT INTO gen_metadata (idx, data) VALUES (?, ?)');
    const insStep = writer.prepare(
      'INSERT INTO steps (idx, step_type, status, metadata, step_payload) VALUES (?, ?, ?, ?, ?)',
    );

    const makeGen = (freshInput, cacheRead, visibleOutput) => encodeGenMetadataProto({
      usageBytes: encodeStepUsageProto({
        freshInput,
        cacheRead,
        billedOutput: visibleOutput,
        visibleOutput,
      }),
      ttftBytes: encodeDuration(1, 0),
      decodeBytes: encodeDuration(5, 0),
      baseModel: 'gemini-4-neon',
      tieredModel: 'gemini-4-neon',
    });

    // idx 0: status=5, forked from parent -> MUST be excluded by /fork dedup
    insGen.run(0, makeGen(9000, 1000, 100));
    insStep.run(
      0,
      15,
      5,
      encodeStepMetadataProto({ tsMs: 1_760_200_000_000, hasGenRef: true, genIdx: 0, sourceSession: parentSessionId }),
      encodeStepPayloadProto({ text: 'forked compacted' }),
    );

    // idx 1: status=5, missing usage -> MUST be excluded
    insStep.run(
      1,
      15,
      5,
      encodeStepMetadataProto({ tsMs: 1_760_200_005_000 }),
      encodeStepPayloadProto({ text: 'no usage compacted' }),
    );

    // idx 2: status=5, valid native post-compact historical step -> MUST be included
    insGen.run(2, makeGen(2000, 8000, 400));
    insStep.run(
      2,
      15,
      5,
      encodeStepMetadataProto({ tsMs: 1_760_200_010_000, hasGenRef: true, genIdx: 2, sourceSession: sid }),
      encodeStepPayloadProto({ text: 'compacted history step' }),
    );

    // idx 3: status=2 (running/pending) -> MUST be excluded
    insGen.run(3, makeGen(3000, 0, 100));
    insStep.run(
      3,
      15,
      2,
      encodeStepMetadataProto({ tsMs: 1_760_200_015_000, hasGenRef: true, genIdx: 3 }),
      encodeStepPayloadProto({ text: 'pending' }),
    );

    // idx 4: status=6 (error/canceled) -> MUST be excluded
    insGen.run(4, makeGen(4000, 0, 100));
    insStep.run(
      4,
      15,
      6,
      encodeStepMetadataProto({ tsMs: 1_760_200_020_000, hasGenRef: true, genIdx: 4 }),
      encodeStepPayloadProto({ text: 'status 6' }),
    );

    // idx 5: status=7 (aborted/other) -> MUST be excluded
    insGen.run(5, makeGen(5000, 0, 100));
    insStep.run(
      5,
      15,
      7,
      encodeStepMetadataProto({ tsMs: 1_760_200_025_000, hasGenRef: true, genIdx: 5 }),
      encodeStepPayloadProto({ text: 'status 7' }),
    );

    // idx 6: status=3 (DONE) -> MUST be included
    insGen.run(6, makeGen(1000, 11000, 500));
    insStep.run(
      6,
      15,
      3,
      encodeStepMetadataProto({ tsMs: 1_760_200_030_000, hasGenRef: true, genIdx: 6 }),
      encodeStepPayloadProto({ text: 'done step' }),
    );

    writer.close();

    const parsed = parseSessionDb(dbPath, sid);
    assert.equal(parsed.skipped_locked, false);
    assert.equal(parsed.is_fork_deduped, true);
    assert.equal(parsed.fork_skipped_steps, 1);
    assert.deepEqual(parsed.steps.map((s) => s.step_index), [2, 6]);
    assert.equal(parsed.steps[0].context_tokens, 10_000);
    assert.equal(parsed.steps[1].context_tokens, 12_000);
    assert.equal(parsed.steps[1].delta_context, 2_000);
    assert.equal(parsed.summary_totals.requests_count, 2);
    assert.equal(parsed.summary_totals.fresh_input_tokens, 3_000);
    assert.equal(parsed.summary_totals.cache_read_tokens, 19_000);
    assert.equal(parsed.summary_totals.visible_output_tokens, 900);
    assert.equal(parsed.summary_totals.total_tokens, 22_900);
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('models v1.5: extractModelEffort, normalizeModelKey, resolveAntigravityModelId, formatModelName, and detectOrchestratorRole', () => {
  // Effort extraction: parenthesized, separator, and Extra High -> xhigh
  assert.equal(extractModelEffort('Gemini 4 Neon (XHigh)'), 'xhigh');
  assert.equal(extractModelEffort('Gemini 4 Neon (Extra High)'), 'xhigh');
  assert.equal(extractModelEffort('Gemini 4 Neon (Extra-High)'), 'xhigh');
  assert.equal(extractModelEffort('Gemini 4 Neon (Extra_High)'), 'xhigh');
  assert.equal(extractModelEffort('Gemini 4 Neon (High)'), 'high');
  assert.equal(extractModelEffort('Gemini 4 Neon (Medium)'), 'medium');
  assert.equal(extractModelEffort('Gemini 4 Neon (Low)'), 'low');
  assert.equal(extractModelEffort('Gemini 4 Neon (XLow)'), 'xlow');
  assert.equal(extractModelEffort('Gemini 4 Neon (Minimal)'), 'minimal');
  assert.equal(extractModelEffort('Gemini 4 Neon (Max)'), 'max');
  assert.equal(extractModelEffort('gemini-4-neon-xhigh'), 'xhigh');
  assert.equal(extractModelEffort('gemini-4-neon-extra-high'), 'xhigh');
  assert.equal(extractModelEffort('gemini-4-neon_extra_high'), 'xhigh');
  assert.equal(extractModelEffort('Gemini 4 Neon Extra High'), 'xhigh');
  assert.equal(extractModelEffort('gemini-4-neon-s-high'), 'high');
  assert.equal(extractModelEffort('gemini-4-neon-medium'), 'medium');
  assert.equal(extractModelEffort('gemini-4-neon-low'), 'low');
  assert.equal(extractModelEffort('gemini-4-neon-xlow'), 'xlow');
  assert.equal(extractModelEffort('gemini-4-neon-minimal'), 'minimal');
  assert.equal(extractModelEffort('gemini-4-neon-max'), 'max');
  assert.equal(extractModelEffort('Gemini Argon'), '');
  assert.equal(extractModelEffort('gemini-4-neon-s'), '');

  // Empty & placeholder handling
  assert.equal(normalizeModelKey(''), '');
  assert.equal(normalizeModelKey('models/model_placeholder_m37'), 'model_placeholder_m37');
  assert.equal(normalizeModelKey('MODEL_PLACEHOLDER_M37'), 'model_placeholder_m37');
  assert.equal(resolveAntigravityModelId('models/model_placeholder_m37', ''), 'model_placeholder_m37');
  assert.equal(resolveAntigravityModelId('model_placeholder_m37', ''), 'model_placeholder_m37');

  // Contract v1.5 §12.2 normalization matrix
  for (const [raw, expected] of [
    ['Gemini 4 Neon (High)', 'gemini-4-neon'],
    ['Gemini Neon (XHigh)', 'gemini-4-neon'],
    ['gemini-4-neon-s', 'gemini-4-neon'],
    ['gemini-4-neon-s-high', 'gemini-4-neon'],
    ['gemini-pro-orchestrator-neon', 'gemini-4-neon'],
    ['orchestrator-neon', 'gemini-4-neon'],
    ['Gemini Carbon (High)', 'gemini-4-carbon'],
    ['Gemini 4 Carbon (Medium)', 'gemini-4-carbon'],
    ['gemini-pro-orchestrator', 'gemini-4-carbon'],
    ['orchestrator-carbon', 'gemini-4-carbon'],
    ['Gemini Helium (XHigh)', 'gemini-4-helium'],
    ['Gemini 4 Helium', 'gemini-4-helium'],
    ['Gemini 4 Hydrogen (XHigh)', 'gemini-4-hydrogen'],
    ['Gemini Hydrogen (High)', 'gemini-4-hydrogen'],
    ['gemini-4-hydrogen-tiered-abc', 'gemini-4-hydrogen'],
    ['gemini-flash-worker-agy', 'gemini-4-hydrogen'],
    ['Gemini Argon', 'gemini-4-argon'],
    ['Gemini 4 Argon', 'gemini-4-argon'],
    ['gemini-pro-orchestrator-argon', 'gemini-4-argon'],
    ['orchestrator-argon', 'gemini-4-argon'],
    ['Claude Opus 5.5 (High)', 'claude-opus-5-5'],
    ['claude-opus-5-5-high', 'claude-opus-5-5'],
  ]) {
    assert.equal(normalizeModelKey(raw), expected, `normalizeModelKey(${raw})`);
    assert.equal(resolveAntigravityModelId(raw, ''), expected, `resolveAntigravityModelId(${raw})`);
  }

  // formatModelName Title Case & version dot merge
  assert.equal(formatModelName('Gemini 4 neon (high)'), 'Gemini 4 Neon');
  assert.equal(formatModelName('gemini-4-neon-s-high'), 'Gemini 4 Neon');
  assert.equal(formatModelName('gemini-pro-orchestrator'), 'Gemini 4 Carbon');
  assert.equal(formatModelName('Claude Opus 5.5 (High)'), 'Claude Opus 5.5');
  assert.equal(formatModelName('claude-opus-5-5-20261201'), 'Claude Opus 5.5');
  assert.equal(formatModelName('gpt-4o'), 'GPT 4o');
  assert.equal(formatModelName('antigravity'), 'Antigravity');

  // detectOrchestratorRole priority: executor > planner > kv > ''
  assert.equal(detectOrchestratorRole('gemini-pro-orchestrator-neon', 'gemini-flash-worker-agy'), 'executor');
  assert.equal(detectOrchestratorRole('gemini-4-hydrogen-worker-v2', ''), 'executor');
  assert.equal(detectOrchestratorRole('gemini-pro-orchestrator-neon', 'gemini-4-neon'), 'planner');
  assert.equal(detectOrchestratorRole('orchestrator-carbon', ''), 'planner');
  assert.equal(detectOrchestratorRole('gemini-4-neon', '', { orchestrator_role: 'planner' }), 'planner');
  assert.equal(detectOrchestratorRole('gemini-4-neon', '', { agent_role: 'orchestrator' }), 'planner');
  assert.equal(detectOrchestratorRole('gemini-4-neon', '', { role: 'worker' }), 'executor');
  assert.equal(detectOrchestratorRole('gemini-4-neon', '', { role: 'executor' }), 'executor');
  assert.equal(detectOrchestratorRole('networker-model', '', {}), '');
  assert.equal(detectOrchestratorRole('gemini-4-neon', '', null), '');
});

test('sessions v1.5: parseSessionDb emits raw_model_id, model_effort, and orchestrator_role', () => {
  const tmpDir = fs.mkdtempSync(path.join(os.tmpdir(), 'ag-v15-s1-'));
  try {
    const sid = 'dddddddd-dddd-4ddd-8ddd-dddddddddddd';
    const dbPath = path.join(tmpDir, `${sid}.db`);
    const writer = new DatabaseSync(dbPath);
    writer.exec(`
      CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB);
      CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER, status INTEGER, metadata BLOB);
    `);
    const insGen = writer.prepare('INSERT INTO gen_metadata (idx, data) VALUES (?, ?)');
    const insStep = writer.prepare('INSERT INTO steps (idx, step_type, status, metadata) VALUES (?, ?, ?, ?)');

    const usageBytes = encodeStepUsageProto({
      freshInput: 2000,
      cacheRead: 4000,
      billedOutput: 300,
      visibleOutput: 300,
    });

    // Step 0: Planner with parenthesized (High)
    insGen.run(0, encodeGenMetadataProto({
      usageBytes,
      ttftBytes: encodeDuration(1, 0),
      decodeBytes: encodeDuration(5, 0),
      baseModel: 'gemini-pro-orchestrator-neon',
      tieredModel: 'Gemini 4 Neon (High)',
    }));
    insStep.run(0, 15, 3, encodeStepMetadataProto({ tsMs: 1_760_300_000_000, hasGenRef: true, genIdx: 0 }));

    // Step 1: Executor worker with (Extra High) -> xhigh
    insGen.run(1, encodeGenMetadataProto({
      usageBytes,
      ttftBytes: encodeDuration(1, 0),
      decodeBytes: encodeDuration(5, 0),
      baseModel: 'gemini-flash-worker-agy',
      tieredModel: 'Gemini 4 Hydrogen (Extra High)',
    }));
    insStep.run(1, 15, 3, encodeStepMetadataProto({ tsMs: 1_760_300_010_000, hasGenRef: true, genIdx: 1 }));

    // Step 2: Role via KV metadata, effort via baseModel fallback
    insGen.run(2, encodeGenMetadataProto({
      usageBytes,
      ttftBytes: encodeDuration(1, 0),
      decodeBytes: encodeDuration(5, 0),
      baseModel: 'gemini-4-neon-s-high',
      tieredModel: 'unknown',
      kv: { agent_role: 'orchestrator' },
    }));
    insStep.run(2, 15, 3, encodeStepMetadataProto({ tsMs: 1_760_300_020_000, hasGenRef: true, genIdx: 2 }));

    writer.close();

    const parsed = parseSessionDb(dbPath, sid);
    assert.equal(parsed.steps.length, 3);

    assert.equal(parsed.steps[0].model_id, 'gemini-4-neon');
    assert.equal(parsed.steps[0].model_display, 'Gemini 4 Neon');
    assert.equal(parsed.steps[0].raw_model_id, 'Gemini 4 Neon (High)');
    assert.equal(parsed.steps[0].model_effort, 'high');
    assert.equal(parsed.steps[0].orchestrator_role, 'planner');

    assert.equal(parsed.steps[1].model_id, 'gemini-4-hydrogen');
    assert.equal(parsed.steps[1].model_display, 'Gemini 4 Hydrogen');
    assert.equal(parsed.steps[1].raw_model_id, 'Gemini 4 Hydrogen (Extra High)');
    assert.equal(parsed.steps[1].model_effort, 'xhigh');
    assert.equal(parsed.steps[1].orchestrator_role, 'executor');

    assert.equal(parsed.steps[2].model_id, 'gemini-4-neon');
    assert.equal(parsed.steps[2].raw_model_id, 'gemini-4-neon-s-high');
    assert.equal(parsed.steps[2].model_effort, 'high');
    assert.equal(parsed.steps[2].orchestrator_role, 'planner');
  } finally {
    fs.rmSync(tmpDir, { recursive: true, force: true });
  }
});

test('v1.6 classifyQuotaBucket matches Rust quota pool split rules', () => {
  for (const g of [
    'gemini-4-neon',
    'Gemini Carbon (High)',
    'gemini-4-helium',
    'gemini-4-hydrogen',
    'gemini-4-argon',
    'gemini-flash-worker-agy',
    'models/gemini-2.5-pro',
  ]) {
    assert.equal(classifyQuotaBucket(g), 'gemini', `expected gemini for ${g}`);
  }
  for (const p of ['claude-opus-5-5', 'claude-sonnet-4-5', 'gpt-5', 'haiku-4']) {
    assert.equal(classifyQuotaBucket(p), '3p', `expected 3p for ${p}`);
  }
});

