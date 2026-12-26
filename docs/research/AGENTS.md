# Reference Sources and Version Registry Rules

- Purpose: Track versions, sources, licensing boundaries, and applicability of external materials and upstream snapshots.
- Scope and naming: Baselines and provenance summaries live in [upstream-baselines.md](upstream-baselines.md); each research brief uses one topic per file.
- Maintainer and mutability: Maintained by `A001`; new versions create new read-only snapshots rather than overwriting old ones.
- Registered in: [index.md](../index.md).

[upstream-baselines.md](upstream-baselines.md) is the current research hub. Reference links must pin a release tag or full commit SHA; "latest" applies only to the recorded date.

Fetching source code and reusing source code carry distinct license obligations. Upstream README compatibility claims do not prove exact version combinations work locally, and a source archive hash cannot stand in for a deployed DLL hash.

Existing `sources/` entries are read-only upstream snapshots. Never write project patches, build outputs, credentials, or session data into snapshots, their junction targets, or raw download directories.

Record source URL, tag/commit, acquisition UTC timestamp, archive hash, safe-extraction check, license evidence, scope, selection rationale, and gaps. If an acquisition UTC timestamp was not retained, state that explicitly rather than substituting release or commit timestamps.

- [account-switching-and-components.md](account-switching-and-components.md): Account-switching and component integration candidates (not deployed state).
- [ghost-isolation-test.md](ghost-isolation-test.md): Pinned artifact, control-session blocker, and cleanup record (`not run` network checks remain open).
- [soft-router-and-tun-routing.md](soft-router-and-tun-routing.md): `hypothesis` community reference on soft-router and local TUN rule structures.
- [cache-keepalive-audit.md](cache-keepalive-audit.md): Strictly read-only static audit of five cache-keepalive reference repositories.
- [portable-home-analysis.md](portable-home-analysis.md): Desktop and CLI path/credential resolution analysis for portable home isolation.
- [perf-memory-and-ecosystem-audit.md](perf-memory-and-ecosystem-audit.md): `v0.8.1` live performance/memory bottleneck audit, read-only `Ray-lea/Argus` (`AGPL-3.0`) and `xy-tuoren/agy-family` (`MIT`) audits, Rust/GPUI/Node optimization notes, and empirical `Pro` quota calibration.
