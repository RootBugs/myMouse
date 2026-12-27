# myMouse — Architecture

**Date:** 2026-12-15 · **Commit:** `b709682` · **Status:** derived from source inspection
(cited file:line where a claim is security-relevant). Companion documents:
`docs/security/THREAT_MODEL.md` (trust boundaries and adversaries),
`docs/KNOWN_LIMITATIONS.md` (what is *not* here), `docs/PROJECT_STATUS.md` (state).

## 1. Repository layout

```
myMouse-integrated/            ← git root (branch bot/integrated)
├── .github/workflows/ci.yml  ← 7-job CI (official actions only)
├── deny.toml                  ← cargo-deny gates (3 independent crates)
├── LICENSE · SECURITY.md      ← Apache-2.0
├── docs/                      ← single docs tree (audit, adr, security, testing, …)
└── myMouse/                   ← the product
    ├── backend/               ← Rust core (mymouse-backend, its own Cargo.lock)
    ├── shared/
    │   ├── protocol/          ← wire protocol v3 (mymouse-protocol, own lock)
    │   └── android-bridge/    ← FFI cdylib for Android (own lock)
    ├── electron/              ← Electron main/preload/IPC validation (TS)
    ├── src/                   ← React control UI (Vite)
    ├── apps/
    │   ├── android/           ← Kotlin app + Gradle wrapper
    │   └── mac/               ← Swift Package scaffold (never compiled here)
    ├── scripts/               ← smoke-two-instances, benchmark (PowerShell)
    └── installer/             ← build-windows.ps1 (NSIS via electron-builder)
```

**Cargo workspace (since 2026-12-15):** `myMouse/Cargo.toml` is a virtual workspace over
`backend`, `shared/protocol` and `shared/android-bridge` — **one `Cargo.lock` and one
`target/`** at `myMouse/target/`, so a single graph is resolved and tested for all three
crates. Cargo commands still pass an explicit `--manifest-path` + `--locked` to build only
the intended crate. (Before this change the crates were independent with three lockfiles and
`backend/target/`; all path references — installer, scripts, electron dev-spawn, CI — were
updated in the same commit.)

## 2. Components and what each owns

| Component | Language / runtime | Responsibility |
|---|---|---|
| **backend** | Rust + Tokio | mDNS discovery, pairing, trust store, mutual-TLS transport, input capture/injection, clipboard, file transfer, layout/topology, JSON-RPC server over local IPC |
| **protocol** | Rust (no I/O) | Protocol v2 codec: `Hello`/`Status`/input/clipboard/file messages, length-prefixed framing, strict decode (rejects huge length, declared>body, trailing bytes — 11 tests) |
| **electron main** | TS (Node) | App lifecycle, spawns backend, bridges IPC ↔ backend socket, window/tray-less shell |
| **preload** | TS | Context-isolated API surface (`invokeSafe` + response validators, `preload.ts`) |
| **React UI** | TSX (Vite) | Devices, pairing, topology view, settings (112 vitest tests) |
| **android-bridge** | Rust cdylib (UniFFI) | Protocol/pairing/trust/discovery primitives for the Kotlin app (34 tests) |
| **Android app** | Kotlin | Pairing UI, bridge service (builds; no device run yet) |
| **macOS app** | Swift Package | Scaffold only — pairing fixed (D-16), transport throws |

## 3. Runtime topology (one PC)

```
React UI ──(preload, validated)──► Electron main ──(JSON-RPC over localhost socket)──► backend
                                                                                          │
                     Windows hooks (WH_KEYBOARD_LL / WH_MOUSE_LL) ◄── capture ───────────┤
                     SendInput injection ◄───────────────────────────────────────────────┤
                     Win32 clipboard (CF_UNICODETEXT / PNG) ◄───────────────────────────┤
                                                                                          │
                              mDNS (_mymouse._tcp) · TCP + TLS 1.3 (pinned) · LAN peers ──┘
```

- **IPC (boundary 2):** local JSON-RPC; every request method and payload shape is validated
  in `electron/ipcValidation.ts` before it can reach the backend. The backend trusts this
  channel by design (same-user local process — see threat model §4).
- **Test mode** (`--test-mode`, `test_mode.rs`): fixed certificate, static peer list,
  `os_integration = false` (no real clipboard/input). Used only by the automated harness —
  never in production builds.

## 4. Wire path (boundary 1) — the sequence that matters

1. **Discover:** mDNS advertises `_mymouse._tcp` (`discovery.rs`); discovery only
   *proposes* candidates — it grants nothing.
2. **Pair:** user compares a 6-digit code + SHA-256 cert fingerprint out-of-band
   (`pairing.rs`; code compared in constant time). Approval writes
   `trust.json`: device id → pinned fingerprint + capabilities (`trust.rs`).
3. **Connect:** TLS 1.3-only, mutual auth (`client_auth_mandatory = true`), **per-device
   cert pinning with no unpinned fallback** (`transport.rs:106-131`).
4. **Gate:** the first frame must be a v2 `Hello` naming a **trusted** device whose
   presented certificate matches the pin — checked *before* any stream reaches the
   dispatcher (`main.rs:911-957`). Trust-before-Hello is accepted design (audit M1).
5. **Exchange:** length-prefixed protocol-v2 frames: 1 Hz `Status` heartbeat, input events,
   clipboard payloads, file-transfer offers/chunks (SHA-256 verified, opaque transfer IDs,
   size caps, `.part` cleanup).
6. **Stop:** F2/local escape → sticky disable persisted *before* ack; a corrupt stop file
   fails **closed**; the liveness watchdog releases held input after >3 s of silence.

## 5. Input subsystem (the highest-risk code)

- **Capture:** low-level keyboard/mouse hooks installed on a dedicated thread that runs the
  required message loop (`input.rs` `start_hooks`); injected events are tagged and filtered
  to prevent echo loops; the local escape hotkey is never forwarded to the peer.
- **Inject:** `SendInput` with virtual-desktop absolute coordinates; short counts are
  logged on every path (inject *and* release — D-15).
- **Release:** an injected-input tracker records held keys/buttons; the watchdog and the
  stop path release exactly what this process pressed (`release_all_injected`), holding the
  tracker lock across state change + `SendInput` to avoid interleaving (F1).
- All 16 `unsafe` sites in this file carry `// SAFETY:` invariants (D-15).

## 6. Data and configuration

| Artifact | Location | Notes |
|---|---|---|
| `trust.json` | user config dir | device pins + capabilities; save failures propagated; durability (fsync/atomic-rename) **not yet audited** (threat model §6) |
| device private key | user config dir | never returned over RPC, never logged (verified) |
| `settings.json` | user config dir | clipboard/file-transfer settings; write failures surfaced as `persisted:false` (D-14) |
| stop flag | user config dir | emergency-stop persistence; read failure ⇒ stopped (fail-closed) |
| received files | configured save dir | opaque transfer ids, SHA-256 completion check |

## 7. Build & verification entry points

| What | Command (from `myMouse/`) |
|---|---|
| Backend / protocol / bridge tests | `cargo test --manifest-path backend/Cargo.toml --locked` (+ `shared/protocol`, `shared/android-bridge`) |
| Frontend tests / build | `npm ci && npm run test:ci && npm run build` |
| Android | `.\gradlew.bat assembleDebug testDebugUnitTest` (in `apps/android`) |
| Two-instance loopback harness | `npm run smoke` |
| Installer | `npm run dist` |
| Supply chain | `cargo deny --config ../deny.toml --manifest-path … check` (repo root `deny.toml`), `npm audit --omit=dev` |

CI (`.github/workflows/ci.yml`) runs the same commands; per-feature evidence lives in
`docs/testing/FEATURE_VERIFICATION_MATRIX.md`.

## 8. Deliberate design decisions (see ADRs)

- **ADR-0001:** Apache-2.0 license (patent grant; dependency inventory).
- **No Cargo workspace yet** (§1 above) — three lockfiles keep each crate's graph independent;
  conversion is tracked, not accidental.
- **Official GitHub actions only** — a security-sensitive repo minimizes third-party CI code.
