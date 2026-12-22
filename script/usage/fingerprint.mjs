// Zero-plaintext SHA-256 account fingerprint detection for Antigravity-Control v0.7.0 Contract v1.1.
// Reads ONLY `<appStateDir>/app_storage.json` (`agy.onboarding.lastLoginUsername`) and
// `<appStateDir>/credential-user-scope` strictly read-only (bounded <= 1 MB).
//
// HARD REDLINE: Raw username, scope, and canonical input string exist strictly in memory
// during hashing and are NEVER persisted, logged, returned, or embedded anywhere.
// Zero external packages; zero network requests.

import crypto from 'node:crypto';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const MAX_READ_BYTES = 1024 * 1024;
const FINGERPRINT_RE = /^[0-9a-f]{16}$/;
const LAST_LOGIN_USERNAME_KEY = 'agy.onboarding.lastLoginUsername';

/**
 * Resolve the Antigravity app state directory containing `app_storage.json` and `credential-user-scope`.
 * Priority: explicit argument -> `AG_USAGE_APP_STATE_DIR` env -> `<portableHomeDir>/AppData/Roaming/Antigravity` -> `%APPDATA%\Antigravity` -> `~/.config/Antigravity`.
 *
 * @param {string} [explicitDir='']
 * @param {{ portableHomeDir?: string }} [options={}]
 * @returns {string}
 */
export function resolveAppStateDir(explicitDir = '', { portableHomeDir = '' } = {}) {
  if (typeof explicitDir === 'string' && explicitDir.trim().length > 0) {
    return path.resolve(explicitDir.trim());
  }
  const envDir = process.env.AG_USAGE_APP_STATE_DIR;
  if (typeof envDir === 'string' && envDir.trim().length > 0) {
    return path.resolve(envDir.trim());
  }
  if (typeof portableHomeDir === 'string' && portableHomeDir.trim().length > 0) {
    return path.join(path.resolve(portableHomeDir.trim()), 'AppData', 'Roaming', 'Antigravity');
  }
  if (process.env.APPDATA && process.env.APPDATA.trim().length > 0) {
    return path.join(process.env.APPDATA.trim(), 'Antigravity');
  }
  return path.join(os.homedir(), '.config', 'Antigravity');
}

/**
 * Validate that a fingerprint is an exact 16-char lowercase hex string.
 *
 * @param {unknown} fp
 * @returns {boolean}
 */
export function isValidFingerprint(fp) {
  return typeof fp === 'string' && FINGERPRINT_RE.test(fp);
}

/**
 * Compute the canonical v1 SHA-256 16-hex-char fingerprint aligned with Rust (`Contract §8.2`).
 * Returns `null` when both `username` and `scope` normalize to empty strings.
 *
 * @param {unknown} username
 * @param {unknown} scope
 * @returns {string | null}
 */
export function computeCanonicalFingerprint(username, scope) {
  const u = typeof username === 'string'
    ? username.trim().replace(/[A-Z]/g, ch => ch.toLowerCase())
    : '';
  const s = typeof scope === 'string' ? scope.trim() : '';

  let canonical = '';
  if (u && s) {
    canonical = `v1:u:${u}|s:${s}`;
  } else if (u) {
    canonical = `v1:u:${u}`;
  } else if (s) {
    canonical = `v1:s:${s}`;
  } else {
    return null;
  }

  return crypto
    .createHash('sha256')
    .update(Buffer.from(canonical, 'utf8'))
    .digest('hex')
    .slice(0, 16);
}

function readBoundedUtf8File(filePath, maxBytes = MAX_READ_BYTES) {
  let fd = null;
  try {
    fd = fs.openSync(filePath, 'r');
    const stat = fs.fstatSync(fd);
    if (!stat.isFile() || stat.size < 0 || stat.size > maxBytes) {
      return null;
    }
    if (stat.size === 0) {
      return '';
    }
    const buf = Buffer.allocUnsafe(stat.size);
    let offset = 0;
    while (offset < stat.size) {
      const bytesRead = fs.readSync(fd, buf, offset, stat.size - offset, offset);
      if (bytesRead <= 0) break;
      offset += bytesRead;
    }
    const decoder = new TextDecoder('utf-8', { fatal: true });
    return decoder.decode(buf.subarray(0, offset)).replace(/^\uFEFF/, '');
  } catch {
    return null;
  } finally {
    if (fd !== null) {
      try { fs.closeSync(fd); } catch { /* ignore */ }
    }
  }
}

/**
 * Detect the current account fingerprint from `<appStateDir>` strictly read-only.
 * Never persists, logs, or returns raw username/scope/canonical strings.
 *
 * @param {{ appStateDir?: string, portableHomeDir?: string }} [options={}]
 * @returns {string | null}
 */
export function detectCurrentFingerprint({ appStateDir = '', portableHomeDir = '' } = {}) {
  try {
    const dir = resolveAppStateDir(appStateDir, { portableHomeDir });
    if (!dir) return null;

    let username = '';
    try {
      const rawStorage = readBoundedUtf8File(path.join(dir, 'app_storage.json'), MAX_READ_BYTES);
      if (typeof rawStorage === 'string' && rawStorage.trim().length > 0) {
        const parsed = JSON.parse(rawStorage);
        if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) {
          const val = parsed[LAST_LOGIN_USERNAME_KEY];
          if (typeof val === 'string') {
            username = val;
          }
        }
      }
    } catch {
      username = '';
    }

    let scope = '';
    try {
      const rawScope = readBoundedUtf8File(path.join(dir, 'credential-user-scope'), MAX_READ_BYTES);
      if (typeof rawScope === 'string') {
        scope = rawScope;
      }
    } catch {
      scope = '';
    }

    return computeCanonicalFingerprint(username, scope);
  } catch {
    return null;
  }
}
