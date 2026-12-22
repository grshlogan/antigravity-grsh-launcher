// Single-line UTF-8 JSON CLI entrypoint for Antigravity-Control v0.7.0 usage telemetry.
// Usage: runtime/bin/node.exe --no-warnings script/usage/cli.mjs <dashboard|session|overlay|rebuild|export|assign-steps|restore-attribution|reset-ledger|batch-assign|claim-fingerprint|save-annotation> [flags]
// Zero external npm packages; zero network requests.

import fs from 'node:fs';
import path from 'node:path';
import {
  getUsageDashboard,
  getUsageSession,
  refreshOverlaySnapshot,
  rebuildUsageIndex,
  exportUsageData,
  assignUsageSteps,
  restoreUsageSessionAttribution,
  resetUsageLedger,
  batchAssignUsageAccount,
  claimUsageFingerprint,
  saveUsageAnnotation,
} from './index.mjs';
import { readJsonFileSafe } from './store.mjs';
import { sanitizeDisplayText } from './tools.mjs';

function makeCliError(code, message) {
  const err = new Error(message);
  err.code = code;
  return err;
}

function writeSingleLineJson(obj) {
  // JSON.stringify escapes \n and \r; also escape U+2028/U+2029 line separators.
  const line = JSON.stringify(obj).replace(/\u2028/g, '\\u2028').replace(/\u2029/g, '\\u2029');
  process.stdout.write(`${line}\n`);
}

function sanitizeErrorMessage(err) {
  const raw = err && typeof err.message === 'string' && err.message.trim()
    ? err.message
    : '用量统计命令执行失败。';
  const cleaned = raw
    .replace(/[\r\n\t]+/g, ' ')
    .replace(/(:\/\/)([^/\s@]+)@/gi, '$1')
    .replace(/\bBearer\s+\S+/gi, '[redacted]')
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
  return sanitizeDisplayText(cleaned, 240) || '用量统计命令执行失败。';
}

function parseArgv(argv) {
  const subcommand = typeof argv[0] === 'string' && !argv[0].startsWith('--') ? argv[0].trim() : '';
  const flags = {};
  const startIdx = subcommand ? 1 : 0;

  const VALUE_FLAGS = new Set([
    '--state-dir',
    '--conv-dir',
    '--brain-dir',
    '--summaries-db',
    '--app-state-dir',
    '--config-json',
    '--query-json',
    '--ledger-json',
    '--session-id',
    '--format',
    '--out',
    '--range',
    '--account-id',
    '--start-step',
    '--end-step',
    '--fp-hash',
    '--cascade-subagents',
  ]);

  const BOOL_FLAGS = new Set([
    '--force-refresh',
    '--no-cascade-subagents',
  ]);

  for (let i = startIdx; i < argv.length; i += 1) {
    const token = argv[i];
    if (typeof token !== 'string') continue;

    if (BOOL_FLAGS.has(token)) {
      flags[token.slice(2)] = true;
      continue;
    }

    const eqIdx = token.indexOf('=');
    if (eqIdx > 2 && token.startsWith('--')) {
      const key = token.slice(0, eqIdx);
      const val = token.slice(eqIdx + 1);
      if (VALUE_FLAGS.has(key)) {
        flags[key.slice(2)] = val;
        continue;
      }
    }

    if (VALUE_FLAGS.has(token)) {
      const next = argv[i + 1];
      if (next === undefined || (typeof next === 'string' && next.startsWith('--') && (VALUE_FLAGS.has(next) || BOOL_FLAGS.has(next)))) {
        throw makeCliError('USAGE_INVALID_ARGS', `参数 ${token} 缺少取值。`);
      }
      flags[token.slice(2)] = next;
      i += 1;
      continue;
    }

    throw makeCliError('USAGE_INVALID_ARGS', `未知参数: ${token}`);
  }

  return { subcommand, flags };
}

function loadJsonArg(filePath, flagName, { allowMissing = false } = {}) {
  if (!filePath) return {};
  const trimmed = String(filePath).trim();
  if (!trimmed) return {};
  if (trimmed.startsWith('{')) {
    try {
      const parsed = JSON.parse(trimmed);
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
        throw new Error('not an object');
      }
      return parsed;
    } catch {
      throw makeCliError('USAGE_INVALID_JSON', `参数 ${flagName} 不是合法的 JSON 对象。`);
    }
  }
  if (!fs.existsSync(trimmed)) {
    if (allowMissing) return {};
    throw makeCliError('USAGE_FILE_NOT_FOUND', `找不到 ${flagName} 指定的 JSON 文件。`);
  }
  try {
    const raw = fs.readFileSync(trimmed, 'utf8').replace(/^\uFEFF/, '');
    const parsed = JSON.parse(raw);
    if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) {
      throw new Error('not an object');
    }
    return parsed;
  } catch {
    throw makeCliError('USAGE_INVALID_JSON', `读取 ${flagName} JSON 文件失败。`);
  }
}

function parseOptionalBoolArg(flags, query) {
  if (flags['no-cascade-subagents']) return false;
  if (flags['cascade-subagents'] !== undefined) {
    const s = String(flags['cascade-subagents']).trim().toLowerCase();
    if (s === 'true' || s === '1') return true;
    if (s === 'false' || s === '0') return false;
    throw makeCliError('USAGE_INVALID_ARGS', `参数 --cascade-subagents 取值无效: ${flags['cascade-subagents']}`);
  }
  if (query.cascade_subagents !== undefined && query.cascade_subagents !== null) {
    return Boolean(query.cascade_subagents);
  }
  return undefined;
}

async function runCli(argv) {
  const { subcommand, flags } = parseArgv(argv);
  if (!subcommand) {
    throw makeCliError(
      'USAGE_INVALID_COMMAND',
      '缺少子命令（支持 dashboard / session / overlay / rebuild / export / assign-steps / restore-attribution / reset-ledger / batch-assign / claim-fingerprint / save-annotation）。',
    );
  }

  const config = loadJsonArg(flags['config-json'], '--config-json');
  const query = loadJsonArg(flags['query-json'], '--query-json');
  const stateDir = flags['state-dir'] || config.data_dir || '';

  let ledger = null;
  if (flags['ledger-json']) {
    ledger = loadJsonArg(flags['ledger-json'], '--ledger-json', { allowMissing: true });
  } else if (stateDir) {
    const autoLedgerPath = path.join(stateDir, 'usage-ledger.json');
    if (fs.existsSync(autoLedgerPath)) {
      ledger = readJsonFileSafe(autoLedgerPath, {}) || {};
    }
  }

  const baseOpts = {
    stateDir,
    convDir: flags['conv-dir'] || '',
    brainDir: flags['brain-dir'] || '',
    summariesDbPath: flags['summaries-db'] || '',
    appStateDir: flags['app-state-dir'] || '',
    config,
    ledger: ledger || {},
    forceRefresh: Boolean(flags['force-refresh'] || query.force_refresh),
  };

  switch (subcommand) {
    case 'dashboard': {
      const mergedQuery = {
        ...query,
        ...(flags.range ? { range: flags.range } : {}),
        ...(flags['account-id'] ? { account_id: flags['account-id'] } : {}),
        ...(flags['force-refresh'] ? { force_refresh: true } : {}),
      };
      return getUsageDashboard({ ...baseOpts, query: mergedQuery });
    }
    case 'session': {
      const sessionId = flags['session-id'] || query.session_id || '';
      return getUsageSession({ ...baseOpts, sessionId });
    }
    case 'overlay': {
      const sessionId = flags['session-id'] || query.session_id || '';
      return refreshOverlaySnapshot({ ...baseOpts, sessionId });
    }
    case 'rebuild': {
      return rebuildUsageIndex(baseOpts);
    }
    case 'export': {
      const format = flags.format || query.format || 'json';
      const outPath = flags.out || query.output_path || '';
      const range = (typeof flags.range === 'string' && flags.range.trim())
        || (typeof query.range === 'string' && query.range.trim())
        || 'all';
      const accountId = flags['account-id'] ?? query.account_id ?? '';
      return exportUsageData({
        ...baseOpts,
        format,
        outPath,
        range,
        account_id: accountId,
        query,
      });
    }
    case 'assign-steps': {
      const sessionId = flags['session-id'] ?? query.session_id ?? '';
      const accountId = flags['account-id'] ?? query.account_id ?? '';
      const startStepIdx = flags['start-step'] !== undefined
        ? flags['start-step']
        : (query.start_step_idx !== undefined ? query.start_step_idx : query.start_step);
      const endStepIdx = flags['end-step'] !== undefined
        ? flags['end-step']
        : (query.end_step_idx !== undefined ? query.end_step_idx : query.end_step);
      const assignOpts = {
        ...baseOpts,
        sessionId,
        accountId,
        startStepIdx,
        endStepIdx,
      };
      const cascadeSubagents = parseOptionalBoolArg(flags, query);
      if (cascadeSubagents !== undefined) {
        assignOpts.cascade_subagents = cascadeSubagents;
      }
      return assignUsageSteps(assignOpts);
    }
    case 'restore-attribution': {
      const sessionId = flags['session-id'] ?? query.session_id ?? '';
      const restoreOpts = { ...baseOpts, sessionId };
      const cascadeSubagents = parseOptionalBoolArg(flags, query);
      if (cascadeSubagents !== undefined) {
        restoreOpts.cascade_subagents = cascadeSubagents;
      }
      return restoreUsageSessionAttribution(restoreOpts);
    }
    case 'reset-ledger': {
      return resetUsageLedger({
        ...baseOpts,
        reset_at_ms: query.reset_at_ms,
      });
    }
    case 'batch-assign': {
      const accountId = flags['account-id'] ?? query.account_id ?? '';
      return batchAssignUsageAccount({
        ...baseOpts,
        accountId,
        projectId: query.project_id ?? '',
        workspace: query.workspace ?? '',
        fromMs: query.from_ms ?? null,
        toMs: query.to_ms ?? null,
        onlyUnattributed: query.only_unattributed !== undefined ? query.only_unattributed : true,
      });
    }
    case 'claim-fingerprint': {
      const fpHash = flags['fp-hash'] ?? query.fp_hash ?? '';
      const accountId = flags['account-id'] ?? query.account_id ?? '';
      return claimUsageFingerprint({
        ...baseOpts,
        fpHash,
        accountId,
      });
    }
    case 'save-annotation': {
      const sessionId = flags['session-id'] ?? query.session_id ?? '';
      const annOpts = { ...baseOpts, sessionId };
      if (query.tags !== undefined && query.tags !== null) annOpts.tags = query.tags;
      if (query.note !== undefined && query.note !== null) annOpts.note = query.note;
      if (query.pinned !== undefined && query.pinned !== null) annOpts.pinned = query.pinned;
      if (query.exclude_from_totals !== undefined && query.exclude_from_totals !== null) {
        annOpts.exclude_from_totals = query.exclude_from_totals;
      }
      const cascadeSubagents = parseOptionalBoolArg(flags, query);
      if (cascadeSubagents !== undefined) {
        annOpts.cascade_subagents = cascadeSubagents;
      }
      return saveUsageAnnotation(annOpts);
    }
    default:
      throw makeCliError('USAGE_INVALID_COMMAND', `未知子命令: ${subcommand}`);
  }
}

let outputWritten = false;
function emitSuccess(data) {
  if (outputWritten) return;
  outputWritten = true;
  writeSingleLineJson({ ok: true, data });
}

function emitError(err) {
  if (outputWritten) return;
  outputWritten = true;
  const code = err && typeof err.code === 'string' && err.code.trim()
    ? err.code.trim()
    : 'USAGE_INTERNAL_ERROR';
  writeSingleLineJson({
    ok: false,
    error: {
      code,
      message: sanitizeErrorMessage(err),
    },
  });
}

process.on('uncaughtException', err => {
  emitError(err);
  process.exitCode = 1;
});

process.on('unhandledRejection', err => {
  emitError(err instanceof Error ? err : new Error(String(err)));
  process.exitCode = 1;
});

try {
  const data = await runCli(process.argv.slice(2));
  emitSuccess(data);
  process.exitCode = 0;
} catch (err) {
  emitError(err);
  process.exitCode = 1;
}
