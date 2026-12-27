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
| ~~Replay protection (seq is carried, not enforced)~~ **Resolved (P2-16)**: protocol v3 `InputEvent.seq`, per-connection window, key/button UP exempt; loopback-tested only, no two-PC run | Resolved | audit §12 P2, threat model §4/§6 |
| Return-to-local cursor re-entry | Not implemented | audit §12 P2 |
| DPI/scale-corrected mapping (proportional only today) | Partial | audit §4 |
| Topology drag-and-drop editor (view is read-only) | Not implemented | audit §4 |
| System tray | Not implemented (orphan `TrayMenu.ts` removed 2026-12-17) | D-12 resolved; feature = P2-15 |
| Transfer history persist; cancel of an *outgoing* transfer | **Done 2026-12-17** — history written to `transfer_history.json` on state transitions (in-flight records load as Failed); `cancelTransfer` RPC/preload/UI with `peerNotified` honesty flag | D-18 resolved (no two-instance cancel test — RPC-level only) |
| Clipboard **image** sync | Read path fixed 2026-12-17 (CF_DIB → PNG via `dib_to_png`, synthetic tests only); **but no local clipboard watcher — local→remote sync never fires on its own (D-20)**; paletted (1/4/8 bpp) DIBs still rejected by name | D-13 resolved / D-20 open |
| Local→remote clipboard sync (text too) | Not implemented end to end — only the manual "Send clipboard" button pushes; `clipboardRead` RPC has no caller | D-20 |
| `cursor_scoped` clipboard mode | Not implemented — option removed from UI; backend normalizes to global with a warning (no silent no-op) | D-17 resolved |
| Settings `auto_reconnect` | No checkbox in UI (reconnect policy is P2-17); field kept in the schema for `settings.json` compatibility | D-11 resolved |
| Settings `launch_at_start` / `quick_drop_enabled` | Wired: persisted via `setGeneralSettings`, drop zone gated, OS start-up entry applied + read back | D-11 resolved (unit-tested; not verified on real hardware) |
| `HOST_VISIBILITY` flag / design note | Design note moved to `docs/` with a status block: requirement unreachable by design (TLS pin gate) — **doc fixed (D-05)**; reachable gap still open: `inboundRejected` carries no fingerprint/device name, so no re-pairing flow | D-05 resolved / feature gap open |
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

- **bincode is unmaintained** (RUSTSEC-2025-0141) — it *is* the frozen bincode wire
  format (protocol v3 since P2-16); replacing it is a protocol change, not a patch. Documented ignore in `deny.toml`.
- **8 moderate npm dev-dependency advisories remain, all rooted in a single `glob@7`
  advisory** (GHSA-c6wh-w8c3-cv3g), reached only through `temp@0.9.4 → rimraf@2.6.3`
  inside `electron-winstaller` — the Squirrel.Windows packaging path, which myMouse never
  executes (its only Windows target is NSIS). `temp` is abandoned at 0.9.4 and still pins
  `rimraf ~2.6`, so no upstream fix exists; force-overriding `glob`/`rimraf` to patched
  majors would break their callback APIs, so this is a documented acceptance, not an
  oversight. The other **14 of the original 22** findings were cleared on 2026-12-15 by
  major bumps without `--force` — electron-builder 24→26.18.1, vitest 2→5.1.2, vite
  5→8.4.3, @vitejs/plugin-react 4→6.3.1 — plus scoped `overrides` (`@electron/asar`
  3→4.3.4, `tar` 7→8.1.8, `minimatch` 9/10→11.0.13), each step re-verified with the full
  suite (vitest 112, `tsc`+vite build, NSIS dist + `verify.ps1`, two-instance smoke — all
  exit 0). **Production dependencies: 0 vulnerabilities** (`npm audit --omit=dev` exit 0).
  Tracked as D-19 / §12 8b.
- **Clippy is warn-only** — a dead-code backlog exists; `-D warnings` is not yet enabled
  (audit §7).

## 5. Environment constraints of the current host

- No Swift toolchain · no Android emulator/device · no second PC · no signing keys ·
  no GitHub remote execution yet (audit §12 has the full open list).
