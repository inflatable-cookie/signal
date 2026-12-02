# Demo Coverage Matrix

Status: active
Updated: 2026-12-02

## Purpose

Freeze the first repo-owned crate-to-demo inventory for the active Signal
workspace without overclaiming live demo coverage before `g09.012` and
`g09.013` land.

## Current posture

- live official demo manifests:
  - `signal.demo.plugin.sandbox-lifecycle`
  - `signal.demo.plugin.capability-browser`
  - `signal.demo.runtime.recovery-inspector`
  - `signal.demo.runtime.supervisor-boundary-companion`
  - `signal.demo.host.local-server-compare`
  - `signal.demo.macos.au-coreaudio-boundary`
  - `signal.demo.linux.lv2-backend-boundary`
  - `signal.demo.graph.execution-inspector`
  - `signal.demo.dsp.processing-lab`
  - `signal.demo.analysis.feature-inspector`
- shared substrate is frozen under `demos/`
- every active workspace crate is mapped to a live demo manifest or an
  explicit planned or deferred demo surface
- historical `g09` logs and batch cards may still reference pre-Bun runner
  paths; the live authority is the current `demo:*` Effigy tasks plus the files
  under `demos/`

## Live surfaces

- `signal.demo.plugin.sandbox-lifecycle`
  - crates: `signal-plugin-sandbox`, `signal-ipc`
  - launch: `effigy demo:plugin-sandbox-lifecycle`
- `signal.demo.plugin.capability-browser`
  - crates: `signal-plugin`, `signal-plugin-clap`, `signal-plugin-vst3`,
    `signal-plugin-au`, `signal-plugin-lv2`, `signal-host-local`,
    `signal-host-server`
  - launch: `effigy demo:plugin-capability-browser`
- `signal.demo.runtime.recovery-inspector`
  - crates: `signal-runtime`
  - launch: `effigy demo:runtime-recovery-inspector`
- `signal.demo.runtime.supervisor-boundary-companion`
  - crates: `signal-supervisor-tools`
  - launch: `effigy demo:supervisor-runtime-boundary-companion`
- `signal.demo.host.local-server-compare`
  - crates: `signal-host-local`, `signal-host-server`
  - launch: `effigy demo:local-server-host-comparison`
- `signal.demo.macos.au-coreaudio-boundary`
  - crates: `signal-plugin-au`
  - launch: `effigy demo:macos-au-coreaudio-boundary`
- `signal.demo.linux.lv2-backend-boundary`
  - crates: `signal-plugin-lv2`
  - launch: `effigy demo:linux-lv2-and-backend-boundary`
- `signal.demo.graph.execution-inspector`
  - crates: `signal-primitives`, `signal-graph`
  - launch: `effigy demo:graph-execution-inspector`
- `signal.demo.dsp.processing-lab`
  - crates: `signal-dsp`, `signal-dsp-resample`, `signal-dsp-spectral`
  - launch: `effigy demo:dsp-processing-lab`
- `signal.demo.analysis.feature-inspector`
  - crates: `signal-analysis`, `signal-analysis-character`,
    `signal-analysis-embed`, `signal-analysis-loudness`,
    `signal-analysis-rhythm`, `signal-analysis-tonal`
  - launch: `effigy demo:analysis-feature-inspector`

## Deferred surfaces

- `signal.demo.hardware.topology-diagnostics`
  - deferred because its runner requires the removed `signal-host-server`
    crate; no live Effigy task launches it
  - existing receipt and rendered view remain historical evidence

## g09.015 closeout note

- `signal.demo.plugin.capability-browser` is now live
- interactive terminal runs prefer real system plugin roots
- browser launch roots now use exact per-plugin bundle/library paths instead of
  broad directory roots
- local browser buttons are now recovered through bounded per-plugin exact-root
  local probes rather than one fragile broad local scan
- the browser now surfaces local/server availability and bounded launch status
  directly in the UI rather than leaving those signals buried in raw JSON
- the interactive plugin browser now prefers bounded local-first macOS
  inventory and bounded exact-root scan batches so real machine scans stay
  usable when some installed plugins misbehave
- the analysis feature inspector now includes a rendered companion view so the
  analysis family is no longer receipt-only
- the graph execution inspector now includes a rendered companion view so the
  graph family is no longer receipt-only
- the DSP processing lab now includes a rendered companion view so the DSP
  family is no longer receipt-only
- the runtime recovery inspector now includes a rendered companion view so the
  runtime family is no longer receipt-only at the operator layer
- the runtime supervisor boundary companion now includes a rendered companion
  view so the runtime family no longer has a receipt-only supervisor companion
- the former hardware topology diagnostics surface gained a rendered companion
  view; it is now deferred and its proof is historical
- the local-versus-server host comparison surface now includes a rendered
  companion view so the host family is no longer receipt-only
- the sandbox lifecycle surface now includes a rendered companion view so the
  dedicated plugin lifecycle proof no longer remains receipt-only
- the macOS AU/CoreAudio and Linux LV2/backend platform surfaces now include
  rendered companion views, so the remaining platform-boundary gaps are no
  longer receipt-only
- at g09.015, the operator-visible demo lane covered the active crate set
  through installed-plugin browsing, bounded plugin interaction, and rendered
  companions; hardware topology proof is now deferred after its server-host
  dependency was removed
- the official non-interactive proof task uses one bounded fixture-backed scan
  so browser validation does not depend on arbitrary installed plugins being
  safe or fast to introspect

## Deferred After g09

- `signal.demo.hardware.topology-diagnostics` is deferred because its runner
  requires the removed `signal-host-server` crate; its receipt and rendered
  view remain historical evidence

## Working rule

- do not mark a crate as live-covered until a manifest in `demos/manifests/`
  claims it
- do not widen the matrix into ad hoc product shells
- if a crate moves milestones or surfaces, update this file and
  `demos/coverage-matrix.json` together
