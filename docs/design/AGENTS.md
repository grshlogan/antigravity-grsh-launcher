# UI Design and Asset Rules

- Purpose: Maintain interaction constraints and visual asset ownership for the control panel.
- Instances and naming: Design themes use descriptive names; create asset directories only when real assets exist and register their source.
- Writer and mutability: `A001` maintains design rules and global entry points; `A002` owns Figma designs, control panel implementation, and UI behavior updates; completed design review conclusions are recorded separately and never overwritten.
- Index location: [docs/index.md](../index.md).

Panel layout follows the existing [GPUI-KIT view](../../gui/src/panel.rs) and [dual-theme definitions](../../gui/src/theme.rs), documented in [panel-interaction.md](panel-interaction.md). Users focus on dedicated core health, throughput, telemetry, and action outcomes; the UI never displays proxy tokens or private credentials.

Design proposals are marked `Proposed`, and implemented behavior cites its source scope. Headless UI integration tests verify widget interactions, theme switching, and disabled guards, but cannot replace real proxy-chain tests or native desktop input acceptance. Disconnected state, in-flight operations, unrecorded processes, and port conflicts all require clear user feedback.

Do not copy old session screenshots or create empty asset directories. When adding images or prototypes, record owner document, generation method, and target version. Interaction changes align first with [docs/product/AGENTS.md](../product/AGENTS.md) and [control-interface.md](../architecture/control-interface.md).
