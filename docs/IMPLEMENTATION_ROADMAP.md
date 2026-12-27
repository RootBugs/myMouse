# myMouse — Implementation roadmap

**Date:** 2026-12-15 · **Commit:** `b709682` · **Source of truth for defects/plan:**
`docs/audit/INITIAL_AUDIT.md` §12 (this file is the milestone view; when they disagree, the
audit wins and this file is updated in the same commit).

Roadmap items are ordered by *dependency*, not just priority: nothing in a later milestone
may claim an earlier milestone's evidence.

## Milestone status key

`✅ done` · `🚧 in progress` · `⬜ not started` · `🔒 blocked on environment` (never faked —
see "Blocked" below)

---

## M0 — Trust and reproducibility (was Phase 0) ✅ done 2026-12-15

A clean clone must build, test, and host without machine-specific state.

- ✅ D-01 build determinism (rustls without aws-lc; no tracked `.cargo/config.toml`; 3 targets)
- ✅ D-04 license (Apache-2.0), `SECURITY.md`, ADR-0001 with dependency inventory
- ✅ D-02/03/07/08/09 doc corrections, single `docs/` tree
- ✅ D-10 Android default port 24800 everywhere
- ✅ D-16 macOS scaffold no longer writes a fake trust entry
- ✅ D-14 no silently swallowed persistence/clipboard-write failures
- ✅ D-06 `cargo fmt` green on all three crates
- ✅ D-19 first pass: RUSTSEC/yanked clears, prod npm vulns = 0

**Exit criterion met:** all suites green on a fresh checkout (backend 150 · protocol 11 ·
bridge 34 · vitest 112 · build · APK), evidence in `docs/testing/FEATURE_VERIFICATION_MATRIX.md`.

## M1 — Repeatable quality (P1) 🚧 in progress

| # | Item | Status |
|---|---|---|
| 7 | CI workflow (7 jobs, official actions only) | ✅ written + every command locally verified · ⬜ **first GitHub run not yet observed** |
| 9 | Feature verification matrix (three-state) | ✅ |
| 10 | Threat model | ✅ |
| 11 | D-15 `// SAFETY:` on all `unsafe` + release-path SendInput logging | ✅ |
| 12 | Cargo workspace (one command for all Rust tests) | ✅ **Done 2026-12-15** — virtual workspace at `myMouse/Cargo.toml`, one lock + `myMouse/target/`; installer/scripts/electron-dev-spawn/CI paths updated in the same commit; full suite + deny + smoke + dist re-verified |
| 8b | D-19 follow-up: devDependency major bumps (22 npm findings) | ⬜ — electron-builder/vite/vitest tooling; no `--force`; each bump re-runs the full suite |
| — | Open-source prep: CONTRIBUTING, CODE_OF_CONDUCT, CHANGELOG, `.github` issue+PR templates, README rewrite, THIRD-PARTY-NOTICES | ⬜ |
| — | Push branch → **observe CI green on GitHub** → configure branch protection (macOS job: required-once-available) | ⬜ |

**Exit criterion:** CI green on GitHub (not just locally), all required docs present,
npm audit dev-findings trend documented even if not fully cleared.

## M2 — Product gaps (P2 of the audit)

Order matters: 16 and 18 are security/honesty items and come first.

1. ✅ **Replay protection** (P2-16, done): protocol **v3** — `InputEvent.seq`
   per-connection window in `network.rs::accept_input_sequence`, key/button UP
   exempt; backend 159 unit + 4 integration, protocol 12, android-bridge 34
   green (loopback only; no two-PC replay run)
2. ✅ **D-11/12/17/18 decision** (done: `7d0e672`, `47b22af`): wired the dead
   affordances (reconnect/launch/quick-drop settings, transfer history +
   outgoing cancel), dropped the orphan tray file, removed the cursor-scoped
   no-op — no silent no-ops remain
3. ⬜ **Return-to-local re-entry + DPI-corrected mapping** (topology correctness)
4. ⬜ **Topology drag-and-drop editor** wired to the real backend topology
5. ⬜ **Reconnect policy + measured reconnect time** (backoff, benchmarks)
6. ⬜ **D-13:** CF_DIB image read, or document PNG-only image sync as the supported scope
7. ⬜ System tray, Quick Drop, transfer history UI, connection diagnostics
8. ⬜ `trust.json` durability audit (fsync/atomic-rename — threat model §6)
9. ⬜ Protocol fuzzing (audit §5) + clippy `-D warnings` after dead-code triage (audit §7)

**Exit criterion:** each item either shipped with tests, or its removal documented —
matrix rows updated in the same commit.

## M3 — Platforms (P3)

- ⬜ **Android:** emulator/device run, UniFFI native-lib decision, remote screen (scaffold
  today). Android keyboard parity with Windows must **not** be claimed (audit §11).
- 🔒 **macOS:** real transport over the shared protocol → `swift build`/`swift test` on a
  Mac. Blocked here: no Swift toolchain on the current host (CI job is informational).
- ⬜ **Code signing / notarization** — blocked on credentials.

## M4 — Field verification (the gate to "Hardware-verified")

No matrix row may claim this state until these run, with date + devices + steps recorded:

1. 🔒 Two physical Windows PCs: discovery, pairing, input, clipboard, files, F2 stop,
   watchdog release, reconnect — on a real LAN.
2. 🔒 Android device/emulator run of the bridge.
3. 🔒 macOS build + basic flow on a real Mac.
4. 🔒 Cross-machine mDNS observation (currently loopback-only evidence).

## Blocked (document, never fake)

macOS build/test · Android device/emulator · two physical PCs · code signing ·
cross-machine mDNS · GitHub-hosted CI execution (until first push). Rules: a blocked item
stays ⬜/🔒 in this file and in the matrix; it is never marked done on the strength of a
loopback substitute.

---

### Definition of done (applies to every item above)

1. Code merged with tests where the change is testable in this environment.
2. Full verification suite re-run green (backend/protocol/bridge/vitest/build; +deny when
   manifests change; +dist/smoke when build paths change).
3. Audit table, this roadmap, and the feature matrix updated **in the same commit**.
4. Evidence recorded as a command + result — never as an assertion.
