# myMouse — INITIAL_AUDIT (Phase 0)

**Date:** 2026-12-15
**Repository root:** `C:\Users\hp\.openmausbot\task-workspaces\a11e8c88-9a9c-4665-9be2-31b80310a2db\42cee900-e8c7-4f11-a107-e77534bbb516\myMouse-integrated`
**Branch / commit audited:** `bot/integrated` @ `b8fb6cf` (clean tree, 150 tracked files)
**Auditor:** CEO (direct inspection + reproduction on this host)
**Host:** Windows x64, JDK 21, Android SDK platforms 34/35, build-tools 34.0.0, Rust 1.100.0, Node 26.12 / npm 11.20

> Evidence labels used throughout (same taxonomy as `docs/superpowers/audits/2026-11-27-production-grade-remediation.md`):
> **Implemented** (code exists) · **Tested** (a command ran here and passed) · **Harness** (two loopback processes on one host) ·
> **Hardware-verified** (real separate devices) · **Not implemented**.
> **No finding in this document has the Hardware-verified label.** Nothing below is claimed as field-tested.

**Remediation status (living, updated as fixes land):**

| Finding | Status (2026-12-15) |
|---|---|
| D-01 (aws-lc-sys + tracked machine-specific `.cargo/config.toml`) | **Fixed & verified** — `rustls`/`tokio-rustls` now `default-features = false` + `ring`; config deleted; `Cargo.lock` free of `aws-lc`; 150 tests pass on host-default (MSVC) target, in a fresh `CARGO_TARGET_DIR` (clean-clone simulation), and on `x86_64-pc-windows-gnu`; release exe lands where electron-builder expects it (`backend/target/release/` at the time of the fix; `myMouse/target/release/` since the P1-12 workspace migration, 2026-12-15) |
| D-02 (README "no Android SDK") | **Fixed** — README + `docs/limitations.md` now state the verified build/test facts |
| D-03 (android README "wrapper is a placeholder") | **Fixed** — wrapper claims corrected to match the git index |
| D-09 (dual docs trees) | **Fixed** — single repo-root `docs/` tree; links + `benchmark.ps1` report path updated |
| D-04 (no license/SECURITY/CI) | **Mostly fixed** — `LICENSE` (Apache-2.0, canonical text), `SECURITY.md`, `docs/adr/0001-license-selection.md`, **and CI** (`.github/workflows/ci.yml`: fmt, clippy, cargo test ×3, typecheck+vitest, Android build+JVM tests, cargo-deny+license gates, Windows artifact validation, informational macOS job) added 2026-12-15; CONTRIBUTING/CODE_OF_CONDUCT/CHANGELOG, issue+PR templates added in `eafb66b`. **Still open:** the first push that actually runs the workflow on GitHub |
| D-19 (dependency vulns / maintenance status) | **Gated & mostly fixed** — serde_json →1.0.157 (3 RUSTSEC vulns gone), serde →1.0.230 + pin-project-lite →0.2.19 (yanked gone), `license` fields added to all 3 Cargo.toml, `deny.toml` + CI gates in place; npm **dev** findings 22 → **8 moderate** (P1 8b: electron-builder 26.18.1, vitest 5.1.2, vite 8.4.3, plugin-react 6.3.1 + scoped overrides; the 8 share one root — `glob@7` in the never-executed Squirrel.Windows path, no upstream fix, documented in KNOWN_LIMITATIONS §4); prod: 0. **Still open:** bincode unmaintained (documented ignore) |
| D-10 (Android default port 45552 vs backend 24800) | **Fixed & verified** — defaults aligned to **24800** in `BridgeContracts.kt`, `activity_pairing.xml`, `shared/android-bridge/src/discovery.rs`; android-bridge **34 tests pass**, Android `assembleDebug` BUILD SUCCESSFUL + 13 JVM tests (2026-12-15). Also corrected this audit's earlier wrong claim that the QR path carried the port — it does not (`pairing_uri()` has no `port=`) |
| D-16 (macOS scaffold writes fake trust entry) | **Fixed (code change only)** — `AppModel.approvePairing()` no longer persists a placeholder `TrustedPeer`; **not compiled here** (no Swift toolchain on this host) — needs `swift build`/`swift test` on a Mac |
| D-14 (swallowed save/persist/OS-write failures) | **Fixed & verified** — settings RPCs and the F2 emergency-stop notification now report `persisted: <bool>` and log failures; `clipboardUpdate.applied` reflects the real `clipboard::os::write()` result; the two-instance test's `applied == true` assertion (which encoded the bug) corrected to `false` for test mode; 150 backend tests green (2026-12-15) |
| D-06 (`cargo fmt` red on all 3 crates) | **Fixed & verified** — one mechanical `cargo fmt` pass (19 files); all three `--check` exit **0**; full test suite re-run green (2026-12-15) |
| D-15 (zero `// SAFETY:` comments, ignored release-path `SendInput` returns) | **Fixed & verified** — all 18 `unsafe` occurrences documented with invariants; the 3 ignored release-path `SendInput` counts now log `sent/expected`; fmt check + backend 150 green (2026-12-15) |
| D-07 (stale benchmark report) | **Fixed & verified** — `npm run benchmark` re-run at HEAD 2026-12-15 (exit 0): fresh dated numbers, real log paths, honest reconnect disclaimer kept; generator footer link corrected to IMPLEMENTATION_ROADMAP |
| D-08 (stale checkboxes / version drift across dated plans) | **Fixed under the dated-record policy** — all **10** files under `docs/superpowers/` now carry a superseded-status banner (last 5 in `c7ee32f`, 2026-12-15); inner numbers/boxes deliberately left as written (they are dated records). Verified by a banner-grep across the whole tree (10/10) |
| D-05, D-11..D-13, D-17..D-18 | **All resolved** 2026-12-15/17 (D-05 `7df12ec`, D-11/D-12/D-17 `7d0e672`, D-13 `3e57f9b`, D-18 `47b22af`) — open findings are D-19 leftovers, D-20 and §12 P2 items |

---

## 1. What exists

| Area | State | Evidence |
|---|---|---|
| Rust backend (`myMouse/backend/`, 13 src modules) | **Implemented** | `backend/src/{main,network,transport,input,clipboard,file_transfer,layout,trust,pairing,identity,discovery,device,test_mode}.rs` |
| Versioned binary protocol (`shared/protocol`) | **Implemented** — v2, 2-byte LE header + bincode 1.3, `u32` BE frame length, 1..1 MiB | `shared/protocol/src/lib.rs`, golden vectors |
| Rust FFI bridge crate (`shared/android-bridge`) | **Implemented** (wire codec + pairing/trust/transport logic, 34 tests) | `cargo test` passes |
| Electron + React + TS desktop UI | **Implemented** | `electron/`, `src/`, 112 vitest tests |
| Windows input capture/injection | **Implemented** (low-level hooks + `SendInput`) | `backend/src/input.rs` |
| mDNS discovery, QR/6-digit + discovery pairing, mutual TLS 1.3 pinning | **Implemented** | `discovery.rs`, `pairing.rs`, `transport.rs` |
| Clipboard (text), file transfer (offer/chunk/SHA-256/cancel) | **Implemented** | `clipboard.rs`, `file_transfer.rs` |
| Topology adjacency + edge handoff | **Implemented** (unit-tested) | `layout.rs`, `docs/topology-handoff-design.md` |
| Android app (`apps/android`, 20 Kotlin files) | **Implemented source + builds** | `assembleDebug` BUILD SUCCESSFUL, APK 16,322,756 B, 13 JVM tests pass |
| macOS app (`apps/mac`, SwiftPM) | **Scaffold** — `ScaffoldTransport.connect()/sendInput()` throw | `Sources/MyMouseMacCore/Transport.swift` |
| Remote screen streaming | **Not implemented** | `ScreenCapture.swift` throws `notImplemented` |
| License / contributing / security policy / changelog / CI | **Partial** — `LICENSE` (Apache-2.0), `SECURITY.md`, `docs/adr/0001-license-selection.md`, and `.github/workflows/ci.yml` (7 jobs incl. cargo-deny + license gates) added 2026-12-15; CONTRIBUTING/CoC/CHANGELOG/`.github` issue+PR templates still **absent** | `git ls-files` |
| CI (`.github/workflows`) | **Not implemented** — no `.github/` at all | `git ls-files` |
| Code signing / notarization | **Not implemented** — no credentials | `installer/build-windows.ps1` sets `signAndEditExecutable: false` |

**Repo shape:** git root is `myMouse-integrated/`; the product lives in `myMouse/`; **a single `docs/` tree at the repo root** holds all documentation (consolidated 2026-12-15; the old `myMouse/docs/` tree was merged in — D-09 resolved).

---

## 2. What works — reproduced 2026-12-15 on this host

| # | Command | Result | Label |
|---|---|---|---|
| 1 | `cargo test --manifest-path backend/Cargo.toml --locked` | **146 unit + 4 integration = 150 passed, 0 failed**, exit 0 | Tested |
| 2 | `cargo test --manifest-path shared/protocol/Cargo.toml --locked` | **11 passed, 0 failed**, exit 0 | Tested |
| 3 | `cargo test --manifest-path shared/android-bridge/Cargo.toml --locked` | **34 passed, 0 failed**, exit 0 | Tested |
| 4 | `npm run test:ci` | **11 files / 112 passed**, exit 0 | Tested |
| 5 | `npm run build` (`tsc --noEmit && vite build && build:electron`) | exit 0 | Tested |
| 6 | `gradlew.bat assembleDebug testDebugUnitTest` | **BUILD SUCCESSFUL**, `app-debug.apk` 16,322,756 B | Tested |
| 7 | `gradlew.bat testDebugUnitTest --rerun` | **BUILD SUCCESSFUL** — 3 suites / **13 tests, 0 failures** | Tested |
| 8 | `npm run smoke` (earlier run at this commit) | **OK** — pc-a → pc-b crossing + `InputEvent` over pinned TLS | Harness |
| 9 | `npm run dist` (earlier run at this commit) | **OK** — `dist\myMouse Setup 0.1.0.exe`, win-unpacked + bundled backend exe | Tested |

**Reproduction caveats (both real, both must be documented):**

- **C-1 — long path breaks `link.exe`.** The absolute path of a `.rlib` under
  `shared/android-bridge/target/` reaches **262 chars**; MSVC `link.exe` fails with
  `LNK1104: cannot open file`. Workaround used: a short `CARGO_TARGET_DIR`.
  Not a code defect, but it will bite any contributor with a deep checkout path.
- **C-2 — `local.properties` is correctly untracked**; Android builds need `ANDROID_HOME`.

---

## 3. Defects (verified by direct inspection)

### D-01 — CRITICAL · Build reproducibility · `myMouse/backend/.cargo/config.toml`

The file **is tracked in git** and contains:

```toml
[build]
target = "x86_64-pc-windows-gnu"

[target.x86_64-pc-windows-gnu]
linker = "C:/Users/hp/AppData/Local/Microsoft/WinGet/Packages/BrechtSanders.WinLibs.../x86_64-w64-mingw32-gcc.exe"
```

- **Absolute machine path committed** → violates Section 11 ("No local machine paths").
- The comment says "MSVC linker is unavailable on this host" — **stale**: MSVC BuildTools 14.44
  `link.exe` is installed and is what the other two crates already use.

**Second half of the same defect (found by experiment):** simply deleting the file does **not**
work. Building the backend on the default `x86_64-pc-windows-msvc` target **fails**:

```
error: failed to run custom build command for `aws-lc-sys v0.47.0`
error C2146: syntax error: missing ';' before identifier 'uint8_t'
MSVC_TARGET_EXIT=101
```

**Root cause (verified with `cargo tree -e features -i aws-lc-rs`):** the backend only ever uses
the **ring** provider —

```rust
// backend/src/transport.rs:38
let provider = rustls::crypto::ring::default_provider();
```

— but `Cargo.toml` declares:

```toml
rustls    = { version = "0.23", features = ["ring"] }   # default-features NOT disabled
tokio-rustls = { version = "0.26" }                     # default features enable aws_lc_rs
```

so `rustls`'s `default` feature pulls in **`aws-lc-rs` → `aws-lc-sys` (C code, needs a C
toolchain)** which is compiled and **never used**. On this host's MSVC it fails; on a clean
clone elsewhere it is pure dead weight and an extra build dependency.

**Fix direction:** `default-features = false` on both crates with only the features actually
needed (`ring`, `std`, `logging`, `tls12`), then delete the tracked `.cargo/config.toml`, then
verify **both** the default host target and (optionally) `x86_64-pc-windows-gnu` still pass.

### D-02 — MAJOR · Documentation states a falsehood · `myMouse/README.md:29-31, 243-244`

Claims: *"no Android SDK/NDK/Gradle is installed on this Windows host, so no APK was built"*.
**Verified false today:** SDK present, `assembleDebug` BUILD SUCCESSFUL, APK 16,322,756 bytes,
13 JVM tests pass. Same falsehood in `docs/limitations.md:88-91`.

### D-03 — MAJOR · Documentation contradicts the git index · `myMouse/apps/android/README.md:123`

Claims *"`gradlew.bat` is a placeholder and `gradle-wrapper.jar` is not bundled"*.
**Verified false:** `git ls-files` shows `gradle-wrapper.jar` (43,453 B), `gradlew.bat` (2,918 B)
tracked, and `gradlew` tracked with mode **100755** (executable).

### D-04 — MAJOR · Open-source preparation entirely absent

No `LICENSE`, `CONTRIBUTING.md`, `SECURITY.md`, `CODE_OF_CONDUCT.md`, `CHANGELOG.md`,
`.github/` (no workflows, no issue/PR templates). Nothing runs automatically; every check is a
manual local command. **The project is currently unlicensed**, which also blocks external
contribution and makes dependency-license compatibility unassessable.

### D-05 — MEDIUM · `HOST_VISIBILITY_DESIGN.md` requirement is unreachable as written

`backend/tests/HOST_VISIBILITY_DESIGN.md` (title: *"(DESIGN NOTE, NOT IMPLEMENTED)"*) asks for an
`untrustedPeerPairingRequest` notification when an untrusted peer completes pinned mutual-TLS
presenting a cert **not already in `client_pins`**.

**Verified blocker still present** (`backend/src/transport.rs:119-131`):

```rust
fn verify_client_cert(...) -> Result<ClientCertVerified, RustlsError> {
    let fp = fingerprint(end_entity.as_ref());
    if self.pins.read().map(|pins| pins.contains_key(&fp)).unwrap_or(false) {
        Ok(ClientCertVerified::assertion())
    } else {
        Err(RustlsError::General("unpinned client certificate".into()))
    }
}
```

`client_auth_mandatory() == true`, so an unpinned cert **cannot complete the handshake at all**.
The trigger condition in the requirement can therefore never occur — the feature as specified is
**impossible without weakening the pin gate** (which would be a security regression).

`untrustedPeerPairingRequest` appears **only** in that markdown file (`git grep` → 1 hit region,
0 code hits).

**Reachable variant that does exist:** a peer that is *pinned* but *not usable* (e.g. a trusted
device with all capabilities disabled) reaches `authorize_inbound_hello` and is dropped as
`inboundRejected` — but that notification carries only a reason string, **no fingerprint and no
device name**, so the host UI cannot offer a re-pairing flow. That is a genuine (medium) feature
gap, distinct from the impossible requirement above.

**RESOLVED 2026-12-17 (doc fix, as scoped in §12 item 6):** the design note was moved from
`backend/tests/` to `docs/HOST_VISIBILITY_DESIGN.md` (discoverable, next to the other required
docs) and now opens with a dated status block stating that the requirement as written is
**unreachable by design** — the TLS pin gate (`verify_client_cert`) rejects unknown certs
before any handshake completes, and weakening it to satisfy the requirement would be a security
regression — plus a restatement of the *reachable* gap (the `inboundRejected` notification
lacking fingerprint/device name), which remains **open** and is recorded in
`KNOWN_LIMITATIONS.md`. No code changed; the requirement was corrected in the doc, not
silently dropped.

### D-06 — MEDIUM · `cargo fmt` was red on all three crates — **RESOLVED 2026-12-15**

**Re-verified at `b8fb6cf`:** `cargo fmt --all -- --check` exited **1** on `backend`,
`shared/protocol` and `shared/android-bridge`. `cargo clippy --locked --all-targets` exits **0**
on all three but reports warnings (details in §7). The baseline audit recorded fmt as red and
"accepted"; it could not stay silently red once CI exists, because CI will fail on it.
**Resolution:** one mechanical `cargo fmt` pass across all three crates (19 files, no semantic
change) — all three `--check` now exit **0**; full test suite re-run green afterwards.

### D-07 — MINOR · Benchmark report is stale and embeds a foreign absolute path — **RESOLVED 2026-12-15**

`docs/benchmarks.md` was auto-written 2026-11-27, records a **pre-review** sample, and
contains absolute paths from a workspace layout that no longer exists (`...\myMouse\backend\...`
vs the actual `...\myMouse-integrated\myMouse\backend\...`). `docs/phase1-audit.md` quotes a
*different* set of numbers (8.9 ms vs 30.67 ms). Reconnect is honestly reported as unmeasured.
**Action:** re-run `npm run benchmark` at HEAD with a date/host label, or keep the disclaimer and
remove the divergent second set of numbers.

**Resolution:** re-ran `npm run benchmark` at HEAD (exit 0) — the report now carries
`Measured: 2026-12-15T01:49Z`, current numbers (input 21.72 ms, clipboard 13.227 Mbit/s,
file 16.978 Mbit/s, cold connect 151.67 ms, reconnect honestly `not measured`), and log paths
that actually exist at the current layout (`myMouse/target/benchmark-logs/…`). The report's
reconnect disclaimer and loopback-only framing were kept. The divergent numbers remain only in
`docs/phase1-audit.md`, which carries a superseded banner (dated record policy, D-08). The
generator (`scripts/benchmark.ps1`) was also fixed: its footer linked the superseded
`product-roadmap.md`, now `IMPLEMENTATION_ROADMAP.md`.

### D-08 — MINOR · Stale checkbox / version drift across plans

- Root plan `docs/superpowers/plans/2026-11-23-...md:122` specifies `PROTOCOL_VERSION = 1`;
  code and every other doc say **2**.
- Root spec `docs/superpowers/specs/2026-11-23-...md:3` still says *"No product code has been
  written yet"* and describes an `apps/desktop/` layout that does not exist.
- All three `docs/superpowers/plans/2026-11-27-*.md` show unchecked `- [ ]` tasks whose fixes are
  already committed.
- `docs/superpowers/audits/2026-11-27-phase0-baseline.md:40` records "Electron 30";
  `package.json` pins `electron 45.6.1`.
- Test counts quoted in audits (115/123/26) match **no** document at HEAD (actual: 150 backend,
  11 protocol, 34 bridge, 112 frontend).
- **Resolved 2026-12-15:** every stale item above lives in a dated record, so the
  dated-record policy applies — all 10 files under `docs/superpowers/` now carry a
  superseded-status banner (final 5 in commit `c7ee32f`; verified by banner-grep 10/10).
  Inner count/version numbers were intentionally left as written (they describe the
  moment the record was made); current numbers live in `docs/PROJECT_STATUS.md` and
  `docs/testing/FEATURE_VERIFICATION_MATRIX.md`.

### D-09 — MINOR · Two `docs/superpowers/` trees at different roots — **RESOLVED 2026-12-15**

Repo root `docs/superpowers/{specs,plans}` (2 files, stale) and `myMouse/docs/superpowers/*`
(11 files, current) with no cross-reference. Easy to audit the wrong one.
**Resolution:** all product docs consolidated into a single repo-root `docs/` tree
(`myMouse/docs/` removed; 16 files under `docs/`, links in `myMouse/README.md` and the
`benchmark.ps1` report path updated to match).

### D-10 — MEDIUM · Android / bridge default port `45552` contradicts backend `24800`

Verified by grep:

| Location | Value |
|---|---|
| `backend/src/main.rs:1128` (listener default) | **24800** |
| `apps/android/.../bridge/BridgeContracts.kt:5` `DEFAULT_MYMOUSE_PORT` | **45552** |
| `apps/android/.../ui/PairingActivity.kt:66` (fallback when field empty) | **45552** |
| `apps/android/.../res/layout/activity_pairing.xml:22` (field default + hint) | **45552** |
| `shared/android-bridge/src/discovery.rs:18` `DEFAULT_PORT` | **45552** |
| Docs (`README.md:147-148`, `docs/limitations.md:131`) | say 45552 is **gone** |

Impact: Android defaulted to a port nothing listens on — **in every path, including QR**:
the backend's `pairing_uri()` (`backend/src/pairing.rs:57-58`) emits only
`mymouse://pair?code=...&id=...` with **no `port` parameter**, so
`PairingActivity.kt:174` never receives one and always fell back to the wrong default. The
failure mode is "user enters host address, leaves the default port, connection refused" —
and Android is untested, so nobody has hit it yet.

**Fixed 2026-12-15:** default aligned to **24800** in `BridgeContracts.kt`,
`activity_pairing.xml` (hint + prefill) and `shared/android-bridge/src/discovery.rs`
(with comments pinning them to the backend's `MYMOUSE_PORT` default). A separate
improvement (not done here): add `port=` to `pairing_uri()` so the QR carries the real
listener port when `MYMOUSE_PORT` is overridden.

### D-11 — MEDIUM · Three persisted settings are dead (UI offers them, nothing reads them)

`auto_reconnect`, `launch_at_start`, `quick_drop_enabled` are:

- defined `backend/src/main.rs:43-47` (struct fields, persisted in `settings.json`),
- validated `electron/ipcValidation.ts:114-116,142-144`,
- defaulted in `src/App.tsx:29-31`,
- rendered in Settings (`src/components/Settings.tsx`),

…but grep across `backend/src` and `electron/main.ts` finds **only the definitions** — no logic
branches on any of them. So the Settings checkboxes persist and do nothing (e.g. `quick_drop_enabled`
does not gate the drop zone, `auto_reconnect` matches the documented "no auto-reconnect" state
but looks like a working toggle).

**RESOLVED 2026-12-17** (wired, with the one affordance that had no design removed):

- **`quick_drop_enabled`** now gates the Quick Drop zone in `src/components/FileTransfer.tsx`
  — when off, the zone is replaced by an explanatory hint (no dead drop target).
- **`launch_at_start`** persists through the new backend RPC `setGeneralSettings`
  (`backend/src/main.rs`, mirrored in `test_mode.rs`) and is applied to the OS by
  `electron/main.ts` via `app.setLoginItemSettings` — only *after* the backend accepts the
  patch, then **read back from the OS** and reported as `launch_at_start_applied` instead of
  being assumed. Every backend (re)start re-syncs the entry from `settings.json`
  (`syncLoginItemFromBackend`), so the OS entry cannot drift from the persisted value.
- **`auto_reconnect`**: checkbox **removed** from the UI — reconnection policy does not exist
  (tracked as P2-17), so a toggle that could not do anything was the same silent no-op this
  audit flags elsewhere. The field stays in the schema for `settings.json` compatibility.
- Settings checkboxes are interactive and surface both honesty flags (`persisted`,
  `launch_at_start_applied`) as user-visible messages; a rejected call says so.
- **Related fix found by the new test:** a fresh install (no `settings.json`) went through
  `AppSettings::default()` (derived `Default` → `false`) while a file missing the field went
  through serde's `default = "default_true"` — the two disagreed. `AppSettings` now has an
  explicit `Default` matching the serde defaults.

Evidence: backend test `set_general_settings_applies_persists_and_ignores_bad_types`
(applies, persists to `settings.json`, ignores wrong-typed/unknown fields); vitest **126/126**
(new coverage in `Settings.test.tsx`, `FileTransfer.test.tsx`, `preload.test.ts`,
`ipcValidation.test.ts`); `tsc`+vite build, two-instance smoke, NSIS dist +
`installer/verify.ps1` all exit 0.

### D-12 — MEDIUM · Orphan `src/components/TrayMenu.ts` — no system tray exists

`buildTrayMenuTemplate()` is exported by `src/components/TrayMenu.ts` and referenced **only** by
the stale root plan (`docs/superpowers/plans/2026-11-23-...md:437`). `git grep TrayMenu` and
`grep Tray|Menu.buildFromTemplate` over `electron/` → **no imports, no `Tray`**. The system tray
feature is not implemented; a leftover template file makes it look partially built.

**RESOLVED 2026-12-17:** `src/components/TrayMenu.ts` was deleted. `git grep TrayMenu` over
code now returns 0 hits (remaining hits are dated docs: this finding, the superseded plan, the
matrix row). The *system tray feature itself* remains unimplemented and is tracked as P2-15 —
this finding was only about the orphan file implying otherwise.

### D-13 — MEDIUM · `CF_DIB` clipboard image read is a literal no-op

`backend/src/clipboard.rs:337`:

```rust
let _ = CF_DIB;
None
```

The image read path only handles the `PNG` registered format (`clipboard.rs:318-334`). Most
Windows applications put **CF_DIB** (not PNG) on the clipboard, so an image copied from e.g.
Paint/Photos silently does not sync while `ClipboardKind::Image` support is advertised. Not
mentioned in any doc ([SILENT] gap).

**RESOLVED 2026-12-17** (code change + one new dependency):

- New pure function `dib_to_png()` in `backend/src/clipboard.rs` converts a `CF_DIB` buffer to
  PNG bytes: `BITMAPINFOHEADER`/V4/V5 headers, 16/24/32 bpp, `BI_RGB` + `BI_BITFIELDS`
  (masks from the V4/V5 header or the 12 bytes after a 40-byte header), top-down and
  bottom-up rows, real 32-bit alpha when a mask is declared, 5:5:5/5:6:5 scaling. Every
  unsupported variant (paletted 1/4/8 bpp, OS/2 core header, compressed DIBs, wrong planes,
  truncated pixel data, oversized input/output) is rejected **with a message naming it** and
  logged on the read path — never a silent drop. Input and output are both capped at the
  existing `MAX_CLIPBOARD_IMAGE_BYTES` (640 KB), the same bound the wire enforces.
- `os::read()` now falls back to `CF_DIB` after the text and PNG-format checks.
- **New dependency:** `png = "0.18.1"` (the backend had no PNG encoder — images were only
  ever copied, never encoded). Passed `cargo-deny` ×3 (advisories/licenses/bans/sources ok).
- **Honest scope:** tested with **synthetic DIB byte buffers only** (5 new unit tests, no
  real clipboard or GUI session involved); the Win32 read path itself was not exercised on
  real hardware in this change. The pre-existing 1 MB cap on the PNG-format path is untouched
  and still inconsistent with the 640 KB wire bound (recorded in `KNOWN_LIMITATIONS`).

Evidence: backend **152 unit + 4 integration tests, 0 failed**; `cargo fmt --check` ×3 exit 0;
`cargo-deny` ×3 all ok; smoke, NSIS dist and `installer/verify.ps1` exit 0.

**Related gap found while verifying (new finding D-20):** the fix above completes the
*read* path, but grep shows **nothing ever calls it** — see D-20.

### D-14 — MEDIUM · Persistence / OS-write failures swallowed on security-relevant paths

| Site | Pattern | Consequence |
|---|---|---|
| `main.rs:215`, `main.rs:232` | `let _ = state.save_settings();` | RPC reports success while settings may not be on disk; silent loss on restart |
| `main.rs:1089` | `let _ = persist_input_stopped(&stop_config, true);` (F2 emergency-stop callback) | If the write fails, a **respawned backend does not restore the stopped state** — fail-open across restart, contradicting the fail-closed design |
| `network.rs:1272` | `let _ = clipboard::os::write(snapshot);` | Notification at `network.rs:1288` reports `"applied": snapshot.is_some()` — i.e. the UI can be told "applied" when the OS clipboard write failed |

**Fixed 2026-12-15:**

- `apply_clipboard_settings` / `apply_file_transfer_settings` now return `io::Result<()>`;
  the RPC responses include `"persisted": <bool>` and a failed save is logged
  (`eprintln!`), following the existing `persisted.is_ok()` pattern used by
  `stopInput`/`resumeInput` (`main.rs:627-634`).
- The F2 emergency-stop callback captures `persist_input_stopped(...)`, logs a failure as
  `EMERGENCY-STOP state could not be persisted to disk`, and includes
  `"persisted": <bool>` in the `inputState` notification — a fail-open-across-restart is
  now visible to the UI instead of silent.
- `network.rs` computes `"applied"` from the **actual** `clipboard::os::write()` result
  (and logs when the OS write fails) instead of `snapshot.is_some()`.
- Test correction: `tests/clipboard_file_two_instance.rs:186` previously asserted
  `applied == true`, which encoded this very bug — in deterministic test mode
  `os_integration` is disabled, so **no** OS write happens and `applied` is now honestly
  `false`. The assertion (with an explanatory comment) was updated to match reality.

### D-15 — MEDIUM (process) · Zero `// SAFETY:` comments on any `unsafe` block — **RESOLVED 2026-12-15**

`grep SAFETY` over all `*.rs` → **0 matches**. `unsafe` exists in `clipboard.rs`
(`GlobalLock`/`GlobalAlloc`/`slice::from_raw_parts`) and `input.rs` (hook callbacks deref raw
`lparam`, `SendInput`). Rationale exists only as prose on *some* functions
(`clipboard.rs:272-274` is good; the raw derefs at `input.rs:974/1034` and the ignored
`SendInput` returns at `input.rs:1298/1347/1389` have none). Before any external contribution,
every `unsafe` block needs a `// SAFETY:` comment stating its invariants.

**Resolution (all 18 `unsafe` occurrences across the three crates — the shared crates have
none):**

- `clipboard.rs` (3): the two read paths document `GlobalLock` null-check + `GlobalSize`-derived
  (not content-declared) slice bounds + unlock-on-every-path; `write` documents the
  alloc→lock→copy-into-sized-buffer→unlock→`SetClipboardData` ownership transfer.
- `input.rs` hook callbacks (`keyboard_proc`/`mouse_proc`): a function-level contract comment
  (Windows' `WH_*_LL` guarantee: valid struct pointer under `code == HC_ACTION`, read-only,
  always `CallNextHookEx`) plus a per-deref comment at each raw `lparam` dereference.
- `start_hooks`: documents why the message loop must run on that thread, checked
  `SetWindowsHookExW` results, and guard-based cleanup incl. early returns.
- `GetSystemMetrics`/`MapVirtualKeyW` (6 sites): pure queries, no pointer arguments.
- Hook unhook sites (`HookGuard::drop`, `stop_hooks`): handle provenance + why a duplicate
  unhook (stop path followed by guard drop) fails benignly instead of being UB.
- **Behaviour change (the audit's second complaint):** the three ignored `SendInput` return
  values on the *release* paths (modifiers, matching release, watchdog emergency release) now
  compare against the expected count and log `sent/expected` — a short count means stuck keys,
  so it is no longer silent. The `inject` path already had this check.

Verified: `cargo fmt --check` exit 0, backend 150 tests green (2026-12-15).

### D-16 — HIGH (macOS, latent) · Scaffold writes a **fake trust entry** into the real trust store

`apps/mac/Sources/MyMouseMacApp/AppModel.swift:27-39`:

```swift
func approvePairing() {
    pairing.approve()
    let peer = TrustedPeer(
        deviceID: "scaffold-peer",
        name: "Pending peer",
        certificateFingerprint: "unwired-scaffold",
        capabilities: ["input"]
    )
    try? trustStore.upsert(peer)   // errors swallowed
    ...
}
```

If this scaffold ever runs on macOS, "Approve" persists a **non-pairable device with an
`input` capability grant** into the user's real `trust.json`, while the UI says "Approval
recorded locally". The status message admits it ("Real approval must pin peer TLS certificate")
but the write itself should not happen until wiring exists — this is exactly the class of fake
behaviour the master prompt forbids presenting as real.

### D-17 — LOW-MED · Cursor-scoped clipboard mode is a no-op

`ClipboardMode::CursorScoped` (`clipboard.rs:39`) is accepted by the settings RPC
(`main.rs:209`) and offered in the UI, but grep over `backend/src` finds only the enum
definition and that match arm — `ClipboardManager` branches only on `enabled`, never on `mode`.
Selecting "cursor-scoped" changes nothing at runtime ([SILENT]).

**RESOLVED 2026-12-17** (option removed; the only documented semantics is a dated spec line,
with no implementable design anywhere, so "wire it" was not an option):

- The Settings UI no longer offers a mode select — it displays
  "Mode: Global last-write-wins (the only supported mode)" instead of a choice that did
  nothing.
- `apply_clipboard_settings` (`backend/src/main.rs`) now **normalizes** a `cursor_scoped`
  request back to `Global` and prints a stderr warning naming the reason, instead of
  persisting a mode that would silently behave like global. `test_mode.rs` shares the same
  path.
- `ClipboardMode::CursorScoped` remains in the enum/serde schema so existing `settings.json`
  files keep loading; a load-time normalization pass is deferred to the post-D-13
  `clipboard.rs` review.

Evidence: covered by the settings tests; suite vitest 126/126 + backend 151 green.

### D-18 — LOW-MED · Transfer history is in-memory only; no local cancel

`file_transfer.rs:157` keeps `history: Vec<TransferRecord>` (cap 200 at `:215-217`) — lost on
restart. `grep cancelTransfer` over the whole tree → **0 matches**: the UI can Accept/Reject an
*incoming* transfer but cannot cancel an *in-flight outgoing* one (peer-side cancel exists at
`file_transfer.rs:719`, `network.rs:1377`, but no RPC/preload path exposes it).

**RESOLVED 2026-12-17** (both halves):

- **History persists:** `FileTransferManager` gained `set_history_path` — the history is
  written to `transfer_history.json` next to `settings.json` on every **state transition**
  (not per chunk), loaded at startup, capped at 200, and a record that was still in flight
  when the process died loads as `Failed ("interrupted by restart")` instead of pretending
  to still be active. A corrupt/unreadable file is logged by name and starts fresh rather
  than blocking startup; write failures are logged, never silently swallowed (D-14 policy).
- **Outgoing cancel:** new backend RPC `cancelTransfer` (real backend + test mode) →
  `FileTransferManager::cancel()` marks the record `Cancelled`, keeps it in history, and
  emits `FileTransferCancel` **to the peer recorded on the transfer** (not the active-peer
  default — the routing bug class accept/reject already had). Preload exposes
  `cancelTransfer` with a dedicated validator that keeps the honesty flags: the response is
  `ok` (local cancel happened) **plus `peerNotified`/`sendError`** — a local-only cancel is
  surfaced in the UI as "Cancelled locally — peer could not be notified: …", never as a
  delivered one. The FileTransfer view shows a Cancel button for active *outgoing* records
  (incoming offers keep Accept/Reject).

Evidence: backend **156 unit + 4 integration tests, 0 failed** (new: `cancel_outgoing_…`,
`history_survives_restart…`, `corrupt_history_file…`, and an RPC-level routing test
`cancel_transfer_routes_to_the_transfers_peer_not_the_active_peer` that pins the cancel to
the transfer's peer while a different peer is active); vitest **131/131** (+5: preload
honesty flags, Cancel-button visibility, delivered/local-only/refused outcomes);
`fmt` ×3, `tsc`+vite build, smoke, NSIS dist, `installer/verify.ps1` all exit 0.
Loopback-level end-to-end (two real processes cancelling over TLS) is **not** covered —
the wire message is asserted at RPC level, not across two live instances.

### D-19 — MEDIUM · Dependency vulnerabilities and maintenance status (found by the new supply-chain gates, 2026-12-15)

Not present as a finding in the original draft — surfaced when the `cargo-deny` / `npm audit`
gates were stood up for CI. All evidence below is from commands run on this host today.

**Rust (cargo-deny 0.22.3, `deny.toml` at the repository root):**

| Issue | Status |
|---|---|
| `RUSTSEC-2026-0649/0650/0659` — serde_json deserialization vulnerabilities | **Fixed** — `serde_json` 1.0.154 → **1.0.157** in all three lockfiles |
| Yanked `serde`/`serde_core`/`serde_derive` 1.0.229 | **Fixed** — bumped to **1.0.230** in all three lockfiles |
| Yanked `pin-project-lite` 0.2.18 | **Fixed** — bumped to **0.2.19** (backend lock) |
| `RUSTSEC-2025-0141` — **bincode is unmaintained** | **Accepted with a documented ignore** in `deny.toml`: bincode 1.3.3 *is* the frozen bincode wire format (fixint LE, verified by `shared/protocol` tests; protocol v3 since P2-16); replacing it is a protocol change, not a patch. Maintenance status, not a vulnerability (no RUSTSEC *vulnerability* entry). Replacement = product decision, tracked in §12. |
| Licenses | **Pass** on all three crates with the ADR-0001 allowlist (the check also caught that all three `Cargo.toml`s lacked a `license` field — added `Apache-2.0`) |

**npm (`npm audit`, 470 dependencies):**

- **Production dependencies: 0 vulnerabilities** (all severities) — what ships to users is clean,
  both before and after `npm audit fix`.
- **Dev dependencies: 22 remaining** (3 critical, 8 high, 11 moderate) — all in build/test
  tooling: the `electron-builder` chain (`tar`, `app-builder-lib`, `builder-util*`), `vite`,
  `vitest`/`tinypool`, `cross-spawn`. `npm audit fix` (non-force) removed one critical and
  rewrote `package-lock.json` (−297 lines) with **112 vitest tests + `npm run build` green
  afterwards**. The rest require **major version bumps** of devDependencies (`--force` is
  deliberately NOT used): a bounded follow-up stream, tracked in §12. Risk is build/CI-machine
  exposure (command injection in tooling), not end-user runtime.

**Gates added (so this cannot silently regress):** `deny.toml` + the CI `deps-license` job
(cargo-deny ×3, npm copyleft-license blocklist), plus `license = "Apache-2.0"` on all three
crates.

### D-20 — HIGH · Clipboard sync has no local watcher — nothing ever reads the local clipboard on its own (found while verifying D-13, 2026-12-17)

Not present as a finding in the original draft — surfaced while wiring `CF_DIB`:

- The backend exposes a `clipboardRead` RPC (`main.rs:1040`) that returns
  `clipboard::os::read()` — but `grep -r clipboardRead` over `electron/` and `src/` returns
  **zero callers**. The preload API does not even expose it.
- No clipboard-change detection exists anywhere: `grep AddClipboardFormatListener`,
  `WM_CLIPBOARDUPDATE`, `GetClipboardSequenceNumber`, `clipboardWatcher`, `watchClipboard`
  over the whole tree → **0 matches**. Nothing polls `os::read()` either (the only call site
  is the uncalled RPC).
- The only local→remote clipboard push in the product is the Dashboard's explicit
  "Send clipboard" button (`sendClipboard`, text only — `App.test.tsx:67`).

**Consequence:** remote→local works (incoming `ClipboardUpdate` → `clipboard::os::write`),
and the protocol/loopback tests exercise it, but **local→remote sync — the main advertised
direction — is not implemented end to end**: copying something on PC A never reaches PC B
unless the user clicks the button. With D-13 fixed, the *read* path (text, PNG, CF_DIB) is
complete but still unreachable. Documented in `KNOWN_LIMITATIONS` and the verification
matrix; the fix (a clipboard watcher — `AddClipboardFormatListener` + a hidden message
window, or a bounded poll of `GetClipboardSequenceNumber`) is tracked as a follow-up, not
silently omitted.

---

## 4. Partially implemented

| Feature | What works | What doesn't |
|---|---|---|
| Topology / cursor crossing | adjacency model, validated `setLayout`, `cross_from_index`, one-peer handoff (unit-tested) | **return-to-local re-entry not implemented**; **no DPI compensation** (proportional scaling only); no drag-and-drop editor |
| Clipboard | text sync, loop prevention, size bounds, per-device caps | **image read fixed (D-13: `dib_to_png`, synthetic tests only)** but **no local watcher (D-20)** — local→remote never fires without the manual button; image path not integration-tested on a real clipboard |
| File transfer | offer→accept→chunks→complete, SHA-256, cancel, `.part` cleanup, 16-incoming cap | no transfer **history**, no configurable **download dir UI**, no drag-drop Quick Drop |
| Reconnect / liveness | 1 Hz `Status` heartbeat, 3 s silence → one-shot release + `inputLost`, watchdog never writes `input_gate` | **reconnect time unmeasured** (test mode has no auto-reconnect); no backoff policy documented |
| Peer connection lifecycle | generation binding, `ConnectionClosed` ordering, shutdown cleanup, read **and** write timeouts (15 s) | no keepalive *probe* — relies on the peer's own heartbeat |
| Android | pinned mutual TLS, no-self-grant pairing, trust store, touch→`InputEvent`, file transfer UI | **no `.so`/UniFFI** (native Kotlin bridge instead), **no remote screen video**, notification listener is a no-op scaffold, `versionName "0.1.0-phase3-scaffold"` |
| macOS | SwiftUI shell, key mapping + trust store unit tests (6) | **no sockets, no TLS, no mDNS, no bincode-compatible codec** — `ScaffoldTransport` throws |
| System tray / diagnostics / permission guidance screens | — | **not present** in the tree (orphan `TrayMenu.ts` removed 2026-12-17 — D-12 resolved; tray feature itself is P2-15) |
| Quick Drop | in-app drop zone → `offerFile` works (`src/components/FileTransfer.tsx`); `quick_drop_enabled` now **gates** the zone (D-11) | no OS-level drag-drop |
| Transfer history / outgoing cancel | **persisted** to `transfer_history.json` on every state transition (loads at startup; in-flight records load as `Failed`); `cancelTransfer` RPC → preload → Cancel button on active outgoing records, with `peerNotified`/`sendError` honesty flags | **no two-instance cancel test** — the wire message is asserted at RPC level only (D-18 done 2026-12-17) |

---

## 5. Missing entirely (vs. the master prompt)

1. **Screen streaming** on any platform (§7 of the prompt).
2. ~~**Replay protection / nonces** — explicitly recorded as not implemented; rate limiting is not
   replay protection (`production-grade-remediation.md:206-207`).~~ **Done 2026-12-27 (P2-16,
   protocol v3):** `InputEvent.seq` enforced as a per-connection window in
   `network.rs::accept_input_sequence` (key/button UP exempt); loopback-tested only.
3. **Return-to-local** cursor re-entry; **DPI/scale-correct** mapping.
4. **Topology drag-and-drop editor** (UI renders persisted topology only).
5. **System tray**, **Quick Drop**, **transfer history**, **connection diagnostics**,
   **permission guidance** screens.
6. **Contributing guide, code of conduct, changelog, issue/PR templates.** (License,
   `SECURITY.md` and CI were added 2026-12-15 — see the remediation table.)
7. **Protocol fuzzing.** A formal **threat model document** now exists
   (`docs/security/THREAT_MODEL.md`, added 2026-12-15); fuzzing is still missing.
8. **Cross-language protocol compatibility suite** (Rust ↔ Kotlin ↔ Swift): Rust↔Kotlin has
   golden vectors; **Swift has no codec at all**.
9. **macOS build/test**, **Android instrumented tests**, **physical two-PC testing**.
10. ~~Required status documents~~ **Added 2026-12-15:** `docs/ARCHITECTURE.md`,
    `docs/IMPLEMENTATION_ROADMAP.md`, `docs/KNOWN_LIMITATIONS.md`, `docs/PROJECT_STATUS.md`
    (the older `limitations.md` / `product-roadmap.md` now carry superseded banners pointing
    at them; README link updated).

---

## 6. Security posture (verified strengths and gaps)

**Strengths (verified in source):**
- TLS 1.3-only, mutual auth, `client_auth_mandatory = true`, per-device SHA-256 cert pinning,
  **no unpinned fallback** (`transport.rs:106-131`).
- Inbound gate requires v2 `Hello` naming a **trusted** device whose presented cert matches the
  pin, before any stream reaches the dispatcher (`main.rs:911-957`).
- Remote `Hotkey` messages rejected from the wire; emergency stop persisted fail-closed
  (corrupt file ⇒ stopped); revocation drops the live session.
- File transfer: path-traversal-safe opaque transfer IDs, SHA-256 completion check, size/chunk
  caps, `.part` cleanup.
- Private key never returned over RPC and never logged.
- `unsafe` confined to the Windows hook/injection FFI path with poison-safe callbacks.

**Gaps (must be tracked):**
- ~~No threat model document~~ → **added 2026-12-15**: `docs/security/THREAT_MODEL.md`.
- ~~No dependency vulnerability scan, no license audit~~ → **added 2026-12-15**: `deny.toml` +
  CI gates (cargo-deny ×3, npm production-license gate); results in D-19.
- ~~No replay protection.~~ → **done 2026-12-27 (P2-16)**: protocol v3 `InputEvent.seq`,
  per-connection window (`accept_input_sequence`), UP-exempt; loopback-tested, no two-PC run.
- `trust.save` failures are propagated (fixed), but there is still **no fsync/atomic-rename
  audit** recorded for `trust.json` itself — verify before claiming durability.
- Trust is granted on explicit user approval *before* the remote acknowledges the pairing code
  (bootstrap constraint documented in-repo; M1 ruling: accepted design, not a silent grant).
- No physical adversary / live TLS-downgrade / hardware `SendInput` test has ever been run.

---

## 7. Lint / format (re-verified at `b8fb6cf`, 2026-12-15)

| Check | Command | Result |
|---|---|---|
| Format | `cargo fmt --manifest-path <crate> --all -- --check` | **PASS (exit 0) on all 3 crates** as of the D-06 fix (2026-12-15); was FAIL (exit 1) at `b8fb6cf` |
| Clippy (backend) | `cargo clippy --manifest-path backend/Cargo.toml --locked --all-targets` | **exit 0**, 46 warning lines (bin 32 + bin-test 31 with 18 duplicates + 1 integration test) |
| Clippy (protocol) | same, `shared/protocol` | **exit 0**, 1 warning (`repeat().take()` can be written more concisely) |
| Clippy (bridge) | same, `shared/android-bridge` (short `CARGO_TARGET_DIR`) | **exit 0**, 0 warnings |

Backend warning categories (all non-fatal, none logic-breaking): **dead code** (never-used
methods/fields/constants — `settings`, `held`, `release_matching`, `stop_hooks`, `sha256_hex`,
`MOUSEEVENTF_HWHEEL`, `SequenceTracker`, `TranslatedEvent`, …), **redundant closures**, manual
`.is_multiple_of()`, `chunks_exact` with a constant size, `this impl can be derived`, unnecessary
immediate derefs, `Default::default()` field assignment, unused `tokio::time::Sleep` ×2, and
ignored `SendInput` return values.

**Consequence:** fmt is now green (D-06 fixed 2026-12-15), so CI can include a `cargo fmt --check`
job immediately. Clippy can be introduced with `-D warnings` only after the dead-code backlog is
triaged; until then CI should run clippy in warn-only mode (exit 0 is already the status quo).

---

## 8. Dependency risks

| Risk | Detail |
|---|---|
| **Unused C crypto dependency** | `aws-lc-sys` is compiled but never used (see D-01). Extra toolchain requirement, C2146 failure on MSVC. |
| **No vulnerability scanning** | No `cargo-audit`, `npm audit` in any script or CI. |
| **No license inventory** | No `cargo-deny` / `license-checker`; project itself unlicensed. |
| **Bincode 1.3 (frozen)** | Acceptable — fixint LE is exactly what the wire contract wants, but pin explicitly and document that v3 must not silently change it. |
| **`rcgen` self-signed identity** | Correct for a local-first trust-on-first-use model, but rotation/expiry behaviour is undocumented. |
| **Electron 45.6.1 / Vite 5 / React 18** | Versions pinned in `package-lock.json`; no automated update or audit path. |
| **Android AGP 8.5.2 / Kotlin 1.9.24 / Gradle 8.7** | Committed wrapper is good; no CI proves it still builds. |

---

## 9. Architecture problems

1. **No Cargo workspace** — three independent crates joined by `path` deps, three `Cargo.lock`
   files, no single `cargo test --workspace`. Increases CI surface and drift risk.
2. ~~Two `docs/` trees and two `docs/superpowers/` trees at different roots (D-09).~~ —
   **resolved 2026-12-15**: one repo-root `docs/` tree.
3. **`main.rs` is 80 KB** and holds RPC dispatch + trust store mutation + pairing + input
   lifecycle. The prompt requires clear boundaries between UI / RPC / networking / pairing /
   trust / input / persistence — partially violated by file size rather than by coupling.
4. **Platform code in the shared path:** `input.rs` mixes a platform-neutral event model with
   `mod win` FFI. Acceptable today, but the macOS/Android adapters must not grow into it.
5. **No ADRs** for the significant decisions that were made (trust-on-first-use pinning, v2
   framing, one-peer handoff, `ring` over `aws-lc-rs`). Several exist as prose in audit docs but
   are not discoverable as decision records.
6. ~~**Design notes parked in `backend/tests/`** (`HOST_VISIBILITY_DESIGN.md`) rather than in
   `docs/` — easy to miss (D-05).~~ **Done 2026-12-17** — moved to
   `docs/HOST_VISIBILITY_DESIGN.md` with a dated status block (requirement unreachable by
   design; reachable variant documented and still open).

---

## 10. Documentation inconsistencies (summary)

| # | Document | Says | Reality |
|---|---|---|---|
| 1 | `myMouse/README.md:29-31,243-244` | no Android SDK here, no APK built | APK builds, 13 tests pass |
| 2 | `docs/limitations.md:88-91` | treat Android as source-only, can't build | can build |
| 3 | `apps/android/README.md:123` | `gradlew.bat` placeholder, wrapper jar not bundled | both committed, `gradlew` mode 100755 |
| 4 | root plan `:122` | protocol v1 | v2 |
| 5 | root spec `:3` | "no product code written yet" | 150 tracked files |
| 6 | `phase0-baseline.md:40` | Electron 30 | Electron 45.6.1 |
| 7 | `phase1-audit.md` vs `benchmarks.md` | 8.9 ms vs 30.67 ms input latency | both quoted, neither current |
| 8 | audit docs | 115 / 123 / 26 tests | 150 / 112 / 11 / 34 |
| 9 | `benchmarks.md:37,41` | absolute path from an old workspace | path no longer exists |

---

## 11. Platform-specific limitations (honest)

| Platform | Status | Why |
|---|---|---|
| Windows 10/11 x64 | **Implemented + Harness-tested** | only loopback two-instance evidence; **no two physical PCs available** |
| Android | **Implemented source + build/test on JVM** | SDK present; **no emulator/device run**; Accessibility API limits mean Android keyboard parity with Windows must NOT be claimed |
| macOS (Apple Silicon) | **Scaffold** | no Swift toolchain on this host; `Transport.swift` throws; **never compiled** |
| Linux / iOS | out of scope for initial release | — |
| Code signing | **not available** | no certificate credentials |
| Real LAN mDNS across machines | **not tested** | single host |

---

## 12. Prioritized remediation plan

**P0 — unblocks a clean clone and public hosting**
1. D-01: remove `default-features`-less `rustls`/`tokio-rustls` → drop unused `aws-lc-sys`;
   delete tracked `backend/.cargo/config.toml`; verify default-target build **and** full test
   suite. (Also satisfies Final Acceptance #17.)
2. D-04: choose a license (dependency-compatible: `ring` is MIT/Apache-2.0, `rustls` MIT/Apache-2.0,
   `mdns-sd` MIT, `bincode` MIT, Electron MIT, AGP/Kotlin Apache-2.0 → **MIT or Apache-2.0 both
   viable**; recommend **Apache-2.0** for the patent grant) and add `SECURITY.md`.
3. ~~D-02/D-03/D-07/D-08/D-09: correct every false or stale doc claim; one pass, one commit.~~
   **Done 2026-12-15** — D-02/D-03/D-09 in `98587b0`, D-07 in `ee9f8d9`, D-08 banners in
   `c7ee32f` (dated-record policy: banner the record, keep its inner numbers).
4. D-10: align the Android/bridge default port to 24800 (constant + layout default + test).
5. D-16: stop the macOS scaffold from writing the fake `scaffold-peer` trust entry.
6. D-14: stop swallowing `save_settings` / `persist_input_stopped` / OS clipboard-write failures
   (log at minimum; propagate for the emergency-stop persist — it is fail-closed by design).

**P1 — makes quality repeatable**
7. ~~CI~~ **Done 2026-12-15:** `.github/workflows/ci.yml` — fmt, clippy (warn-only), `cargo test`
   ×3, `tsc`/vite/electron build + vitest, `gradlew assembleDebug testDebugUnitTest`, cargo-deny
   ×3 + npm copyleft-license gate, Windows installer build + artifact validation, and an
   **informational macOS `swift build` job** (`continue-on-error` until observed green — it
   becomes a required status check in branch protection once available; branch protection is
   configured on GitHub, not in YAML).
8. ~~D-06: one `cargo fmt` pass~~ **Done 2026-12-15** (19 files, tests re-run green).
8b. ~~**D-19 follow-up:** upgrade devDependencies to clear the remaining 22 `npm audit`
   findings~~ **Done 2026-12-15** — electron-builder 24→26.18.1, vitest 2→5.1.2, vite
   5→8.4.3, @vitejs/plugin-react 4→6.3.1 (no `--force` at any step), plus scoped
   `overrides` (`@electron/asar` →4.3.4, `tar` →^8.1.8, `minimatch` →^11.0.13 under
   `app-builder-lib`/`@electron/universal`). Result: **22 → 8 moderate, 0 high, 0
   critical**; the remaining 8 share one root cause (`glob@7` via the abandoned
   `temp`/`rimraf` chain inside `electron-winstaller` — Squirrel.Windows only, never
   executed by the NSIS-only build; no upstream fix exists) and are documented in
   `docs/KNOWN_LIMITATIONS.md` §4. Full suite re-verified after the bumps: vitest
   112/112, `tsc`+vite build, NSIS dist + `installer/verify.ps1`, two-instance smoke —
   all exit 0; `npm audit --omit=dev` exit 0 (prod clean).
9. ~~`docs/testing/FEATURE_VERIFICATION_MATRIX.md` with the three-state model~~ **Done 2026-12-15.**
10. ~~`docs/security/THREAT_MODEL.md`~~ **Done 2026-12-15.**
11. ~~D-15: `// SAFETY:` comments on every `unsafe` block.~~ **Done 2026-12-15** (all 18
    occurrences; the three ignored `Release`-path `SendInput` returns now log short counts).
12. ~~Cargo workspace so one command runs every Rust test.~~ **Done 2026-12-15** — virtual
    workspace `myMouse/Cargo.toml` (resolver 2, 3 members), one `Cargo.lock` replacing three,
    output moves `backend/target` → `myMouse/target`; all referencing paths (package.json
    `extraResources`, `installer/verify.ps1`, `scripts/smoke-two-instances.ps1`,
    `scripts/benchmark.ps1`, electron dev-spawn in `main.ts`, CI artifact validation) updated
    in the same commit.

**P2 — real product gaps (Phase 1–2 of the prompt)**
13. Return-to-local re-entry + DPI-corrected mapping.
14. Topology drag-and-drop editor wired to the real backend topology.
15. System tray, Quick Drop, transfer history, diagnostics.
16. ~~Replay protection.~~ **Done 2026-12-27 (P2-16, protocol v3):** `InputEvent.seq`
    per-connection anti-replay window in `network.rs::accept_input_sequence` — fresh/gap
    accepted, replay/stale rejected with `inputRejected` before rate-limit and ownership,
    key/button UP always applied but never lowers the mark, window cleaned on
    DisconnectPeer/ConnectionClosed/AttachOutbound. Sender assigns `next_seq` (first = 1);
    Kotlin mirrors with a process-monotonic `SessionRegistry.nextInputSeq()`. Evidence:
    backend 159 unit + 4 integration (3 new replay tests), protocol 12 (round-trip +
    i64-guard), android-bridge 34 (golden bytes `3,0` + length 35), `compileDebugKotlin`
    exit 0. **Honest scope:** loopback only — TLS 1.3 already blocks on-wire MITM replay;
    this is app-layer defense-in-depth; no two-PC hardware replay run.
17. Reconnect policy + measured reconnect time.
18. ~~D-11/D-12/D-17/D-18: either wire the dead affordances (settings, tray, cursor-scoped mode,
    transfer history/cancel) or remove the UI claims — product decision, no silent no-ops.~~
    **All four done 2026-12-17** (settings wired end to end incl. OS login item; orphan
    `TrayMenu.ts` deleted; cursor-scoped removed from UI + backend normalizes to global with
    a warning; transfer history persisted + `cancelTransfer` RPC/preload/UI with honesty
    flags) — `7d0e672`, `3e57f9b`, `47b22af`.
19. ~~D-13: CF_DIB image read (or document PNG-only image sync in `limitations.md`).~~
    **Done 2026-12-17** — `dib_to_png()` + `CF_DIB` fallback in `os::read()`, `png` crate
    added, 5 synthetic-buffer tests; see D-13 for honest scope. **New: D-20** — a clipboard
    watcher so local→remote sync actually fires (the read path has no caller).

**P3 — platforms**
20. Android: fix D-10, emulator/device test, UniFFI or documented native-bridge decision,
    remote screen.
21. macOS: real transport over the shared protocol, then `swift build`/`swift test` on a Mac.

**Blocked here (document, never fake):** macOS build/test, Android device/emulator test,
physical two-PC testing, code signing/notarization, cross-machine mDNS.
