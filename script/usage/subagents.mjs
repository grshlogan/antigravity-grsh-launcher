/**
 * Strictly read-only SQLite opener, label/workspace sanitizer,
 * conversation summary loader, and subagent parent-child hierarchy builder.
 *
 * Attribution:
 * - Read-only SQLite conversation metadata parsing aligns with
 *   VibeBar v0.1.18 (MIT License, Copyright (c) 2026 VibeBar Contributors).
 * - Strict display sanitization patterns align with
 *   antigravity-context-intelligence v1.5.4 (MIT License, Copyright (c) 2026 souhhcong).
 */

import fs from 'node:fs';
import { pathToFileURL } from 'node:url';
import { DatabaseSync } from 'node:sqlite';
import { formatModelName } from './models.mjs';

const SQLITE_BUSY = 5;
const SQLITE_LOCKED = 6;

/**
 * Detect whether a node:sqlite error represents SQLITE_BUSY / SQLITE_LOCKED.
 *
 * @param {unknown} err
 * @returns {boolean}
 */
export function isSqliteLockError(err) {
  if (!err || typeof err !== 'object') return false;
  const e = /** @type {{ errcode?: number, code?: string, errstr?: string, message?: string }} */ (err);
  if (e.errcode === SQLITE_BUSY || e.errcode === SQLITE_LOCKED) return true;
  const text = `${e.errstr || ''} ${e.message || ''}`;
  return /SQLITE_BUSY|SQLITE_LOCKED|database is locked|database table is locked/i.test(text);
}

/**
 * Open a host SQLite database strictly read-only without ever writing, creating WAL/SHM,
 * or blocking on host locks (`busy_timeout` is never set).
 *
 * - When neither `-wal` nor `-shm` exists: opens via `file://...?mode=ro&immutable=1`
 *   (falling back to `{ readOnly: true }` if immutable open fails on a non-lock error).
 * - When `-wal` or `-shm` exists: opens via `{ readOnly: true }`.
 * - Returns `null` if file does not exist or cannot be opened (including SQLITE_BUSY).
 *
 * @param {string} dbPath
 * @returns {DatabaseSync | null}
 */
export function openReadOnlySqlite(dbPath) {
  if (!dbPath || typeof dbPath !== 'string') return null;
  try {
    if (!fs.existsSync(dbPath)) return null;
  } catch {
    return null;
  }

  let hasWal = false;
  try {
    hasWal = fs.existsSync(`${dbPath}-wal`) || fs.existsSync(`${dbPath}-shm`);
  } catch {
    hasWal = false;
  }

  if (!hasWal) {
    try {
      const uri = `${pathToFileURL(dbPath).href}?mode=ro&immutable=1`;
      return new DatabaseSync(uri, { readOnly: true });
    } catch (err) {
      if (isSqliteLockError(err)) return null;
      try {
        return new DatabaseSync(dbPath, { readOnly: true });
      } catch {
        return null;
      }
    }
  }

  try {
    return new DatabaseSync(dbPath, { readOnly: true });
  } catch {
    return null;
  }
}

/**
 * Sanitize and truncate display labels/titles/details to <= maxLen chars,
 * stripping XML tags, control chars, emails, secret tokens, and URL query strings.
 *
 * @param {unknown} raw
 * @param {number} [maxLen=64]
 * @returns {string}
 */
export function sanitizeLabel(raw, maxLen = 64) {
  if (raw === null || raw === undefined) return '';
  const limit = Number.isInteger(maxLen) && maxLen > 0 ? maxLen : 64;

  let text = String(raw);
  // Strip XML/HTML tags
  text = text.replace(/<[^>]*>/g, ' ');
  // Strip ASCII & C1 control characters
  text = text.replace(/[\u0000-\u001f\u007f-\u009f]/g, ' ');
  // Strip credentialed URL userinfo (any scheme://user:pass@ or ://userinfo@) and query strings
  text = text.replace(/(:\/\/)([^/\s@]+)@/gi, '$1');
  text = text.replace(/((?:https?|wss?|ftp|socks5h?):\/\/[^\s?#]+)\?[^\s#]*/gi, '$1');
  // Strip Bearer/Basic tokens, JWTs, API keys, and common secret prefixes
  text = text.replace(/\bBearer\s+[A-Za-z0-9._~+/=-]+/gi, '');
  text = text.replace(/\bBasic\s+[A-Za-z0-9+/=]{8,}/gi, '');
  text = text.replace(/\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{6,}/g, '');
  text = text.replace(/ya29\.[A-Za-z0-9._-]{6,}/g, '');
  text = text.replace(/\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{6,}\b/g, '');
  text = text.replace(/github_pat_[A-Za-z0-9_]{10,}/g, '');
  text = text.replace(/\bAKIA[0-9A-Z]{12,}\b/g, '');
  text = text.replace(/\b(?:sk|pk|rk|ghp|gho|ghu|ghs|glpat|xoxb|xoxp|ya29)-[A-Za-z0-9._-]{4,}\b/gi, '');
  text = text.replace(/\bAIza[0-9A-Za-z_-]{8,}\b/g, '');
  text = text.replace(
    /\b(?:token|password|passwd|secret|apikey|api_key|cookie|authorization)\s*[:=]\s*\S+/gi,
    '',
  );
  // Strip email addresses
  text = text.replace(/[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}/g, '');
  // Collapse whitespace
  text = text.replace(/\s+/g, ' ').trim();

  const cps = Array.from(text);
  if (cps.length <= limit) return text;
  if (limit >= 4) {
    return `${cps.slice(0, limit - 1).join('').trimEnd()}…`;
  }
  return cps.slice(0, limit).join('');
}

/**
 * Extract a sanitized workspace folder basename (<= 64 chars) from `workspace_uris`
 * JSON array or raw URI/path string without exposing full host filesystem paths.
 *
 * @param {unknown} workspaceUrisRaw
 * @returns {string}
 */
export function parseWorkspaceLabel(workspaceUrisRaw) {
  if (!workspaceUrisRaw) return '';

  let uri = '';
  if (Array.isArray(workspaceUrisRaw)) {
    const first = workspaceUrisRaw.find((item) => typeof item === 'string' && item.trim().length > 0);
    uri = first ? first.trim() : '';
  } else if (typeof workspaceUrisRaw === 'string') {
    const trimmed = workspaceUrisRaw.trim();
    if (!trimmed) return '';
    if (trimmed.startsWith('[')) {
      try {
        const parsed = JSON.parse(trimmed);
        if (Array.isArray(parsed)) {
          const first = parsed.find((item) => typeof item === 'string' && item.trim().length > 0);
          uri = first ? first.trim() : '';
        }
      } catch {
        uri = trimmed;
      }
    } else {
      uri = trimmed;
    }
  } else {
    return '';
  }

  if (!uri) return '';

  // Remove query string and fragment
  uri = uri.replace(/[?#].*$/, '');
  // Strip file:// URI scheme (file:///C:/..., file://localhost/C:/..., file:///home/...)
  uri = uri.replace(/^file:\/\/localhost\//i, '/');
  uri = uri.replace(/^file:\/\//i, '');

  try {
    uri = decodeURIComponent(uri);
  } catch {
    // Keep partially decoded/original URI if percent-encoding is malformed
  }

  // Normalize slashes and trim trailing separators
  uri = uri.replace(/\\/g, '/').replace(/\/+$/, '');
  // Handle leading slash before Windows drive letter (/C:/foo -> C:/foo)
  uri = uri.replace(/^\/([a-zA-Z]:\/)/, '$1');

  if (!uri) return '';
  const segments = uri.split('/').filter(Boolean);
  if (segments.length === 0) return '';

  const basename = segments[segments.length - 1];
  if (/^[a-zA-Z]:$/.test(basename)) return '';

  return sanitizeLabel(basename, 64);
}

/**
 * Parse ISO-8601 date string or numeric epoch (seconds or milliseconds) to epoch ms.
 * @param {unknown} value
 * @returns {number}
 */
function parseTimestampMs(value) {
  if (typeof value === 'number' && Number.isFinite(value) && value > 0) {
    return value < 1e12 ? Math.round(value * 1000) : Math.round(value);
  }
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (!trimmed) return 0;
    if (/^\d+(?:\.\d+)?$/.test(trimmed)) {
      const n = Number(trimmed);
      if (Number.isFinite(n) && n > 0) {
        return n < 1e12 ? Math.round(n * 1000) : Math.round(n);
      }
      return 0;
    }
    const parsed = Date.parse(trimmed);
    if (Number.isFinite(parsed) && parsed > 0) {
      return Math.round(parsed);
    }
  }
  return 0;
}

function parseSqliteBool(value) {
  if (value === true || value === 1 || value === 1n) return true;
  if (typeof value === 'number') return Number.isFinite(value) && value !== 0;
  if (typeof value === 'string') {
    const trimmed = value.trim().toLowerCase();
    return trimmed === '1' || trimmed === 'true';
  }
  return false;
}

/**
 * Read conversation metadata, parent links, lifecycle status, and optional FTS archive metadata
 * strictly read-only from `conversation_summaries.db`, reporting whether `conversation_summaries`
 * and `conversations_fts` were actually readable.
 *
 * @param {string} summariesDbPath
 * @returns {{ summaries: Map<string, { session_id: string, title: string, workspace: string, project_id: string, project_label: string, status: string, killed: boolean, not_fully_idle: boolean, archived: boolean, agent_name: string, parent_session_id: string | null, nesting_depth: number, step_count: number, last_modified_ms: number }>, summariesOk: boolean, ftsOk: boolean }}
 */
export function loadConversationSummariesWithStatus(summariesDbPath) {
  const summaries = new Map();
  let summariesOk = false;
  let ftsOk = false;
  const db = openReadOnlySqlite(summariesDbPath);
  if (!db) return { summaries, summariesOk, ftsOk };

  try {
    const tableRows = db
      .prepare("SELECT name FROM sqlite_master WHERE type = 'table'")
      .all();
    const tables = new Set(tableRows.map((r) => String(r.name)));

    if (tables.has('conversation_summaries')) {
      const colRows = db.prepare('PRAGMA table_info(conversation_summaries)').all();
      const cols = new Set(colRows.map((c) => String(c.name)));

      if (cols.has('conversation_id')) {
        const selectCols = [
          'conversation_id',
          cols.has('title') ? 'title' : "'' AS title",
          cols.has('workspace_uris') ? 'workspace_uris' : "'' AS workspace_uris",
          cols.has('agent_name') ? 'agent_name' : "'' AS agent_name",
          cols.has('parent_conversation_id')
            ? 'parent_conversation_id'
            : 'NULL AS parent_conversation_id',
          cols.has('nesting_depth') ? 'nesting_depth' : '0 AS nesting_depth',
          cols.has('step_count') ? 'step_count' : '0 AS step_count',
          cols.has('last_modified_time') ? 'last_modified_time' : '0 AS last_modified_time',
          cols.has('project_id') ? 'project_id' : "'' AS project_id",
          cols.has('status') ? 'status' : "'' AS status",
          cols.has('killed') ? 'killed' : '0 AS killed',
          cols.has('not_fully_idle') ? 'not_fully_idle' : '0 AS not_fully_idle',
        ];
        const rows = db
          .prepare(`SELECT ${selectCols.join(', ')} FROM conversation_summaries`)
          .all();

        for (const row of rows) {
          const sessionId = String(row.conversation_id ?? '').trim();
          if (!sessionId) continue;

          const rawParent = String(row.parent_conversation_id ?? '').trim();
          const parentSessionId =
            rawParent && rawParent.toLowerCase() !== sessionId.toLowerCase() ? rawParent : null;
          const workspace = parseWorkspaceLabel(row.workspace_uris);
          const projectId = sanitizeLabel(row.project_id, 64);

          summaries.set(sessionId, {
            session_id: sessionId,
            title: sanitizeLabel(row.title, 64),
            workspace,
            project_id: projectId,
            project_label: workspace || (projectId ? projectId.slice(0, 8) : ''),
            status: sanitizeLabel(row.status, 64),
            killed: parseSqliteBool(row.killed),
            not_fully_idle: parseSqliteBool(row.not_fully_idle),
            archived: false,
            agent_name: sanitizeLabel(row.agent_name, 64),
            parent_session_id: parentSessionId,
            nesting_depth: Number.isFinite(Number(row.nesting_depth))
              ? Number(row.nesting_depth)
              : 0,
            step_count: Number.isFinite(Number(row.step_count)) ? Number(row.step_count) : 0,
            last_modified_ms: parseTimestampMs(row.last_modified_time),
          });
        }
        summariesOk = true;
      }
    }

    if (tables.has('conversation_parents')) {
      const colRows = db.prepare('PRAGMA table_info(conversation_parents)').all();
      const cols = new Set(colRows.map((c) => String(c.name)));

      const childCol = cols.has('conversation_id')
        ? 'conversation_id'
        : cols.has('child_id')
          ? 'child_id'
          : cols.has('child_conversation_id')
            ? 'child_conversation_id'
            : null;
      const parentCol = cols.has('parent_id')
        ? 'parent_id'
        : cols.has('parent_conversation_id')
          ? 'parent_conversation_id'
          : null;

      if (childCol && parentCol) {
        const byLower = new Map();
        for (const key of summaries.keys()) {
          byLower.set(key.toLowerCase(), key);
        }

        const parentRows = db
          .prepare(`SELECT ${childCol} AS cid, ${parentCol} AS pid FROM conversation_parents`)
          .all();

        for (const row of parentRows) {
          const rawChild = String(row.cid ?? '').trim();
          const rawParent = String(row.pid ?? '').trim();
          if (!rawChild || !rawParent) continue;
          if (rawChild.toLowerCase() === rawParent.toLowerCase()) continue;

          const existingKey = byLower.get(rawChild.toLowerCase());
          const canonicalParent = byLower.get(rawParent.toLowerCase()) || rawParent;

          if (existingKey) {
            const entry = summaries.get(existingKey);
            if (entry && !entry.parent_session_id) {
              entry.parent_session_id = canonicalParent;
            }
          } else {
            summaries.set(rawChild, {
              session_id: rawChild,
              title: '',
              workspace: '',
              project_id: '',
              project_label: '',
              status: '',
              killed: false,
              not_fully_idle: false,
              archived: false,
              agent_name: '',
              parent_session_id: canonicalParent,
              nesting_depth: 1,
              step_count: 0,
              last_modified_ms: 0,
            });
            byLower.set(rawChild.toLowerCase(), rawChild);
          }
        }
      }
    }

    if (tables.has('conversations_fts')) {
      try {
        const ftsColRows = db.prepare('PRAGMA table_info(conversations_fts)').all();
        const ftsCols = new Set(ftsColRows.map((c) => String(c.name)));
        if (ftsCols.has('conversation_id')) {
          const ftsSelect = [
            'conversation_id',
            ftsCols.has('archived')
              ? 'MAX(COALESCE(archived, 0)) AS archived'
              : '0 AS archived',
            ftsCols.has('project')
              ? "MAX(COALESCE(project, '')) AS project"
              : "'' AS project",
            ftsCols.has('workspace')
              ? "MAX(COALESCE(workspace, '')) AS workspace"
              : "'' AS workspace",
          ];
          const ftsRows = db
            .prepare(`SELECT ${ftsSelect.join(', ')} FROM conversations_fts GROUP BY conversation_id`)
            .all();

          const byLower = new Map();
          for (const key of summaries.keys()) {
            byLower.set(key.toLowerCase(), key);
          }

          for (const row of ftsRows) {
            const cid = String(row.conversation_id ?? '').trim();
            if (!cid) continue;
            const existingKey = byLower.get(cid.toLowerCase());
            if (!existingKey) continue;
            const entry = summaries.get(existingKey);
            if (!entry) continue;
            entry.archived = parseSqliteBool(row.archived);
            const ftsProject = sanitizeLabel(row.project, 64);
            const ftsWorkspace = row.workspace ? parseWorkspaceLabel(row.workspace) : '';
            if (!entry.workspace && ftsWorkspace) {
              entry.workspace = ftsWorkspace;
            }
            const effectiveWorkspace = entry.workspace || ftsWorkspace;
            entry.project_label =
              ftsProject || effectiveWorkspace || (entry.project_id ? entry.project_id.slice(0, 8) : '');
          }
          ftsOk = true;
        }
      } catch {
        // Keep summariesOk intact if only conversations_fts fails or is locked.
        ftsOk = false;
      }
    }
  } catch (err) {
    if (!isSqliteLockError(err)) {
      // Return whatever partial metadata was safely read without crashing caller
    }
  } finally {
    try {
      db.close();
    } catch {
      // Ignore close error
    }
  }

  return { summaries, summariesOk, ftsOk };
}

/**
 * Backward-compatible wrapper returning only the summaries Map.
 *
 * @param {string} summariesDbPath
 * @returns {Map<string, { session_id: string, title: string, workspace: string, project_id: string, project_label: string, status: string, killed: boolean, not_fully_idle: boolean, archived: boolean, agent_name: string, parent_session_id: string | null, nesting_depth: number, step_count: number, last_modified_ms: number }>}
 */
export function loadConversationSummaries(summariesDbPath) {
  return loadConversationSummariesWithStatus(summariesDbPath).summaries;
}

/**
 * Build acyclic parent-child subagent hierarchy without double-counting child tokens into parents.
 *
 * Combines `summariesMap` parent links, session-level `parent_session_id`, and `parentRefMap`
 * UUID links pointing to another known session ID. Breaks any self-references or cycles.
 *
 * @param {Array<object>} sessionsList
 * @param {Map<string, object>} summariesMap
 * @param {Map<string, string[]>} [parentRefMap=new Map()]
 * @returns {{ parentByChild: Map<string, string>, childrenByParent: Map<string, Array<{ session_id: string, role: string, model_display: string, total_tokens: number, turns_count: number }>> }}
 */
export function buildSubagentHierarchy(sessionsList, summariesMap, parentRefMap = new Map()) {
  const sessions = Array.isArray(sessionsList) ? sessionsList : [];
  const summariesEntries =
    summariesMap instanceof Map
      ? [...summariesMap.entries()]
      : Object.entries(summariesMap || {});
  const parentRefEntries =
    parentRefMap instanceof Map
      ? [...parentRefMap.entries()]
      : Object.entries(parentRefMap || {});

  const canonicalByLower = new Map();
  const sessionByLower = new Map();
  const summaryByLower = new Map();

  for (const s of sessions) {
    const id = String(s?.session_id ?? '').trim();
    if (!id) continue;
    const lower = id.toLowerCase();
    canonicalByLower.set(lower, id);
    sessionByLower.set(lower, s);
  }

  for (const [key, summary] of summariesEntries) {
    const id = String(summary?.session_id ?? key ?? '').trim();
    if (!id) continue;
    const lower = id.toLowerCase();
    if (!canonicalByLower.has(lower)) {
      canonicalByLower.set(lower, id);
    }
    summaryByLower.set(lower, summary);
  }

  const parentByChild = new Map();

  const tryLink = (rawChild, rawParent) => {
    const cTrim = String(rawChild ?? '').trim();
    const pTrim = String(rawParent ?? '').trim();
    if (!cTrim || !pTrim) return;
    const cLower = cTrim.toLowerCase();
    const pLower = pTrim.toLowerCase();
    if (cLower === pLower) return;

    const childId = canonicalByLower.get(cLower) || cTrim;
    const parentId = canonicalByLower.get(pLower) || pTrim;
    if (!parentByChild.has(childId)) {
      parentByChild.set(childId, parentId);
    }
  };

  // 1. Primary parent links from conversation_summaries / conversation_parents
  for (const [lower, summary] of summaryByLower.entries()) {
    if (summary?.parent_session_id) {
      tryLink(canonicalByLower.get(lower) || summary.session_id, summary.parent_session_id);
    }
  }

  // 2. Fallback from explicit session.parent_session_id / parent_conversation_id
  for (const [lower, session] of sessionByLower.entries()) {
    const explicitParent = session?.parent_session_id || session?.parent_conversation_id;
    if (explicitParent) {
      tryLink(canonicalByLower.get(lower) || session.session_id, explicitParent);
    }
  }

  // 3. Fallback from parent_references UUIDs pointing to another known session ID
  const linkFromRefs = (childKey, refs) => {
    const cTrim = String(childKey ?? '').trim();
    if (!cTrim || !Array.isArray(refs)) return;
    const cLower = cTrim.toLowerCase();
    const childId = canonicalByLower.get(cLower) || cTrim;
    if (parentByChild.has(childId)) return;

    for (const refUuid of refs) {
      const rLower = String(refUuid ?? '').trim().toLowerCase();
      if (!rLower || rLower === cLower) continue;
      if (canonicalByLower.has(rLower)) {
        parentByChild.set(childId, canonicalByLower.get(rLower));
        break;
      }
    }
  };

  for (const [childKey, refs] of parentRefEntries) {
    linkFromRefs(childKey, refs);
  }
  for (const [lower, session] of sessionByLower.entries()) {
    const inlineRefs = session?.parent_ref_uuids || session?.parent_references;
    if (Array.isArray(inlineRefs) && inlineRefs.length > 0) {
      linkFromRefs(canonicalByLower.get(lower) || session.session_id, inlineRefs);
    }
  }

  // 4. Break any self-references or multi-hop cycles deterministically
  const sortedChildren = [...parentByChild.keys()].sort((a, b) => a.localeCompare(b));
  for (const startChild of sortedChildren) {
    if (!parentByChild.has(startChild)) continue;
    const visited = new Set();
    let cur = startChild;
    while (cur && parentByChild.has(cur)) {
      const curLower = cur.toLowerCase();
      visited.add(curLower);
      const next = parentByChild.get(cur);
      if (!next) break;
      const nextLower = next.toLowerCase();
      if (visited.has(nextLower)) {
        // Removing cur -> next breaks the cycle
        parentByChild.delete(cur);
        break;
      }
      cur = next;
    }
  }

  // 5. Group children per parent (strictly separate from parent totals)
  const childrenByParent = new Map();
  for (const [childId, parentId] of parentByChild.entries()) {
    const cLower = childId.toLowerCase();
    const session = sessionByLower.get(cLower);
    const summary = summaryByLower.get(cLower);

    const role =
      sanitizeLabel(summary?.agent_name || session?.agent_name || session?.role || '', 64) ||
      'subagent';
    const model_display =
      session?.model_display ||
      formatModelName(session?.model_id || '') ||
      'Antigravity';
    const total_tokens =
      Number(session?.total_tokens ?? session?.summary_totals?.total_tokens ?? 0) || 0;
    const turns_count =
      Number(session?.turns_count ?? session?.summary_totals?.turns_count ?? 0) || 0;

    if (!childrenByParent.has(parentId)) {
      childrenByParent.set(parentId, []);
    }
    childrenByParent.get(parentId).push({
      session_id: childId,
      role,
      model_display,
      total_tokens,
      turns_count,
    });
  }

  return { parentByChild, childrenByParent };
}
