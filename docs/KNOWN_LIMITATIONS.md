# myMouse — Known limitations

**Date:** 2026-12-15 · **Commit:** `b709682` (branch `bot/integrated`)

This document lists what myMouse **does not do or has not proven**, on purpose: it is the
honest counterpart to the feature list. Every item is either tracked in
`docs/audit/INITIAL_AUDIT.md` (defect IDs D-xx / plan §12) or explicitly out of scope.
When an item closes, it is removed here **in the same commit**, with its evidence.

Companion documents: `docs/testing/FEATURE_VERIFICATION_MATRIX.md` (per-feature three-state
evidence), `docs/security/THREAT_MODEL.md` (security gaps), `docs/audit/INITIAL_AUDIT.md`
(full defect log).

## 1. Verification limits (the most important section)

- **No row of the feature matrix is hardware-verified.** All passing evidence comes from
  **one Windows host**, mostly with **two loopback instances** (`127.0.0.1`, pinned TLS).
  Real two-PC operation — mDNS across hosts, real NICs, NDI-grade network conditions — has
  never been run.
- **Android:** the APK builds and 13 JVM tests pass, but there is **no emulator or device
  run**; the UniFFI native library is not built into the app yet.
- **macOS:** this host has no Swift toolchain, so the Swift code is **never compiled here**;
  the CI macOS job is informational (`continue-on-error`) until first observed green.
- **The GitHub Actions workflow itself has never executed on GitHub.** Every command inside
  it was verified locally; the YAML is unproven until the first push.
- **Emergency-stop / watchdog hardware paths:** logic is unit-tested, but the real
  `SendInput` release of held keys on a second machine has never been exercised.

## 2. Functional gaps (code missing or incomplete)

| Gap | Status | Tracked |
|---|---|---|
| Screen streaming (any platform) | Not implemented | audit §5 |
| Replay protection (seq is carried, not enforced) | Not implemented | audit §12 P2, threat model §4 |
| Return-to-local cursor re-entry | Not implemented | audit §12 P2 |
| DPI/scale-corrected mapping (proportional only today) | Partial | audit §4 |
| Topology drag-and-drop editor (view is read-only) | Not implemented | audit §4 |
| System tray (orphan `TrayMenu.ts` only) | Not implemented | D-12 |
| Transfer history UI; cancel of an *outgoing* transfer | Not implemented | D-18 |
| Clipboard **image** sync | PNG-only; CF_DIB read is a no-op | D-13 |
| `cursor_scoped` clipboard mode | Setting exists; mode is a no-op | D-17 |
| Settings `auto_reconnect` / `launch_at_start` / `quick_drop_enabled` | Persist but nothing reads them | D-11 |
| `HOST_VISIBILITY` flag | Set but unreachable in logic | D-05 |
| Connection diagnostics / measured reconnect time | Heartbeat exists; reconnect time unmeasured, no backoff | audit §4 |
| Protocol fuzzing; cross-language (Swift) codec | Not implemented (Rust↔Kotlin golden vectors exist) | audit §5 |

## 3. Platform / release limitations

- **Unsigned builds.** No code-signing or notarization credentials exist yet: Windows
  SmartScreen and macOS Gatekeeper will warn. Users must verify checksums out-of-band
  (threat model §4, T6 row).
- **Windows-only core.** The backend's input injection and clipboard code is Win32; other
  OS targets are stubs (`clipboard::os` non-Windows returns `None`/`false`).
- **Android app is a pairing/bridge shell** — remote screen and input are scaffolding
  (accessibility service not implemented).
- **macOS app is a scaffold** — `Transport.swift` throws; pairing was fixed (D-16) but is
  untested (no toolchain).

## 4. Supply-chain / dependency limitations

- **bincode is unmaintained** (RUSTSEC-2025-0141) — it *is* the frozen protocol-v2 wire
  format; replacing it is a protocol change, not a patch. Documented ignore in `deny.toml`.
- **22 npm dev-dependency advisories** (3 critical, 8 high, 11 moderate) remain in
  build/test tooling (electron-builder chain, vite, vitest, cross-spawn) and need major
  version bumps. **Production dependencies: 0 vulnerabilities.** Tracked as D-19 / §12 8b.
- **Clippy is warn-only** — a dead-code backlog exists; `-D warnings` is not yet enabled
  (audit §7).

## 5. Environment constraints of the current host

- No Swift toolchain · no Android emulator/device · no second PC · no signing keys ·
  no GitHub remote execution yet (audit §12 has the full open list).
