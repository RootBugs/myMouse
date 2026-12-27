# myMouse — Feature verification matrix

**Date:** 2026-12-15 · **Commit:** `1cf07ca` (branch `bot/integrated`) · **Host:** Windows x64,
JDK 21, Android SDK (platforms 34/35), Rust 1.100.0, Node 26.12

This matrix is the single place that says, per feature, **what has actually been proven and
how**. It uses the three-state model required by the project rules — no row may claim more
than its evidence:

| State | Meaning |
|---|---|
| **Implemented** | The code exists and is reachable (no placeholder presented as real). |
| **Tested (controlled)** | A command was run **on this host** and passed: unit/integration test, build, or the loopback two-instance harness. |
| **Hardware-verified** | Exercised on **separate physical devices** (two PCs, phone, Mac). |
| **Not implemented** | The feature does not exist in the tree. |

> **Honest headline: no row in this matrix is Hardware-verified.** Everything labeled
> *Tested* was proven on **one host**, most of it with **two loopback processes**
> (the harness in `scripts/smoke-two-instances.ps1` / `tests/clipboard_file_two_instance.rs`).
> See `docs/audit/INITIAL_AUDIT.md` for the full defect log behind these numbers.

## Evidence commands (all re-run 2026-12-15 at `b8fb6cf`…`1cf07ca`)

| Suite | Command | Result |
|---|---|---|
| Backend | `cargo test --manifest-path myMouse/backend/Cargo.toml --locked` | **163 pass** (159 unit + 4 integration) |
| Protocol | `cargo test --manifest-path myMouse/shared/protocol/Cargo.toml --locked` | **12 pass** |
| Android bridge (Rust) | `cargo test --manifest-path myMouse/shared/android-bridge/Cargo.toml --locked` | **34 pass** |
| Desktop (TS/React) | `npm ci && npm run test:ci` | **112 pass** (11 files) |
| Desktop build | `npm run build` (`tsc --noEmit` + vite + electron tsconfig) | **exit 0** |
| Android app | `.\gradlew.bat assembleDebug testDebugUnitTest` | **BUILD SUCCESSFUL**, APK ≈ 16.3 MB, **13 JVM tests pass** |
| Loopback harness | `npm run smoke` (two backend instances, pinned TLS, 127.0.0.1) | **OK** |
| Installer | `npm run dist` (cargo release + electron-builder NSIS) | **OK** |
| Lint | `cargo fmt --check` ×3 / `cargo clippy --all-targets` ×3 | **fmt exit 0** (fixed D-06) / **clippy exit 0** (warn-only backlog, audit §7) |
| Supply chain | `cargo deny … check` ×3 / `npm audit --omit=dev` | **all ok** / **0 production vulnerabilities** |

## Feature matrix

### Core KVM (Windows ↔ Windows)

| Feature | Implemented | Tested (controlled) | Hardware-verified | Evidence / gap |
|---|---|---|---|---|
| mDNS discovery (`_mymouse._tcp`) | ✅ | ⚠️ loopback only | ❌ | `discovery.rs` unit tests; **no two-PC discovery run** (D-09-era docs corrected) |
| Pairing + trust store (code + fingerprint pin) | ✅ | ✅ | ❌ | `pairing.rs`/`trust.rs` unit tests, two-instance pairing in harness |
| Mutual TLS 1.3 transport, pinned certs, no unpinned fallback | ✅ | ✅ loopback | ❌ | `transport.rs` tests + `clipboard_file_two_instance.rs` over real TLS on 127.0.0.1 |
| Input injection (mouse/keyboard, `SendInput`) | ✅ | ⚠️ unit-level | ❌ | 150-test suite; **hardware `SendInput` release untested** (README limitation) |
| Emergency stop (F2) + fail-closed persistence | ✅ | ✅ | ❌ | `persist_input_stopped` tests; D-14 made failures visible (`persisted` flag) |
| Peer-liveness watchdog (1 Hz heartbeat, 3 s → release + `inputLost`) | ✅ | ✅ unit-tested | ❌ | implemented + unit-tested; **real silent-peer interruption not field-tested** |
| Input anti-replay (P2-16, protocol v3 `seq`) | ✅ | ✅ unit-tested (loopback) | ❌ | per-connection window `network.rs::accept_input_sequence` (replay/stale → `inputRejected`, key/button UP exempt, window dies with connection); 3 backend tests + protocol round-trip/i64-guard + Kotlin `SessionRegistry.nextInputSeq()`; `compileDebugKotlin` exit 0; **no two-PC hardware replay run** — TLS 1.3 already blocks on-wire MITM replay, this is app-layer defense-in-depth |
| Clipboard sync (text, size bounds, loop prevention) | ✅ | ✅ loopback | ❌ | `clipboard_file_two_instance.rs`; `applied` now reports the real OS write (D-14); **push is manual-button only — no watcher (D-20)** |
| Clipboard image sync | ✅ read path (text/PNG/CF_DIB → PNG) | ⚠️ synthetic DIB bytes only | ❌ | D-13: `dib_to_png` + 5 unit tests (24-bit bottom-up, 32-bit top-down, V4 alpha, 5:5:5/5:6:5, named rejections); **no real-clipboard test, no watcher (D-20)** |
| Local→remote clipboard watcher | ❌ | ❌ | ❌ | D-20: `clipboardRead` RPC has zero callers; no `AddClipboardFormatListener`/poll anywhere — only the manual "Send clipboard" button (text) |
| File transfer (offer→accept→chunks→SHA-256) | ✅ | ✅ loopback | ❌ | two-instance test incl. failure paths |
| Transfer history persist + outgoing cancel (D-18) | ✅ | ✅ unit + RPC-level | ❌ | history in `transfer_history.json` (restart test, corrupt-file test); `cancelTransfer` routing test pins the message to the transfer's peer; vitest 131 covers the button + honesty flags — **no two-instance cancel run** |
| Topology adjacency + one-peer edge handoff | ✅ | ✅ unit-tested | ❌ | `layout.rs` tests; **no live cursor crossing on real multi-monitor setup** |
| Return-to-local re-entry / DPI compensation | ❌ | ❌ | ❌ | not implemented (§12 P2) |
| Reconnect policy / measured reconnect time | ⚠️ | ❌ | ❌ | heartbeat exists; reconnect time **unmeasured**, no backoff policy |

### Desktop app (Electron)

| Feature | Implemented | Tested (controlled) | Hardware-verified | Evidence / gap |
|---|---|---|---|---|
| Control UI (React) | ✅ | ✅ 131 tests | ❌ | vitest suite |
| JSON-RPC over local IPC + input validation | ✅ | ✅ | ❌ | `ipcValidation` tests; `preload.test.ts` (131 vitest total after D-18) |
| Settings persistence (clipboard / file transfer) | ✅ | ✅ | ❌ | D-14: responses now carry `persisted`, failures logged |
| Settings: `launch_at_start` / `quick_drop_enabled` | ✅ | ✅ unit-tested | ❌ | D-11: `setGeneralSettings` RPC persists; drop zone gated; OS start-up entry applied in main + read back (`launch_at_start_applied`) — synthetic/unit only, not on real hardware |
| Settings: `auto_reconnect` | ❌ | ❌ | ❌ | D-11: checkbox removed (reconnect = P2-17); field kept for schema compat |
| Clipboard mode `cursor_scoped` | ❌ | ✅ normalization tested | ❌ | D-17: option removed from UI; backend warns + forces global (no silent no-op) |
| System tray | ❌ | ❌ | ❌ | orphan `TrayMenu.ts` removed 2026-12-17 (D-12); feature itself is P2-15 |
| Drag-and-drop topology editor | ❌ | ❌ | ❌ | layout view renders state, is not an editor |

### Platforms

| Feature | Implemented | Tested (controlled) | Hardware-verified | Evidence / gap |
|---|---|---|---|---|
| Android: pinned-TLS bridge + pairing UI | ✅ | ✅ build + 13 JVM tests | ❌ | APK builds; **no emulator/device run**, UniFFI native lib not built |
| Android: default port | ✅ | ✅ | ❌ | D-10 fixed: 45552 → 24800 (all paths incl. QR fallback) |
| Android: remote screen / input | ⚠️ scaffold | ❌ | ❌ | placeholder; accessibility service scaffolding only |
| macOS: app scaffold (Swift) | ⚠️ scaffold | ❌ | ❌ | D-16 fixed (no fake trust write); **no `swift build` here** — no Swift toolchain on this host; CI job informational |
| macOS: real transport | ❌ | ❌ | ❌ | `Transport.swift` throws |
| Code signing / notarization | ❌ | ❌ | ❌ | no credentials; builds are unsigned |

### Release engineering

| Feature | Implemented | Tested (controlled) | Hardware-verified | Evidence / gap |
|---|---|---|---|---|
| Clean-clone build (no machine-specific config) | ✅ | ✅ | n/a | D-01: fresh `CARGO_TARGET_DIR` + gnu/msvc targets tested; no tracked `.cargo/config.toml` |
| NSIS installer + artifact validation | ✅ | ✅ | ❌ | `npm run dist` OK; CI validates sizes/paths |
| CI (7 jobs incl. supply-chain gates) | ✅ | ⚠️ locally-verified commands | n/a | every command in `.github/workflows/ci.yml` was run on this host; **the workflow itself has not executed on GitHub yet** |
| macOS CI build | ⚠️ present | ❌ | n/a | `continue-on-error` until observed green → then required-once-available |

## Maintenance rule

Update this file in the **same commit** that changes a row's state, and never upgrade a row
without new evidence (a passing command here, or a field test on real hardware). When a row
becomes Hardware-verified, record the date, the devices, and the exact steps in the Evidence
column — that is the only way a row may move to the third state.
