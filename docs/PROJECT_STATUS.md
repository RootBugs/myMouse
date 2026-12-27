# myMouse — Project status

**Date:** 2026-12-15 · **Commit:** `b709682` · **Branch:** `bot/integrated` · **License:** Apache-2.0

## What this is

myMouse is a local-first, open-source software KVM: one machine injects keyboard/mouse input
into another over the LAN, with clipboard and file transfer, built on pinned mutual TLS 1.3.
It is developed independently — no dependency on, and no copied source/branding/protocol from,
any other KVM project.

## Where it stands (honest summary)

| Dimension | State |
|---|---|
| Core Windows↔Windows KVM (pairing, trust, TLS, input, clipboard, files) | **Implemented and tested in a controlled environment** (loopback two-instance harness + 150 backend / 11 protocol / 112 frontend / 34 bridge tests, all green 2026-12-15) |
| Hardware-verified | **None** — no two-PC, no device, no Mac run has ever happened (see `KNOWN_LIMITATIONS.md` §1) |
| Platforms | Windows: functional core · Android: builds, bridge tests pass, no device run · macOS: scaffold only, never compiled here |
| Release engineering | Clean-clone build verified (D-01), NSIS installer builds, CI workflow written (all commands locally verified — the workflow has not yet run on GitHub) |
| Security posture | Pinned mutual TLS, trust-before-Hello gate, fail-closed emergency stop, supply-chain gates (`deny.toml` + npm audit) green; threat model documented; input replay protection since P2-16/protocol v3 (2026-12-27, loopback-tested); **no code signing yet** |
| Open defects | Audit `docs/audit/INITIAL_AUDIT.md`: **D-20 open** (no clipboard watcher); D-19 partially open (dev-dep bumps); D-05/D-07/D-08/D-11/D-12/D-13/D-17/D-18 resolved |

## What was accomplished in this hardening effort (2026-12-15)

All on branch `bot/integrated`, each verified before commit:

| Commit | Item |
|---|---|
| `e5767a1` | Initial audit: D-01…D-18 with evidence + remediation plan (§12) |
| `4f8c59c` | **D-01** build determinism: rustls without aws-lc, no tracked `.cargo/config.toml`, 3-target build verified |
| `98587b0` | Docs: single `docs/` tree, corrected Android/gradlew claims, superseded banners |
| `c4297eb` | **D-04** LICENSE (Apache-2.0), `SECURITY.md`, ADR-0001 |
| `60fb013` | **D-10** Android default port 45552 → 24800 (all paths), bridge 34 tests + APK verified |
| `d8b9a00` | **D-16** macOS no longer writes a fake trust entry (uncompiled — no Swift toolchain) |
| `66be0a4` | **D-14** no silent failures: settings/stop/clipboard-write results surfaced (`persisted`, `applied`), test that encoded the bug corrected |
| `0560a3b` | **D-06** one mechanical `cargo fmt` pass — all three crates `--check` green |
| `7090e21` | **D-19** serde/serde_json/pin-project-lite security bumps (3 RUSTSEC vulns cleared), npm audit fix (prod vulns stay 0) |
| `1cf07ca` | **CI**: 7-job GitHub Actions workflow + `deny.toml` supply-chain gates + `license` fields; all gates verified green locally |
| `ce433a6` | **P1 9/10**: `FEATURE_VERIFICATION_MATRIX.md` (three-state) + `THREAT_MODEL.md` |
| `b709682` | **D-15**: `// SAFETY:` on all 18 `unsafe` sites; release-path `SendInput` short counts logged |
| `d271c47` | **Required docs**: `ARCHITECTURE.md`, `IMPLEMENTATION_ROADMAP.md`, `KNOWN_LIMITATIONS.md`, this file; superseded banners on the old limitations/roadmap docs |
| `079ffcc` | **P1 12**: Cargo workspace — one lock + one `target/`, all path references updated, full suite + deny + smoke + dist re-verified |
| `ee9f8d9` | **D-07**: benchmark re-run at HEAD — fresh dated numbers, real log paths, honest reconnect disclaimer kept |
| `c7ee32f` | **D-08**: superseded-status banners on the last 5 dated superpowers records (10/10 tree-wide verified) |
| `eafb66b` | **Open-source community files (Stream 5)**: `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `CHANGELOG.md` (19/19 hashes verified), `.github` issue+PR templates, `THIRD-PARTY-NOTICES.md`; `license: Apache-2.0` added to `package.json`; README documentation index + Node 26 prerequisite |
| `95e5e7f` | **P1 8b / D-19 (npm)**: dev-toolchain majors (electron-builder 26.18.1, vitest 5.1.2, vite 8.4.3, plugin-react 6.3.1) + scoped overrides — audit findings 22 → 8 moderate (0 high/critical; 1 root cause documented in KNOWN_LIMITATIONS §4); prod 0; full suite + NSIS dist + verify + smoke re-verified |
| `7d0e672` | **D-11/D-12/D-17**: `setGeneralSettings` RPC wires `quick_drop_enabled` (gates drop zone) + `launch_at_start` (OS login item applied/read back/re-synced); `auto_reconnect` checkbox removed; orphan `TrayMenu.ts` deleted; cursor-scoped removed from UI + backend normalizes to global with a warning; fresh-install `AppSettings` defaults fixed — backend 151, vitest 126/126, fmt/build/smoke/dist/verify all exit 0 |
| `3e57f9b` | **D-13**: `dib_to_png()` + `CF_DIB` fallback in `os::read()` (headers 40/108/124, 16/24/32 bpp, BI_RGB/BI_BITFIELDS, named rejections, 640 KB caps); new dep `png 0.18.1` (deny ×3 ok); 5 synthetic-buffer tests — backend **152 unit + 4 integ**, fmt/smoke/dist/verify exit 0; **new finding D-20** (no clipboard watcher — local→remote never fires) documented |
| `7df12ec` | **D-05**: `HOST_VISIBILITY_DESIGN.md` moved `backend/tests/` → `docs/` + dated status block (requirement unreachable by design — TLS pin gate; reachable `inboundRejected` gap stays open); audit + KNOWN_LIMITATIONS updated — doc-only, no code |
| `47b22af` | **D-18**: transfer history persisted to `transfer_history.json` (state transitions only; in-flight records load as `Failed ("interrupted by restart")`; corrupt files logged + reset); `cancelTransfer` RPC (backend + test mode) → preload → Cancel button on active outgoing records, message routed to the *transfer's* peer (new RPC-level routing test); `ok`/`peerNotified`/`sendError` honesty flags surfaced in the UI — backend **156 unit + 4 integ**, vitest **131/131**, fmt/build/smoke/dist/verify exit 0; no two-instance cancel run (documented) |
| `4948d54` | **P2-16 (protocol v3)**: `InputEvent.seq` per-connection anti-replay window — sender assigns monotonic `next_seq` (first = 1), receiver `accept_input_sequence` accepts fresh/gap, rejects replay/stale with `inputRejected` before rate-limit/ownership, key/button UP exempt (never lowers the mark), window keyed by exact connection and cleaned on disconnect/close/replace; android-bridge golden bytes + UDL + Kotlin `WireProtocol` v3 with process-monotonic `SessionRegistry.nextInputSeq()`; docs (threat model, roadmaps, audit §12.16, matrix, status, SECURITY) — backend **159 unit + 4 integ**, protocol **12**, bridge **34**, fmt ×3 / deny ×3 / smoke (v3 over pinned TLS) / `compileDebugKotlin` all exit 0, warning baseline 23/18 unchanged; **no two-PC hardware replay run** |

## Next up (plan: `docs/audit/INITIAL_AUDIT.md` §12)

1. ~~**Required docs:** `ARCHITECTURE.md`, `IMPLEMENTATION_ROADMAP.md`, `KNOWN_LIMITATIONS.md`,
   `PROJECT_STATUS.md`~~ **Done 2026-12-15.**
2. ~~**P1 12:** Cargo workspace~~ **Done 2026-12-15** — one lock + one `target/`, all path
   references updated, full verification re-run (see the commit ledger above).
3. ~~**P1 8b:** devDependency major bumps to clear the 22 remaining npm audit findings~~
   **Done 2026-12-15** — 22 → 8 moderate (0 high/critical); the 8 are one root cause in a
   never-built packaging path, documented in `docs/KNOWN_LIMITATIONS.md` §4.
4. ~~**Open-source prep:** CONTRIBUTING / CODE_OF_CONDUCT / CHANGELOG, `.github` issue+PR
   templates, THIRD-PARTY-NOTICES~~ **Done 2026-12-15** (`eafb66b`) — remaining: the first
   push that actually runs the CI workflow on GitHub.
5. **Defects:** D-20 only (D-05, D-11, D-12, D-13, D-17, D-18 all done 2026-12-15/17); then
   P2 product work (return-to-local + DPI; ~~replay protection~~ done P2-16 2026-12-27).
6. **Field verification:** two physical PCs, Android device, macOS build — the only way any
   row reaches the *Hardware-verified* state.

## How to read any status claim in this repo

Three states only, never mixed: **Implemented** (code exists) · **Tested (controlled)** (a
command was run and passed here) · **Hardware-verified** (exercised on separate physical
devices). Per-feature detail: `docs/testing/FEATURE_VERIFICATION_MATRIX.md`.
