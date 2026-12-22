# Runtime Chain and Lifecycle

Maintainer: `A001`. Current module entry points are listed in [AGENTS.md](AGENTS.md). Host-specific addresses and ports live only in the local ignored mapping file, never in shared docs.

```mermaid
flowchart LR
    U[Control Panel] --> W[Rust Worker Thread]
    W --> P[Native Rust Control Core]
    P --> F[Isolated Firefox]
    P --> M[Dedicated Mihomo]
    P --> G[Antigravity App + Network Hook]
    P --> L[Langpack Host]
    L --> G
    G --> M
    F --> M
    W --> A[Token-Protected Local Monitor API]
    A --> M
    M -->|Selected Proxy YAML Profile| E[Dedicated Proxy Exit]
```

The diagram shows the current chain where the desktop App and isolated Firefox share the dedicated Mihomo core. Processes start from the saved and applied configuration without silent fallback. The langpack host attaches to the controlled App over its loopback debugging endpoint and modifies only UI display strings (and, when enabled, mounts the isolated Shadow DOM usage capsule). The monitoring client disables system proxy settings and redirects and talks only to the local API; business traffic and monitoring traffic never share the same path.

## Startup

The panel calls the [native control core](../../settings/src/control.rs) in-process from a background worker thread. State-mutating actions and settings writes share `.local/control.lock`; the panel also holds `panel.lock` to prevent multiple control windows from managing the same workspace. The shared Rust settings library reads local `config.toml` directly and exports runtime snapshots to the langpack host, removing all external PowerShell glue layers.

[control_core.rs](../../settings/src/control_core.rs) first verifies any recorded core's executable path, creation timestamp, and active configuration fingerprint; only a live process matching the saved selection is reused. Before starting a new core, it checks for unmanaged cores and all project listeners, validates required structure, file fingerprint policy, and static Mihomo parsing, writes a content-addressed private runtime copy, and prepares a random API token. Identity metadata is persisted before publishing the PID; listener ownership and authenticated API nodes are then verified. A process without a valid identity record is never adopted. Failure cleanup targets only the newly launched core whose identity was verified.

Isolated Firefox launches with `-no-remote -profile` using the registered profile selection without copying legacy user accounts. Because the Firefox launcher stub may exit and hand off to the real process, the core enumerates exact executable path, profile path, and window ownership and records the creation timestamp rather than trusting the launcher PID alone. Current registration, historical records, and runtime snapshots together protect active legacy profiles, and any unrecorded Firefox instance blocks duplicate startup.

Before launching the App, the core checks the configured executable and component layout, enforces the configured `off` / `warn` / `strict` integrity policy on fingerprint changes, synchronizes proxy ports, and passes a random loopback debugging port. It records PID, executable path, and creation timestamp, accepts only owned listeners, confirms the proxy module is loaded, and then starts the langpack host per shared settings. Neither the App nor the langpack host inherits control command handles. The App retains its original user data without migrating shared credentials.

## Monitoring

The [Rust worker backend](../../gui/src/backend.rs) polls according to `[monitor]` settings; defaults are roughly every 5 seconds for status and every 1 second for metrics, reloadable at runtime. Serialized actions can stretch actual sampling intervals. Throughput rates are computed from cumulative byte deltas divided by elapsed wall-clock time; baselines reset if the core PID changes or counters regress. Charts retain 60 samples, so changing the sampling interval means the window is no longer strictly one minute.

The `api_ready` flag reflects verified listener ownership and token file presence, not confirmed token authentication; actual API reads may still fail. On disconnect, stale metrics are cleared and reconnection is retried. The core version is refreshed when the core PID changes. Action log entries are retained in memory for the current panel session only.

## Shutdown and Failure Handling

The App exits gracefully via its verified loopback browser debugging interface, waiting for state persistence and child process exit before stopping the langpack host. Firefox receives a graceful close request and waits according to configured timeouts; if it remains open, an error is returned and the dedicated core stays running. Any surviving project App child process or Firefox process matching a registered or historical profile path blocks stopping the core, even when its PID is unrecorded.

Core termination verifies PID, executable path, and creation timestamp before stopping. When `config.toml` is corrupt or paths/ports were modified while processes run, the prior runtime snapshot continues governing live processes while newly requested values wait for a controlled restart. Closing the panel ends only monitoring and the GUI event loop; closing is blocked while an action is in flight. If an external helper call times out, only that call is cancelled without claiming the app recovered; timeout durations come from `[lifecycle]`.

Status fields, error codes, and guard definitions are documented in [control-interface.md](control-interface.md). As a known limitation, the local API token is currently passed via the core's startup arguments, meaning another process running as the same OS user can inspect it in the command line; this does not provide same-user OS security isolation.
