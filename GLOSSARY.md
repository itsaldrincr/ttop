# Glossary

## architecture

**probe**: The headless sampling subcommand (ttop probe) that reads local OS and GPU metrics and streams snapshots over stdin/stdout (or emits one frame with --once); launched on demand over SSH while ttop is open and exits on EOF.
_Avoid_: agent, daemon, exporter, collector-service, sidecar

**transport**: The network-plumbing crate (ttop-transport) managing SSH probe lifecycles, JSONL framing, reconnection, sampling-tier switching, confirmed signal dispatch, and seed loading, separated from ttop-core and the TUI.
_Avoid_: network layer, ssh-manager, rpc-client

## surface

**detail**: The focused single-machine btop-style screen in ttop showing per-core CPU, memory and pressure, every GPU and NPU, disk I/O and mounts, and the searchable, sortable, killable process table alongside the fleet strip.
_Avoid_: host view, machine tab, full view, drilldown

**fleet strip**: The compact always-visible bar or panel rendered inside the detail screen showing live system resource summaries for the other fleet machines so fleet-wide awareness stays visible while inspecting one machine.
_Avoid_: sidebar, status bar, mini-overview, ticker

**overview**: The top-level ttop screen: one row per machine (state, CPU and its history, memory, GPU, disk, network, top process), and below them the busiest processes across all machines, with navigation into any machine's detail view.
_Avoid_: dashboard, grid, home screen, summary tab

**ttop**: The single Rust binary providing both the multi-machine terminal UI (ttop) and the headless collector (ttop probe) for monitoring fleet CPU, GPU, disk, memory, and processes with confirmed PID killing.
_Avoid_: fleettop, ftop, fmon, monitor-daemon

## telemetry

**sampling tier**: The adaptive rate and depth a probe uses for a machine: summary (2.5 s tick by default, set in [sampling]; host totals plus the top 5 processes; for unfocused machines) or full (1 s tick, per-core CPU and the complete process table, only for the machine in detail).
_Avoid_: poll mode, throttle level, detail flag

**seed**: The machine list ttop starts from, with how to reach each and any last known reading, so overview and fleet strip fill before live SSH probes connect. It comes from the config file's [[machine]] tables.
_Avoid_: cache, bootstrap-state, fallback-metrics

**snapshot**: One timestamped, self-contained reading frame emitted by a probe carrying CPU, memory, GPU/NPU, disk, network, and credential-masked process entries at the machine's current sampling tier.
_Avoid_: sample, payload, packet, metric-blob, reading-row
