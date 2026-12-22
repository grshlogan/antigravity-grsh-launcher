# App Installation and Recovery

Maintainer: `A001`. Applies to the official App `2.37.0` designated-directory installation performed on 2026-12-02 (later upgraded in place to `2.42.0` on 2026-12-19 with backup preserved in `backups/base-upgrade-20261219/`). Detailed local provenance records are maintained in the gitignored local mapping file.

## Installation Facts

The official Windows installer is NSIS and supports `/S /currentuser /D=<path>` (with `/D=` placed last). The historical install exited `0` with uninstall entries and shortcuts pointing to project `app/`.

This is a standard designated-directory install, not verified full portability. Component integration preserves the default user data location and existing sign-in state; the main executable and `app.asar` match official installer hashes. Do not infer that accounts or caches live inside the project directory solely from the executable path.

The official installer carried a `Valid / Google LLC` signature, whereas the extracted main executable reported `NotSigned`; provenance was verified by matching byte hashes against the signed installer payload. Never report the installer signature as a signature on the extracted binary.

## Recovery Preconditions and Steps

Run uninstall or repair only with user authorization. First verify the actual install path, version, process creation time, and vendor uninstall registry entry; never copy stale absolute paths. Back up configs, relevant registry keys, and shortcuts (locations tracked in the gitignored local mapping file).

After exiting the App gracefully, invoke the verified vendor uninstall entry. Check owners and full commands before cleaning any leftovers; never touch shared `.gemini` data, regular browsers, or unrelated applications.

Reinstall only from verified installers, checking exit code, install path, architecture, version, binary/resource hashes, and protocol handlers. Verify version compatibility before restoring data; after installation, re-verify login, proxy, and localization independently.

## Component Deployment and Recovery

The initial 2026-12-02 integration pinned `antigravity-proxy v2.6.11`, `antigravity-langpack v1.8.6`, and project Node `24.22.0` (later upgraded on 2026-12-19 to `v2.6.23 ide-lite` and `v1.13.0`; see [upstream-baselines.md](../research/upstream-baselines.md)). The network Hook adds only `app/version.dll` and `app/config.json` without modifying `app.asar`; built-in proxy UI patching, translation, and update checks remain disabled.

To recover, gracefully exit controlled App, langpack host, and Firefox, confirm zero leftover project processes, and restore backed-up files from the relevant backup manifest (`backups/app-integration-20261202-221501/manifest.json` for initial integration, or `backups/base-upgrade-20261219/` for the `2.42.0` upgrade). Verify ownership and backups before removing any DLL, proxy config, or langpack host. Never delete App user data, sign-in state, or shared account directories.

## Standalone CLI Used by External Plugins

On 2026-12-02, the plugin-downloaded `agy.exe` and its version marker were relocated into project `cli/` with user-level `AGY_PATH` pointing to the relocated binary (SHA-256 matched before and after; `--version` reported `1.5.22`, exit `0`). Close the calling plugin before relocating binaries; manual relocation means self-managed updates rather than automatic plugin updates.

To revert, exit the calling plugin and CLI, verify hashes against the migration record, move both files back to the original recorded directory, restore user-level `AGY_PATH` to its recorded prior value (empty, i.e., remove the variable), broadcast environment changes, and restart. Only the binary path changes; account directories remain untouched.
