/**
 * Protobuf binary decoder for Antigravity SQLite conversation records.
 *
 * Adapted from VibeBar v0.1.18 (MIT License, Copyright (c) 2026 VibeBar Contributors).
 */

export const MAX_SANITY_TOKENS = 1_000_000_000;
const MAX_SANITY_TOKENS_BIGINT = BigInt(MAX_SANITY_TOKENS);

const MAX_PROTO_FIELD_NUM = 536_870_911n; // 2^29 - 1
const MAX_DURATION_MS = 3_600_000;
const MIN_PLAUSIBLE_LATENCY_MS = 100;
const MAX_NANOS_BIGINT = 999_999_999n;
const MAX_TIMESTAMP_SECS_BIGINT = 8_640_000_000_000n;
const SIGN_BIT_64 = 1n << 63n;
const MOD_64 = 1n << 64n;

const utf8Decoder = new TextDecoder('utf-8', { fatal: false });
const UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/**
 * Normalize binary inputs (Uint8Array, Buffer, ArrayBuffer) to Uint8Array.
 * @param {unknown} buf
 * @returns {Uint8Array | null}
 */
function toBytes(buf) {
  if (buf instanceof Uint8Array) return buf;
  if (buf instanceof ArrayBuffer) return new Uint8Array(buf);
  if (ArrayBuffer.isView(buf)) {
    return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
  }
  return null;
}

/**
 * Reinterpret an unsigned 64-bit BigInt as a signed 64-bit BigInt.
 * @param {bigint} value
 * @returns {bigint}
 */
function toSigned64(value) {
  return value >= SIGN_BIT_64 ? value - MOD_64 : value;
}

/**
 * Filter sentinel token counts (> 1_000_000_000, including u64::MAX).
 * @param {bigint} value
 * @returns {number | null}
 */
function sanityToken(value) {
  if (value > MAX_SANITY_TOKENS_BIGINT) return null;
  return Number(value);
}

/**
 * Check whether a Uint8Array contains any non-ASCII-whitespace byte.
 * @param {Uint8Array} bytes
 * @returns {boolean}
 */
function hasNonAsciiWhitespace(bytes) {
  for (let i = 0; i < bytes.length; i++) {
    const b = bytes[i];
    if (b !== 0x20 && b !== 0x09 && b !== 0x0a && b !== 0x0d && b !== 0x0b && b !== 0x0c) {
      return true;
    }
  }
  return false;
}

/**
 * Decode an unsigned 64-bit base-128 varint using BigInt.
 * Rejects > 10 bytes and u64 overflow (`count === 9 && byte > 1`).
 *
 * @param {Uint8Array | ArrayBuffer} buf
 * @param {number} [offset=0]
 * @returns {{ value: bigint, nextOffset: number } | null}
 */
export function decodeVarint(buf, offset = 0) {
  const bytes = toBytes(buf);
  if (!bytes || !Number.isInteger(offset) || offset < 0 || offset >= bytes.length) {
    return null;
  }

  let value = 0n;
  let shift = 0n;
  let count = 0;
  let pos = offset;

  while (pos < bytes.length) {
    if (count >= 10) return null;
    const byte = bytes[pos++];
    if (count === 9 && byte > 1) return null;
    value |= BigInt(byte & 0x7f) << shift;
    count++;
    if ((byte & 0x80) === 0) {
      return { value, nextOffset: pos };
    }
    shift += 7n;
  }

  return null;
}

/**
 * Parse top-level protobuf wire fields.
 * Supports wireType 0 (varint), 2 (length-delimited bytes), 1 (skip 8B), 5 (skip 4B).
 * Returns null on truncated input, fieldNum === 0, or unsupported wire types.
 *
 * @param {Uint8Array | ArrayBuffer} buf
 * @returns {Array<{ fieldNum: number, wireType: number, varint?: bigint, bytes?: Uint8Array }> | null}
 */
export function parseProtoFields(buf) {
  const bytes = toBytes(buf);
  if (!bytes) return null;

  const fields = [];
  let offset = 0;

  while (offset < bytes.length) {
    const tagRes = decodeVarint(bytes, offset);
    if (!tagRes) return null;
    offset = tagRes.nextOffset;

    const wireType = Number(tagRes.value & 7n);
    const fieldNumBig = tagRes.value >> 3n;
    if (fieldNumBig === 0n || fieldNumBig > MAX_PROTO_FIELD_NUM) {
      return null;
    }
    const fieldNum = Number(fieldNumBig);

    if (wireType === 0) {
      const valRes = decodeVarint(bytes, offset);
      if (!valRes) return null;
      offset = valRes.nextOffset;
      fields.push({ fieldNum, wireType: 0, varint: valRes.value });
    } else if (wireType === 2) {
      const lenRes = decodeVarint(bytes, offset);
      if (!lenRes) return null;
      offset = lenRes.nextOffset;
      const remaining = BigInt(bytes.length - offset);
      if (lenRes.value > remaining) return null;
      const len = Number(lenRes.value);
      const slice = bytes.subarray(offset, offset + len);
      offset += len;
      fields.push({ fieldNum, wireType: 2, bytes: slice });
    } else if (wireType === 1) {
      if (offset + 8 > bytes.length) return null;
      offset += 8;
    } else if (wireType === 5) {
      if (offset + 4 > bytes.length) return null;
      offset += 4;
    } else {
      return null;
    }
  }

  return fields;
}

/**
 * Decode protobuf Duration { secs: f1 (default 0), nanos: f2 (default 0) } into ms.
 * Rejects negative values, nanos >= 1_000_000_000, or total ms > 3_600_000.
 *
 * @param {Uint8Array | ArrayBuffer} buf
 * @returns {number | null}
 */
export function decodeDurationMs(buf) {
  const fields = parseProtoFields(buf);
  if (!fields) return null;

  let secs = 0n;
  let nanos = 0n;

  for (const f of fields) {
    if (f.fieldNum === 1) {
      if (f.wireType !== 0) return null;
      secs = toSigned64(f.varint);
    } else if (f.fieldNum === 2) {
      if (f.wireType !== 0) return null;
      nanos = toSigned64(f.varint);
    }
  }

  if (secs < 0n || nanos < 0n || nanos >= 1_000_000_000n) {
    return null;
  }
  if (secs > 3_600n) {
    return null;
  }

  const ms = Number(secs) * 1000 + Math.floor(Number(nanos) / 1_000_000);
  if (ms < 0 || ms > MAX_DURATION_MS) {
    return null;
  }
  return ms;
}

/**
 * Decode protobuf Timestamp { secs: f1 (> 0 required), nanos: f2 (clamped <= 999_999_999) } into epoch ms.
 *
 * @param {Uint8Array | ArrayBuffer} buf
 * @returns {number | null}
 */
export function decodeTimestampMs(buf) {
  const fields = parseProtoFields(buf);
  if (!fields) return null;

  let secs = 0n;
  let nanos = 0n;

  for (const f of fields) {
    if (f.fieldNum === 1) {
      if (f.wireType !== 0) return null;
      secs = toSigned64(f.varint);
    } else if (f.fieldNum === 2) {
      if (f.wireType !== 0) return null;
      nanos = toSigned64(f.varint);
    }
  }

  if (secs <= 0n || secs > MAX_TIMESTAMP_SECS_BIGINT) {
    return null;
  }

  if (nanos < 0n) nanos = 0n;
  if (nanos > MAX_NANOS_BIGINT) nanos = MAX_NANOS_BIGINT;

  return Number(secs) * 1000 + Math.floor(Number(nanos) / 1_000_000);
}

/**
 * Decode StepUsage protobuf (`f1.f4` in gen_metadata or `f9` in steps.metadata).
 *
 * Tags:
 *  - 1: modelEnum (NOT tokens)
 *  - 2: freshInput
 *  - 3: billedOutput
 *  - 4: cacheWrite (optional)
 *  - 5: cacheRead (optional)
 *  - 9: thinking (optional)
 *  - 10: visibleOutput (optional; falls back to billedOutput - min(thinking, billedOutput))
 *
 * @param {Uint8Array | ArrayBuffer} buf
 */
export function decodeStepUsage(buf) {
  const fields = parseProtoFields(buf);
  if (!fields || fields.length === 0) return null;

  let modelEnum = null;
  let rawFreshInput = null;
  let rawBilledOutput = null;
  let rawCacheWrite = null;
  let rawCacheRead = null;
  let rawThinking = null;
  let rawVisibleOutput = null;

  for (const f of fields) {
    if (f.wireType !== 0) continue;
    switch (f.fieldNum) {
      case 1:
        modelEnum = f.varint <= 0xffffffffn ? Number(f.varint) : null;
        break;
      case 2:
        rawFreshInput = sanityToken(f.varint);
        break;
      case 3:
        rawBilledOutput = sanityToken(f.varint);
        break;
      case 4:
        rawCacheWrite = sanityToken(f.varint);
        break;
      case 5:
        rawCacheRead = sanityToken(f.varint);
        break;
      case 9:
        rawThinking = sanityToken(f.varint);
        break;
      case 10:
        rawVisibleOutput = sanityToken(f.varint);
        break;
      default:
        break;
    }
  }

  if (
    rawFreshInput === null &&
    rawBilledOutput === null &&
    rawCacheWrite === null &&
    rawCacheRead === null &&
    rawThinking === null &&
    rawVisibleOutput === null
  ) {
    return null;
  }

  const freshInput = rawFreshInput ?? 0;
  const cacheWrite = rawCacheWrite ?? 0;
  const cacheRead = rawCacheRead ?? 0;

  let visibleOutput = 0;
  let thinking = 0;
  let hasTag10 = false;

  if (rawVisibleOutput !== null) {
    visibleOutput = rawVisibleOutput;
    thinking = rawThinking ?? 0;
    hasTag10 = true;
  } else {
    const billed = rawBilledOutput ?? 0;
    const rawThink = rawThinking ?? 0;
    const clampedThink = Math.min(rawThink, billed);
    visibleOutput = Math.max(0, billed - clampedThink);
    thinking = clampedThink;
    hasTag10 = false;
  }

  const billedOutput = (rawBilledOutput ?? 0) || (visibleOutput + thinking);
  const totalTokens = freshInput + cacheWrite + cacheRead + visibleOutput + thinking;

  if (totalTokens <= 0) {
    return null;
  }

  return {
    modelEnum,
    freshInput,
    billedOutput,
    cacheWrite,
    cacheRead,
    thinking,
    visibleOutput,
    totalTokens,
    hasTag10,
  };
}

/**
 * Decode a `gen_metadata.data` protobuf row.
 * Root `f1` holds:
 *  - `f4`: StepUsage
 *  - `f11`: TTFT Duration
 *  - `f12`: Decode Duration
 *  - `f19`: baseModel UTF-8
 *  - `f20`: repeated map<string, string> entry { f1: key, f2: val }
 *  - `f21`: tieredModel UTF-8
 *
 * @param {Uint8Array | ArrayBuffer} buf
 */
export function decodeGenMetadataRow(buf) {
  const rootFields = parseProtoFields(buf);
  if (!rootFields) return null;

  let f1Bytes = null;
  for (const f of rootFields) {
    if (f.fieldNum === 1 && f.wireType === 2) {
      f1Bytes = f.bytes;
    }
  }
  if (!f1Bytes) return null;

  const innerFields = parseProtoFields(f1Bytes);
  if (!innerFields) return null;

  let usage = null;
  let rawTtft = null;
  let rawDecode = null;
  let baseModel = '';
  let tieredModel = '';
  const kv = {};

  for (const f of innerFields) {
    if (f.wireType !== 2) continue;
    switch (f.fieldNum) {
      case 4:
        usage = decodeStepUsage(f.bytes);
        break;
      case 11:
        rawTtft = decodeDurationMs(f.bytes);
        break;
      case 12:
        rawDecode = decodeDurationMs(f.bytes);
        break;
      case 19:
        baseModel = utf8Decoder.decode(f.bytes).trim();
        break;
      case 21:
        tieredModel = utf8Decoder.decode(f.bytes).trim();
        break;
      case 20: {
        const entryFields = parseProtoFields(f.bytes);
        if (!entryFields) break;
        let key = '';
        let val = '';
        for (const ef of entryFields) {
          if (ef.wireType !== 2) continue;
          if (ef.fieldNum === 1) key = utf8Decoder.decode(ef.bytes).trim();
          else if (ef.fieldNum === 2) val = utf8Decoder.decode(ef.bytes).trim();
        }
        if (key) {
          kv[key] = val;
        }
        break;
      }
      default:
        break;
    }
  }

  let ttftMs = null;
  let decodeMs = null;
  let latencyMs = null;
  let rawDecodeZero = false;

  if (rawTtft !== null && rawDecode !== null) {
    const total = rawTtft + rawDecode;
    if (total >= MIN_PLAUSIBLE_LATENCY_MS && total <= MAX_DURATION_MS) {
      if (rawDecode > 0) {
        ttftMs = rawTtft;
        decodeMs = rawDecode;
        latencyMs = total;
        rawDecodeZero = false;
      } else {
        ttftMs = null;
        decodeMs = null;
        latencyMs = total;
        rawDecodeZero = true;
      }
    }
  }

  return {
    usage,
    ttftMs,
    decodeMs,
    latencyMs,
    rawDecodeZero,
    baseModel,
    tieredModel,
    kv,
  };
}

/**
 * Decode `steps.metadata` protobuf.
 *  - `f1`: Timestamp
 *  - `f9`: StepUsage (fallback)
 *  - `f20`: trajectory/gen ref { f3: genIdx (proto3 default 0), f4: sourceSession }
 *
 * @param {Uint8Array | ArrayBuffer} buf
 */
export function decodeStepMetadata(buf) {
  const result = {
    tsMs: null,
    usage: null,
    hasGenRef: false,
    genIdx: null,
    sourceSession: '',
  };

  const fields = parseProtoFields(buf);
  if (!fields) return result;

  for (const f of fields) {
    if (f.wireType !== 2) continue;
    if (f.fieldNum === 1) {
      result.tsMs = decodeTimestampMs(f.bytes);
    } else if (f.fieldNum === 9) {
      result.usage = decodeStepUsage(f.bytes);
    } else if (f.fieldNum === 20) {
      result.hasGenRef = true;
      result.genIdx = 0;
      const refFields = parseProtoFields(f.bytes);
      if (refFields) {
        for (const rf of refFields) {
          if (rf.fieldNum === 3 && rf.wireType === 0) {
            if (rf.varint <= BigInt(Number.MAX_SAFE_INTEGER)) {
              result.genIdx = Number(rf.varint);
            }
          } else if (rf.fieldNum === 4 && rf.wireType === 2) {
            result.sourceSession = utf8Decoder.decode(rf.bytes).trim();
          }
        }
      }
    }
  }

  return result;
}

/**
 * Inspect `steps.step_payload` root `f20` for text/thinking/tool-call presence flags.
 *  - `f20.1`: non-ASCII-whitespace -> `hasText`
 *  - `f20.3`: non-ASCII-whitespace -> `hasThinkingSummary`
 *  - `f20.7`: present -> `hasToolCall`
 *
 * @param {Uint8Array | ArrayBuffer} buf
 */
export function decodeStepPayloadFlags(buf) {
  const flags = {
    hasText: false,
    hasThinkingSummary: false,
    hasToolCall: false,
  };

  const fields = parseProtoFields(buf);
  if (!fields) return flags;

  for (const f of fields) {
    if (f.fieldNum !== 20 || f.wireType !== 2) continue;
    const innerFields = parseProtoFields(f.bytes);
    if (!innerFields) continue;
    for (const inf of innerFields) {
      if (inf.fieldNum === 1 && inf.wireType === 2 && hasNonAsciiWhitespace(inf.bytes)) {
        flags.hasText = true;
      } else if (inf.fieldNum === 3 && inf.wireType === 2 && hasNonAsciiWhitespace(inf.bytes)) {
        flags.hasThinkingSummary = true;
      } else if (inf.fieldNum === 7) {
        flags.hasToolCall = true;
      }
    }
  }

  return flags;
}

/**
 * Extract valid 36-char UUID strings from `parent_references.data` root field 1 and field 6.
 *
 * @param {Uint8Array | ArrayBuffer} buf
 * @returns {string[]}
 */
export function decodeParentReferenceUuids(buf) {
  const fields = parseProtoFields(buf);
  if (!fields) return [];

  const seen = new Set();
  const out = [];

  for (const f of fields) {
    if ((f.fieldNum === 1 || f.fieldNum === 6) && f.wireType === 2) {
      const candidate = utf8Decoder.decode(f.bytes).trim();
      if (UUID_RE.test(candidate)) {
        const lower = candidate.toLowerCase();
        if (!seen.has(lower)) {
          seen.add(lower);
          out.push(lower);
        }
      }
    }
  }

  return out;
}
