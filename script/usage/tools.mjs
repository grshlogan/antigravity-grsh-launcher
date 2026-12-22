// @ts-check
// Adapted from antigravity-context-intelligence v1.5.4 (MIT License, Copyright (c) 2026 souhhcong).
// Tool classification, tool-output subsplit, toolset mutation detection, and strict display sanitization.

import { posix, win32 } from 'node:path';

export const FILE_READ_TOOLS = new Set([
  'read_file',
  'view_file',
  'view_file_outline',
  'view_code_item',
  'list_dir',
  'find_by_name',
  'grep_search',
]);

export const SHELL_TOOLS = new Set([
  'run_command',
  'command_status',
  'send_command_input',
  'read_terminal',
  'manage_task',
]);

export const WEB_TOOLS = new Set([
  'search_web',
  'read_url_content',
  'browser',
]);

export const EDIT_TOOLS = new Set([
  'write_file',
  'edit_file',
  'replace_file_content',
  'multi_replace_file_content',
]);

const FILE_READ_SUBSPLIT_TOOLS = new Set([
  'read_file',
  'view_file',
  'view_file_outline',
  'view_code_item',
]);

const SEARCH_SUBSPLIT_TOOLS = new Set([
  'grep_search',
  'find_by_name',
  'list_dir',
  'search_web',
]);

const MCP_SUBSPLIT_TOOLS = new Set([
  'call_mcp_tool',
  'read_resource',
  'list_resources',
]);

const TOOLSET_MUTATION_RE =
  /plugin|marketplace|install|enable|disable|connect|mcp_server|load_tool|skill/i;

const SKILL_PATH_RE = /[\\/]skills[\\/]|SKILL\.md$/i;

const XML_BLOCK_PATTERNS = [
  /<ADDITIONAL_METADATA>[\s\S]*?(?:<\/ADDITIONAL_METADATA>|$)/gi,
  /<USER_SETTINGS_CHANGE>[\s\S]*?(?:<\/USER_SETTINGS_CHANGE>|$)/gi,
  /<CONTEXT_SUMMARY>[\s\S]*?(?:<\/CONTEXT_SUMMARY>|$)/gi,
];

const XML_TAG_RE =
  /<\/?(?:USER_REQUEST|SYSTEM_MESSAGE|ADDITIONAL_METADATA|USER_SETTINGS_CHANGE|CONTEXT_SUMMARY)(?:\s[^>]*)?>/gi;

const FILE_URI_RE = /file:\/\/[^\s"'<>)\],;]+/gi;
const NET_URL_RE = /\b(?:https?|wss?|ftp|socks5h?):\/\/[^\s"'<>)\]]+/gi;
const WIN_PATH_RE = /\b[A-Za-z]:[\\/][^\s"'<>)\],;]+/g;
const UNC_PATH_RE = /\\\\[^\\/\s"'<>)\],;]+\\[^\\/\s"'<>)\],;]+(?:\\[^\s"'<>)\],;]+)*/g;
const POSIX_PATH_RE =
  /(?<=^|[\s"'(\[=,])(?:~\/|\/(?:[A-Za-z0-9._@-]+\/)+)[A-Za-z0-9._@-]+(?::\d+(?:-\d+)?)?/g;

const AUTH_HEADER_RE = /\b(?:Proxy-)?Authorization\s*:\s*(?:Bearer|Basic|Token)?\s*[^\s"'\uE000]+/gi;
const COOKIE_HEADER_RE = /\b(?:Set-)?Cookie\s*:\s*[^\s"';\uE000]+(?:\s*;\s*[^\s"';\uE000]+)*/gi;
const BEARER_RE = /\b(?:Bearer|Basic)\s+[A-Za-z0-9._~+/=-]{6,}/gi;
const JWT_RE = /\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}(?:\.[A-Za-z0-9_-]*)?\b/g;
const TOKEN_PREFIX_RE =
  /\b(?:sk-(?:proj-|live-|test-|ant-)?[A-Za-z0-9_-]{8,}|AIza[0-9A-Za-z_-]{10,}|(?:ghp|gho|ghu|ghs|ghr|github_pat)_[A-Za-z0-9_]{10,}|xox[baprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16})\b/g;
const CLI_SECRET_FLAG_RE =
  /(--?(?:token|api[-_]?key|access[-_]?token|refresh[-_]?token|secret|password|passwd|pwd|auth|cookie|session[-_]?id|credential|psk|proxy[-_]?pass)(?:=|\s+))(?:"[^"]*"|'[^']*'|[^\s,;]+)/gi;
const ENV_SECRET_ASSIGN_RE =
  /\b((?:[A-Za-z0-9]+_)*(?:KEY|APIKEY|TOKEN|SECRET|PASSWORD|PASSWD|PWD|COOKIE|CREDENTIAL|CREDENTIALS|PSK|AUTH|AUTHORIZATION|SID)(?:_[A-Za-z0-9]+)*)(\s*[=:]\s*)(?:"[^"]*"|'[^']*'|[^\s,;]+)/gi;
const EMAIL_RE = /\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b/g;
const CONTROL_CHARS_RE = /[\u0000-\u001f\u007f]/g;

/**
 * Safely unwrap JSON-quoted string arguments stored in transcript tool_calls.
 * @param {unknown} val
 * @returns {string}
 */
export function unquoteArg(val) {
  if (val == null) return '';
  if (typeof val !== 'string') return String(val);
  const trimmed = val.trim();
  if (trimmed.length >= 2 && trimmed.startsWith('"') && trimmed.endsWith('"')) {
    try {
      const parsed = JSON.parse(trimmed);
      if (typeof parsed === 'string') return parsed;
    } catch {
      return trimmed.slice(1, -1);
    }
  }
  return val;
}

/**
 * Extract a safe basename from a Windows, UNC, POSIX, or file:// path.
 * Preserves `<parent>/SKILL.md` when the filename is `SKILL.md`.
 * @param {unknown} rawPath
 * @returns {string}
 */
export function safePathBasename(rawPath) {
  let s = unquoteArg(rawPath).trim();
  if (!s) return '';
  s = s.replace(/^file:\/\//i, '');
  // Strip optional trailing :line or :start-end range before basename extraction.
  let rangeSuffix = '';
  const rangeMatch = /:(\d+(?:-\d+)?)$/.exec(s);
  if (rangeMatch && !/^[A-Za-z]:\d/.test(s)) {
    rangeSuffix = `:${rangeMatch[1]}`;
    s = s.slice(0, rangeMatch.index);
  }
  const trailingDot = s.endsWith('.') && !s.endsWith('..') && s.length > 1 ? '.' : '';
  if (trailingDot) s = s.slice(0, -1);
  s = s.replace(/[\\/]+$/, '');
  if (!s) return '';
  const isWin = s.includes('\\') || /^[A-Za-z]:/.test(s);
  const impl = isWin ? win32 : posix;
  let base = impl.basename(s) || s;
  if (/^skill\.md$/i.test(base)) {
    const parent = impl.basename(impl.dirname(s));
    if (parent && parent !== '.' && parent !== '/' && parent !== '\\' && !/^[A-Za-z]:$/.test(parent)) {
      base = `${parent}/${base}`;
    }
  }
  return `${base}${rangeSuffix}${trailingDot}`;
}

/**
 * Sanitize a network URL by stripping userinfo, query string, and fragment.
 * @param {string} rawUrl
 * @returns {string}
 */
function sanitizeNetworkUrl(rawUrl) {
  let trailing = '';
  let candidate = rawUrl;
  while (candidate.length > 0 && /[.,;:!?]$/.test(candidate)) {
    trailing = candidate.slice(-1) + trailing;
    candidate = candidate.slice(0, -1);
  }
  try {
    const u = new URL(candidate);
    u.username = '';
    u.password = '';
    u.search = '';
    u.hash = '';
    const pathname = u.pathname === '/' && !candidate.endsWith('/') ? '' : u.pathname;
    return `${u.protocol}//${u.host}${pathname}${trailing}`;
  } catch {
    const cleaned = candidate
      .replace(/^([a-z][a-z0-9+.-]*:\/\/)[^/@\s]+@/i, '$1')
      .replace(/[?#].*$/, '');
    return `${cleaned}${trailing}`;
  }
}

/**
 * Apply secret/token/email redaction passes to text.
 * @param {string} text
 * @returns {string}
 */
function redactSecrets(text) {
  return text
    .replace(AUTH_HEADER_RE, '[redacted]')
    .replace(COOKIE_HEADER_RE, 'Cookie: [redacted]')
    .replace(BEARER_RE, '[redacted]')
    .replace(JWT_RE, '[redacted]')
    .replace(TOKEN_PREFIX_RE, '[redacted]')
    .replace(CLI_SECRET_FLAG_RE, '$1[redacted]')
    .replace(ENV_SECRET_ASSIGN_RE, '$1$2[redacted]')
    .replace(EMAIL_RE, '[email]');
}

/**
 * Truncate text code-point-safely to at most `maxLen` Unicode code points.
 * Never splits UTF-16 surrogate pairs.
 * @param {string} text
 * @param {number} [maxLen]
 * @returns {string}
 */
function truncateCodePoints(text, maxLen = 64) {
  const limit = Number.isFinite(maxLen) ? Math.max(0, Math.floor(maxLen)) : 64;
  if (limit === 0 || !text) return '';
  const cps = Array.from(text);
  if (cps.length <= limit) return text;
  if (limit === 1) return '…';
  return `${cps.slice(0, limit - 1).join('').trimEnd()}…`;
}

/**
 * Sanitize display text for titles, labels, details, and cache break causes:
 * - Strips Antigravity XML metadata/wrapper tags
 * - Strips URL userinfo, query strings, and fragments
 * - Redacts tokens, API keys, passwords, cookies, emails, and env/CLI secret assignments
 * - Replaces embedded file paths with safe basenames
 * - Collapses whitespace and truncates code-point-safely to `<= maxLen` characters
 * @param {unknown} raw
 * @param {number} [maxLen]
 * @returns {string}
 */
export function sanitizeDisplayText(raw, maxLen = 64) {
  if (raw == null) return '';
  let text = String(raw);
  if (!text) return '';

  for (const re of XML_BLOCK_PATTERNS) {
    text = text.replace(re, ' ');
  }
  text = text.replace(XML_TAG_RE, ' ');

  // Replace file:// URIs with basenames before generic URL handling.
  text = text.replace(FILE_URI_RE, (m) => safePathBasename(m));

  // Sanitize web/network URLs and protect them from POSIX path basename replacement.
  /** @type {string[]} */
  const urlSlots = [];
  text = text.replace(NET_URL_RE, (m) => {
    const cleanUrl = redactSecrets(sanitizeNetworkUrl(m));
    const idx = urlSlots.length;
    urlSlots.push(cleanUrl);
    return `\uE000URL${idx}\uE001`;
  });

  // Redact secrets, tokens, auth headers, CLI flags, env assignments, and emails.
  text = redactSecrets(text);

  // Replace embedded Windows, UNC, and POSIX absolute/home file paths with basenames.
  text = text.replace(UNC_PATH_RE, (m) => safePathBasename(m));
  text = text.replace(WIN_PATH_RE, (m) => safePathBasename(m));
  text = text.replace(POSIX_PATH_RE, (m) => safePathBasename(m));

  // Restore sanitized URLs.
  if (urlSlots.length > 0) {
    text = text.replace(/\uE000URL(\d+)\uE001/g, (_, idxStr) => urlSlots[Number(idxStr)] || '');
  }

  // Strip control characters and collapse whitespace.
  text = text.replace(CONTROL_CHARS_RE, ' ').replace(/\s+/g, ' ').trim();
  return truncateCodePoints(text, maxLen);
}

/**
 * Extract and sanitize a user prompt title from transcript USER_INPUT content.
 * Prefers inner `<USER_REQUEST>` text when present, strips metadata blocks, redacts secrets,
 * collapses whitespace, and truncates code-point-safely to `<= maxLen`.
 * @param {unknown} raw
 * @param {number} [maxLen]
 * @returns {string}
 */
export function cleanPromptTitleSanitized(raw, maxLen = 64) {
  if (raw == null) return '';
  const source = String(raw);
  if (!source) return '';

  let extracted = source;
  const closedMatch = /<USER_REQUEST>([\s\S]*?)<\/USER_REQUEST>/i.exec(source);
  if (closedMatch) {
    extracted = closedMatch[1];
  } else {
    const openMatch = /<USER_REQUEST>([\s\S]*)$/i.exec(source);
    if (openMatch) {
      extracted = openMatch[1];
    } else {
      extracted = source.replace(/<SYSTEM_MESSAGE>[\s\S]*?(?:<\/SYSTEM_MESSAGE>|$)/gi, ' ');
    }
  }
  return sanitizeDisplayText(extracted, maxLen);
}

/**
 * Extract the primary file/directory path argument from a tool call's args object.
 * @param {Record<string, unknown> | null | undefined} args
 * @returns {string}
 */
function extractPathArg(args) {
  if (!args || typeof args !== 'object') return '';
  return unquoteArg(
    args.Path ||
      args.AbsolutePath ||
      args.File ||
      args.TargetFile ||
      args.DirectoryPath ||
      args.SearchPath ||
      args.path ||
      args.file_path,
  );
}

/**
 * Classify a tool call into one of the 5 tool context categories.
 * @param {string | undefined | null} name
 * @param {Record<string, unknown> | null | undefined} [args]
 * @returns {'skills' | 'files' | 'terminal' | 'web' | 'mcpTools'}
 */
export function classifyToolCategory(name, args = {}) {
  const toolName = typeof name === 'string' ? name.trim() : '';
  if (FILE_READ_TOOLS.has(toolName)) {
    const rawPath = extractPathArg(args);
    if (SKILL_PATH_RE.test(rawPath)) {
      return 'skills';
    }
    return 'files';
  }
  if (SHELL_TOOLS.has(toolName)) return 'terminal';
  if (WEB_TOOLS.has(toolName)) return 'web';
  return 'mcpTools';
}

/**
 * Classify a tool name into the 5-way `tool_output_subsplit` bucket.
 * @param {string | undefined | null} name
 * @returns {'command' | 'file_read' | 'search' | 'mcp' | 'other'}
 */
export function classifyToolOutputSubsplit(name) {
  const toolName = typeof name === 'string' ? name.trim() : '';
  if (!toolName) return 'other';
  if (SHELL_TOOLS.has(toolName)) return 'command';
  if (FILE_READ_SUBSPLIT_TOOLS.has(toolName)) return 'file_read';
  if (SEARCH_SUBSPLIT_TOOLS.has(toolName)) return 'search';
  if (MCP_SUBSPLIT_TOOLS.has(toolName) || /^mcp[_-]|__/i.test(toolName)) return 'mcp';
  return 'other';
}

/**
 * Whether calling this tool can mutate the model's active toolset / system prompt prefix.
 * @param {string | undefined | null} name
 * @returns {boolean}
 */
export function isToolsetMutationTool(name) {
  if (typeof name !== 'string' || !name) return false;
  const toolName = name.trim();
  if (!toolName) return false;
  if (FILE_READ_TOOLS.has(toolName) || MCP_SUBSPLIT_TOOLS.has(toolName)) return false;
  return TOOLSET_MUTATION_RE.test(toolName);
}

/**
 * Produce sanitized, `<= 64`-char label and detail strings for a transcript tool call.
 * Never exposes full local paths, URL query/userinfo, secrets, or raw conversation prose.
 * @param {{ name?: string, args?: Record<string, unknown> } | null | undefined} tc
 * @returns {{ label: string, detail: string, tool: string }}
 */
export function describeToolCallSanitized(tc) {
  const rawTool = typeof tc?.name === 'string' && tc.name.trim() ? tc.name.trim() : 'tool';
  const tool = sanitizeDisplayText(rawTool, 64) || 'tool';
  const args = tc?.args && typeof tc.args === 'object' ? tc.args : {};

  if (FILE_READ_TOOLS.has(rawTool)) {
    const rawPath = extractPathArg(args);
    if (rawPath) {
      const base = safePathBasename(rawPath);
      const start = unquoteArg(args.StartLine ?? args.startLine ?? args.start_line).trim();
      const end = unquoteArg(args.EndLine ?? args.endLine ?? args.end_line).trim();
      const hasInlineRange = /:\d+(?:-\d+)?$/.test(base);
      const range = !hasInlineRange && start && end ? `:${start}-${end}` : !hasInlineRange && start ? `:${start}` : '';
      const target = `${base}${range}`;
      const label = sanitizeDisplayText(target, 64) || tool;
      const detail = sanitizeDisplayText(`${rawTool} ${target}`, 64) || label;
      return { label, detail, tool };
    }
    const query = unquoteArg(args.Query || args.Pattern || args.query || args.pattern);
    if (query) {
      const cleanQuery = sanitizeDisplayText(query, 48);
      return {
        label: sanitizeDisplayText(cleanQuery ? `${rawTool}: ${cleanQuery}` : rawTool, 64) || tool,
        detail: sanitizeDisplayText(cleanQuery || rawTool, 64) || tool,
        tool,
      };
    }
    return { label: tool, detail: tool, tool };
  }

  if (rawTool === 'run_command') {
    const summary = unquoteArg(args.toolSummary);
    const cmd = unquoteArg(args.CommandLine || args.command);
    const label = sanitizeDisplayText(summary || cmd || 'Command', 64) || 'Command';
    const detail = sanitizeDisplayText(cmd || summary || 'run_command', 64) || 'run_command';
    return { label, detail, tool };
  }

  if (SHELL_TOOLS.has(rawTool)) {
    const info = unquoteArg(args.toolSummary || args.CommandLine || args.Action || rawTool);
    return {
      label: sanitizeDisplayText(rawTool, 64) || tool,
      detail: sanitizeDisplayText(info, 64) || tool,
      tool,
    };
  }

  if (rawTool === 'search_web') {
    const query = unquoteArg(args.query || args.Query);
    const cleanQuery = sanitizeDisplayText(query, 56);
    return {
      label: sanitizeDisplayText(cleanQuery ? `Web: ${cleanQuery}` : 'Web search', 64) || 'Web search',
      detail: sanitizeDisplayText(cleanQuery || 'search_web', 64) || 'search_web',
      tool,
    };
  }

  if (rawTool === 'read_url_content' || rawTool === 'browser') {
    const url = unquoteArg(args.Url || args.url);
    const fallback = rawTool === 'browser' ? 'Browser' : 'Read URL';
    const label = sanitizeDisplayText(url || fallback, 64) || fallback;
    const detail = sanitizeDisplayText(url || rawTool, 64) || tool;
    return { label, detail, tool };
  }

  if (EDIT_TOOLS.has(rawTool)) {
    const rawPath = extractPathArg(args);
    const base = rawPath ? safePathBasename(rawPath) : '';
    const verb = rawTool === 'write_file' ? 'Write' : 'Edit';
    const label = sanitizeDisplayText(base ? `${verb} ${base}` : rawTool, 64) || tool;
    const detail = sanitizeDisplayText(base ? `${rawTool} ${base}` : rawTool, 64) || tool;
    return { label, detail, tool };
  }

  if (rawTool === 'call_mcp_tool') {
    const srv = unquoteArg(args.ServerName);
    const fn = unquoteArg(args.ToolName);
    const combined = srv && fn ? `${srv}/${fn}` : fn || srv || 'MCP call';
    const label = sanitizeDisplayText(combined, 64) || 'MCP call';
    return { label, detail: label, tool };
  }

  if (rawTool === 'read_resource' || rawTool === 'list_resources') {
    const uri = unquoteArg(args.Uri || args.ServerName);
    const clean = sanitizeDisplayText(uri || rawTool, 64) || tool;
    return { label: clean, detail: clean, tool };
  }

  if (rawTool === 'exit_plan_mode') {
    return { label: 'Execution plan', detail: 'exit_plan_mode plan', tool };
  }

  return { label: tool, detail: tool, tool };
}
