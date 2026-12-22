# Third-Party Notices

This repository (`antigravity-grsh-launcher`) is licensed under the MIT License (see `LICENSE`).
It incorporates selected concepts, protocol schemas, and parser logic adapted from the following open-source projects, and interfaces at runtime with user-supplied external components that are **not** bundled in this repository or in public GitHub Releases.

---

## 1. Embedded / Adapted Open-Source Logic

### VibeBar (`v0.1.18`)
- License: MIT License
- Copyright (c) 2026 VibeBar Contributors
- Usage: Reference telemetry aggregation ideas and local ledger design inspirations in `script/usage/`.

### antigravity-context-intelligence (`v1.5.4`)
- License: MIT License
- Copyright (c) 2026 souhhcong
- Usage: Protobuf field decoding, `agy usage --json` quota bucket classification (`gemini` / `3p`), and sentinel filtering logic adapted in `script/usage/` and `settings/src/control_usage.rs`.

---

## 2. Optional Bundled Font Asset (`gui/assets/fonts/`)

### Sarasa Gothic / Sarasa UI SC (`v1.0.44`)
- Upstream: [be5invis/Sarasa-Gothic](https://github.com/be5invis/Sarasa-Gothic) (`v1.0.44`)
- License: **SIL Open Font License 1.1 (`SIL OFL 1.1`)** — full license text included verbatim at `gui/assets/fonts/OFL-Sarasa.txt`.
- Copyright (c) 2015-2025, Renzhi Li (aka. Belleve Invis); portions Copyright The Inter Project Authors, Adobe Systems Incorporated (Reserved Font Name `'Source'`), and Google Inc.
- Bundled assets: unmodified `SarasaUiSC-Regular.ttf`, `SarasaUiSC-SemiBold.ttf`, and `SarasaUiSC-Bold.ttf` losslessly gzip-compressed (see `gui/assets/fonts/NOTICE.txt` for exact source byte counts and SHA-256 digests).
- **Lightweight build option**: Compile with `--no-default-features` to disable `bundled-fonts` and fall back to installed Windows UI fonts (`Noto Sans SC` / `Microsoft YaHei UI` / `Segoe UI`).

---

## 3. External Runtime Components (NOT Redistributed Here)

The launcher manages external third-party runtimes placed by the user (or fetched from official upstream releases with SHA-256 verification) inside the ignored `runtime/` directory:

- **Google Antigravity Desktop & CLI (`agy.exe`)**: Proprietary software by Google LLC. Not redistributed.
- **mihomo**: Licensed under GNU GPLv3 (`MetaCubeX/mihomo`). Invoked as a separate external executable only; not linked or redistributed here.
- **Node.js**: Licensed under the MIT License. External runtime binary; not redistributed here.
- **Mozilla Firefox**: Licensed under MPL-2.0. Optional external isolated browser; only this project's own hardening policy template (`templates/firefox/policies.json`) is included in source.
- **Third-party proxy hook / language pack components**: Governed by their respective upstream licenses; not redistributed here.
