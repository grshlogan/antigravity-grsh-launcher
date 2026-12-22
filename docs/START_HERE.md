# Start Here

## Reading Order

1. Read the root [AGENTS.md](../AGENTS.md) to confirm objectives, safety constraints, and authorization scope.
2. Read [STATUS.md](STATUS.md); never infer currently verified capabilities from old chats or installed binaries alone.
3. Use [index.md](index.md) to locate the relevant subdirectory `AGENTS.md` and instance docs. Before resuming a standing identity, read [identity/AGENTS.md](identity/AGENTS.md) and its context file (`A001`: [A001-docarch-orchestrator.md](identity/A001-docarch-orchestrator.md), `A002`: [A002-gui-coding.md](identity/A002-gui-coding.md), `A003`: [A003-backend-coding.md](identity/A003-backend-coding.md)).
4. Before building or verifying, read [engineering/AGENTS.md](engineering/AGENTS.md). Before deployment or release work, read [plan/roadmap.md](plan/roadmap.md) and [product/acceptance-criteria.md](product/acceptance-criteria.md).

## Project Mapping

| Concept | Project Binding |
| --- | --- |
| Document language | English for the Git-tracked repository (`docs/`); synced Simplified Chinese mirror maintained outside Git at identical relative paths |
| Project identifier | `antigravity-grsh-launcher`; Windows native isolated proxy launcher, control panel, and local usage telemetry |
| Development platform | Windows single-OS workspace (MSVC Rust toolchain, Node.js, PowerShell); no Windows/WSL dual-OS governance layer |
| Human entry | [PROJECT_OVERVIEW.md](../PROJECT_OVERVIEW.md), [README.md](../README.md) |
| Agent entries | [AGENTS.md](../AGENTS.md), [CLAUDE.md](../CLAUDE.md) |
| Standing identities | `A001` (DocArch Orchestrator), `A002` (GUI Coding), `A003` (Backend Coding) — see [identity/AGENTS.md](identity/AGENTS.md) |
| Primary workflow | `A001` coordinates blocks and write boundaries; `A002`/`A003` implement inside their scopes; independent top-level sessions run reviews per round; no auto-bound external workflow |
| Product requirements | [product/AGENTS.md](product/AGENTS.md), [product/acceptance-criteria.md](product/acceptance-criteria.md) |
| Architecture & contracts | [architecture/AGENTS.md](architecture/AGENTS.md), [architecture/runtime-chain.md](architecture/runtime-chain.md), [architecture/control-interface.md](architecture/control-interface.md) |
| Phases & active plan | [plan/AGENTS.md](plan/AGENTS.md), [plan/roadmap.md](plan/roadmap.md) |
| Verification entry | [engineering/build-and-verify.md](engineering/build-and-verify.md) |
| Status & index owner | `A001` (DocArch Orchestrator); user confirms scope and final acceptance |
| Local workflow folders | `docs/tasks/` and `docs/handoff/` are local untracked workflow folders (never linked from Git-tracked docs) |
| Machine-local mappings | Ignored `.local/` directory holding machine paths, local ports, and controlled evidence locations |
| Git baseline | Git is initialized for the sanitized English open-source repository; `v0.7.4` and earlier deliveries were pre-Git milestones protected by SHA-256 manifests and backups |

## Documentation Layout Notes

`AGENTS.md`, `CLAUDE.md`, and `.gitignore` preserve tool-recognized filenames. Tracked documentation under `docs/` uses English, while all protocol status labels (`verified`, `planned`, `hypothesis`, `deprecated`, `PASS`, `BLOCKED`, `P0`–`P3`), Action names, configuration keys, and CLI flags remain identical across the English repo and the sibling Chinese mirror.

Historical files outside the published graph (such as `learn/`) are not linked here and must not have machine-specific paths copied into shared docs.

## Scope Confirmation

Reading or updating documentation does not authorize launching the App, signing in to accounts, installing hooks or language packs, enabling TUN, modifying the main proxy client, changing firewall rules, or mutating remote servers. Execution always follows explicit user authorization.
