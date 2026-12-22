# Antigravity Desktop (`2.42.0`) and CLI (`agy.exe 1.5.22`) Portable Path and Credential Analysis

- Status: `verified` (static analysis, read-only `--help` checks, and live dual-client portable Ultra OAuth + `agy.exe` quota probe verified 2026-12-23).
- Purpose: Provide empirical grounding for a fully portable `data/antigravity-home/` layout without breaking Windows child toolchains (`git`, `cargo`, `rustup`, `pwsh`, `ssh`) or polluting the host Windows Credential Manager.
- Maintainers: `A001` (synthesis) / `A003` (backend implementation reference).

## 1. Core Findings

1. **Electron App Data Directory (default `%APPDATA%\Antigravity`)** (`verified`):
   - `Antigravity.exe` (`2.42.0`, standalone Hub Electron, not VS Code) honors standard `--user-data-dir` and ignores `--extensions-dir`.
   - `app_storage.json`, `window_state.json`, `DevToolsActivePort`, and single-instance locks follow Electron `app.getPath('userData')` and relocate with `--user-data-dir`.
   - **Critical split**: `credential-user-scope`, `plugin-secrets.json`, and `byok-secrets.json` are written by `language_server.exe` via Go `os.UserConfigDir()` (`%APPDATA%` on Windows). Passing `--user-data-dir` without overriding `APPDATA` splits `app_storage.json` from `credential-user-scope`.
2. **Agent Conversations and Brain Directory (default `%USERPROFILE%\.gemini\antigravity`)** (`verified`):
   - No official Desktop env var overrides the `.gemini` root independently of `USERPROFILE` (`ANTIGRAVITY_HOME`, `GEMINI_CLI_HOME`, and `AGY_HOME` have zero references; `ANTIGRAVITY_GEMINI_DIR`, `ANTIGRAVITY_APP_DATA_DIR`, and `JETSKI_APP_DATA_DIR` are internal child-process vars, not LS root switches).
   - `app.asar` `dist/paths.js` hardcodes `path.join(os.homedir(), '.gemini', 'antigravity')`, and `dist/languageServer.js` spawns `language_server.exe` without `--gemini_dir` while forwarding `process.env`.
   - Both `language_server.exe` and `cli/agy.exe` accept hidden flags `--gemini_dir <abs>` / `--app_data_dir <rel>` (verified read-only via `agy.exe --gemini_dir ... usage --help`, exit `0`), though the Desktop host does not forward them.
3. **Credential Storage and `cli/agy.exe` Sync** (`verified`, live-confirmed 2026-12-23):
   - Both default to **Windows Credential Manager (`wincred`)**, which is scoped to the Windows login session and unaffected by `USERPROFILE` / `APPDATA`.
   - Both natively honor **`AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`** (`codeassistclient.forceFileFromEnv`), disabling OS keyring access and storing OAuth tokens as **separate product-scoped files** inside the shared portable `data/antigravity-home/.gemini/`:
     - Desktop App writes `.gemini/jetski-standalone-oauth-token-unified` (plus `-session`).
     - CLI (`agy.exe`) writes and reads `.gemini/antigravity-cli/antigravity-oauth-token-unified` (plus `-session`).
   - Because Desktop and CLI hold independent OAuth token files, switching to portable mode requires signing in once in Desktop and once in CLI (recommended via `ag-cli.exe --ag-no-server login --no-browser`, which uses the public `https://antigravity.google/oauth-callback` auth-code page compatible with isolated Firefox or mobile browsers). Never copy or link one product's token file into the other's slot.
   - `authstore.UserScope` honors `ANTIGRAVITY_CREDENTIAL_SCOPE` (otherwise reads `%APPDATA%\antigravity\credential-user-scope`).
   - `agy.exe` defaults `--app_data_dir` to `antigravity-cli` (distinct from Desktop's `antigravity`), reads shared `.gemini/config/config.json`, and uses shared CLI discovery `cli-server.json` (disabled with `--no-server`).

## 2. Full Portability Requirements (Option B) and Side-Effect Mitigation

Without patching official `app.asar` (preserving signatures and upgrade compatibility), hosting all conversations, brain data, app state, and login state inside `data/antigravity-home/` requires full environment redirection plus file-based token storage:

### 2.1 `Antigravity.exe` Launch Overrides
- CLI flag: `--user-data-dir=<root>\data\antigravity-home\AppData\Roaming\Antigravity` (alongside `--remote-debugging-port=0` and `--proxy-server=socks5://127.0.0.1:<app_port>`).
- Environment variables:
  - `USERPROFILE=<root>\data\antigravity-home`
  - `HOME=<root>\data\antigravity-home`
  - `APPDATA=<root>\data\antigravity-home\AppData\Roaming`
  - `LOCALAPPDATA=<root>\data\antigravity-home\AppData\Local`
  - `AGY_DESKTOP_HOST_DIR=<root>\data\antigravity-home\.agy-desktop-host`
  - `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true` (must match `agy.exe` identically)

### 2.2 `cli/agy.exe` and Collector Alignment
- When `control_usage.rs` spawns `agy.exe`, pass the exact same 6 environment variables plus `--no-server` (preventing attachment to any host shared CLI server), `AGY_CLI_DISABLE_AUTO_UPDATE=true`, and `CI=true`.
- Align fingerprint and usage collection:
  - `AG_USAGE_APP_STATE_DIR=<root>\data\antigravity-home\AppData\Roaming\Antigravity`
  - Default `conversations_dir` / `brain_dir` derived from `<root>\data\antigravity-home\.gemini\antigravity\{conversations, brain}` (still overridable in `config.toml`).

### 2.3 Windows Child Toolchain Pass-Through Guards
Because `dist/languageServer.js` forwards `process.env` into built-in terminals and Agent subprocesses, overriding `USERPROFILE` requires explicit toolchain guards:
1. **Rust toolchain**: Forward host `CARGO_HOME` (default `<host_profile>\.cargo`) and `RUSTUP_HOME` (default `<host_profile>\.rustup`) when unset so builds do not re-download toolchains or crates.
2. **Git config (optional toggle)**: Optionally forward `GIT_CONFIG_GLOBAL=<host_profile>\.gitconfig` only when explicitly enabled (do not silently share credentials).
3. **Disclosed non-isolable boundaries**:
   - Electron `safeStorage` (Windows DPAPI) binds to the current Windows user, so copying across machines requires re-login.
   - `antigravity://` URL handlers still register under `HKCU\Software\Classes`.
   - Redirecting `LOCALAPPDATA` can affect Microsoft Store app execution aliases (`python` / `wt`) depending on `PATH`.
   - `ssh` and PowerShell `$PROFILE` follow the portable `USERPROFILE`.

## 3. Live Dual-Client Verification Record (`verified`, 2026-12-23)

Live portable deployment under `data/antigravity-home/` verified:
1. With `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=true`, Desktop login persists to `.gemini/jetski-standalone-oauth-token-unified` and preserves conversations/usage SQLite without writing to Windows Credential Manager.
2. `ag-cli.exe` with `portable.cli_force_auth_code = true` automatically intercepts unauthenticated portable CLI launches, completes official `--no-server login --no-browser` auth-code OAuth into `.gemini/antigravity-cli/antigravity-oauth-token-unified`, opens the interactive `Antigravity CLI` TUI with native `Ctrl+C`, and passes both `login --status` (`exit 0`) and `usage --json` (`exit 0`) strictly over the controlled loopback SOCKS5 proxy.
