# myMouse — Threat model

**Date:** 2026-12-15 · **Commit:** `1cf07ca` · **Status:** first version, derived from direct
source inspection recorded in `docs/audit/INITIAL_AUDIT.md` (§6 security posture). Every
"mitigation" below cites code that was read; none of it is claimed as *field-tested* — see
§5. Companion documents: `SECURITY.md` (reporting), `docs/adr/0001-license-selection.md`
(licensing), `deny.toml` (supply-chain gates).

## 1. What this product is (and why it is high-risk)

myMouse lets one machine **inject keyboard/mouse input into another machine over the LAN** and
move **clipboard contents and files** between them. Compromise of myMouse therefore means
compromise of the *human input channel* of the peer machine — the equivalent of a keylogger +
remote keyboard. The design goal is: **only a device the user explicitly paired may obtain that
power, and only over a channel that cannot be silently observed or altered.**

### Assets

| # | Asset | Impact if compromised |
|---|---|---|
| A1 | Input-control authority (who may inject input into this machine) | Full interactive control of the desktop session |
| A2 | Pairing trust store (`trust.json`: device id → pinned cert fingerprint + capabilities) | Silent enrollment of an attacker's device |
| A3 | Device private key (TLS client/server identity) | Impersonation of this device to its peers |
| A4 | Pairing secret (6-digit code + fingerprint binding) | On-path attacker joins the trust relationship |
| A5 | Clipboard contents (may contain passwords/tokens) | Credential theft |
| A6 | Files in transfer (and their SHA-256 completion record) | Data theft / tampering |
| A7 | Persistence integrity (emergency-stop flag, settings) | Bypass of fail-closed input stop across restart |
| A8 | Build/release integrity (deps, CI, artifacts) | Backdoored binaries for all users |

## 2. Trust boundaries

```
[ LAN: mDNS packets, TCP/TLS ]  ← boundary 1: untrusted network
        │
   backend (Rust/Tokio)  ── mutual TLS 1.3, pinned certs, v2 Hello gate
        │
[ local IPC: JSON-RPC ]  ← boundary 2: local process boundary (Electron ↔ backend)
        │
   Electron UI (React) / OS clipboard / hooks+SendInput
```

- **Boundary 1** is crossed only after: mDNS discovery → pairing (code + fingerprint) →
  explicit user approval → pinned mutual TLS → v2 `Hello` naming a *trusted* device whose
  presented certificate matches the pin (`main.rs:911-957`).
- **Boundary 2** is a same-machine channel: the backend trusts the local Electron process
  (validated JSON-RPC, `electron/ipcValidation.ts`). It is not authenticated beyond OS
  process identity.
- **Test mode** (`--test-mode`) uses a fixed shared certificate and static peer list —
  **never** production; it exists only for the automated harness.

## 3. Adversaries

| # | Adversary | Capability assumed |
|---|---|---|
| T1 | Passive LAN observer | Reads all traffic, sees mDNS advertisements |
| T2 | Active LAN attacker | MITM, spoof mDNS, replay captured traffic, open connections to our port |
| T3 | Unpaired remote host | Can reach the TLS listener; owns no trusted credential |
| T4 | Malicious *paired* peer | Holds a valid pinned credential (bug, stolen device, or social-engineered pairing) |
| T5 | Local attacker (malware / other user on this PC) | File-system access to config dir, can attempt IPC to the backend |
| T6 | Supply-chain attacker | Publishes a malicious dependency or poisons the build pipeline |
| T7 | Physical attacker | Direct device access (out of scope — see §4) |

## 4. Threats, mitigations, status

Status key: **✅ mitigation exists in code (read, not field-tested)** · **⚠️ partial** ·
**❌ open** (tracked where noted).

### Boundary 1 — network

| Threat | T | Mitigation (evidence) | Status |
|---|---|---|---|
| Passive sniffing of input/clipboard/files | T1 | TLS 1.3-only transport; no plaintext listener | ✅ `transport.rs` |
| MITM / server impersonation | T2 | Mutual auth (`client_auth_mandatory = true`) + **per-device SHA-256 cert pinning, no unpinned fallback** (`transport.rs:106-131`) | ✅ |
| Untrusted host injecting input | T3 | Inbound gate: v3 `Hello` must name a **trusted** device *and* match the pin **before** any stream reaches the dispatcher (`main.rs:911-957`); trust-before-hello is accepted design (audit M1) | ✅ |
| Replay of captured frames | T2 | **Per-connection anti-replay window** (P2-16, protocol v3): `InputEvent.seq` must be strictly increasing per exact connection (`network.rs::accept_input_sequence`); replayed/stale frames rejected with `inputRejected` before rate-limit/ownership; key/button UP exempt so a release is never lost; window dies with its connection (reconnect starts clean). TLS 1.3 already blocks on-wire MITM replay — this is app-layer defense-in-depth against a trusted-peer/dumb-replay/transport-redelivery | ✅ loopback-tested (3 unit tests); **no two-PC hardware replay run** |
| Downgrade to older protocol/transport | T2 | Single fixed v3 protocol (frame header + `Hello.version` gate, v2 rejected with `VersionMismatch`); TLS 1.3-only (no version negotiation downward) | ✅ (a *live* downgrade attack has never been run — audit §6) |
| mDNS spoof steering us to an attacker | T2 | Discovery only proposes candidates; the **pinned TLS handshake** must still succeed for the real peer, and pairing binds id+fingerprint | ✅ (cross-machine mDNS never tested — single host) |
| Pairing-code guessing / on-path capture | T2/T3 | Code compared in **constant time** (`pairing.rs`, mirrors `transport::constant_time_eq`); URI carries code+id, fingerprint must be supplied out-of-band | ✅ |
| Resource exhaustion via huge frames | T2/T3 | Frame/string length limits (`decode_rejects_*` protocol tests: huge length, declared>body, trailing bytes) | ✅ 11 protocol tests |
| DoS by connection flood | T2/T3 | ⚠️ bounded per-connection reads; **no global rate limiting** — local-network DoS is low-value but unmeasured | ⚠️ |

### Input authority (the crown jewel)

| Threat | T | Mitigation (evidence) | Status |
|---|---|---|---|
| Remote `Hotkey`/panic abuse from the wire | T2/T4 | Remote `Hotkey` messages **rejected from the wire**; PANIC sets sticky disable, revokes auth, closes socket | ✅ |
| Emergency stop lost across restart (fail-open) | T5 | `persist_input_stopped` written **before** ack (F2); corrupt/unreadable file **fails closed** to stopped (`main.rs:147-156`); D-14: write failure now logged + surfaced as `persisted:false` | ✅ |
| Stuck input when peer dies | T4 | Liveness watchdog: 1 Hz `Status`, >3 s silence → one-shot release of held input + `inputLost`; watchdog never writes `input_gate` | ✅ unit-tested; **hardware `SendInput` release never exercised** (README) |
| Trusted peer goes rogue (T4) | T4 | Revocation drops the live session; capabilities stored per peer; `revoke` clears InputRouter auth (Android parity) | ✅ code; **no misbehaving-peer simulation test** |
| Rogue local UI ordering the backend to enable input | T5 | Local IPC is trusted by design (same-user desktop app) — equivalent to the user pressing keys; validation prevents malformed requests, not malicious same-user intent | ⚠️ accepted: same-user local attacker already has keyboard access |

### Data assets (clipboard, files, persistence)

| Threat | T | Mitigation (evidence) | Status |
|---|---|---|---|
| Clipboard exfiltration | T4 | Only from the pinned peer session; size bounds + per-device caps; loop prevention | ✅ (image path PNG-only, D-13) |
| Malicious file write outside the download dir | T4 | Opaque transfer IDs (path-traversal-safe), SHA-256 completion check, size/chunk caps, 16-incoming cap, `.part` cleanup | ✅ two-instance tests incl. failure paths |
| Tampered file in transit | T2/T4 | SHA-256 verified at completion; TLS covers transit | ✅ |
| Trust-store tampering | T5 | `trust.save` failures **propagated** (not swallowed); **durability (fsync/atomic-rename) not audited** — a crash mid-write could corrupt it (corruption ⇒ load failure ⇒ *no* trust, which fails safe, but availability suffers) | ⚠️ audit §6 |
| Private key exfiltration via RPC/log | T5 | Key never returned over RPC and never logged (verified) | ✅ |
| Settings/stop-flag tampering | T5 | Same local-filesystem trust as the user; stop-flag corruption fails **closed** | ✅ |

### Supply chain (T6)

| Threat | Mitigation (evidence) | Status |
|---|---|---|
| Malicious/compromised Rust dependency | `deny.toml` + CI `cargo-deny` ×3: license allowlist, RUSTSEC advisories, wildcards banned, registry sources pinned; all green 2026-12-15 | ✅ gated (D-19: bincode-unmaintained accepted with documented reason) |
| Malicious npm dependency in the shipped app | `npm audit --omit=dev` = **0 production vulnerabilities**; CI copyleft-license gate on production deps | ✅ (22 *dev*-tooling advisories open — D-19 follow-up; they run in CI, not in shipped binaries) |
| Tampered build output | CI builds from lockfiles (`npm ci`, `cargo --locked`); artifact size/path validation | ⚠️ **no code signing yet** (no credentials) — users must verify checksums out-of-band until signing exists |
| Malicious CI action | Only official `actions/*` used; toolchains from runner images; cargo-deny installed from crates.io pinned | ✅ by construction (revisit if any third-party action is ever added) |

### Out of scope (explicit)

- **T7 physical attacks** (evil maid, cold boot, malicious USB): no disk encryption or
  secure-boot integration is attempted; the trust store and keys sit in the user config dir.
- **OS/browser vulnerabilities** unrelated to myMouse's own code.
- **Denial of service against the local machine** by its own user.
- **Side channels beyond constant-time code comparison** (timing on other paths, power/EM).

## 5. Verification status (read this before trusting the table)

- Every ✅ means **"the mitigation exists and was read in source, and its unit/integration
  tests pass on one host"** — not "an adversary was actually defeated".
- **Nothing here is hardware- or field-verified**: no second physical PC, no LAN adversary
  simulation, no live TLS-downgrade attempt, no evil-maid test (audit §6, and the
  three-state rules in `docs/testing/FEATURE_VERIFICATION_MATRIX.md`).
- The loopback two-instance harness runs both peers **on one machine** — it proves protocol
  and pinning logic, not network reality (mDNS across hosts, NAT, real NICs, DPI).

## 6. Open security work (tracked)

| Item | Where tracked |
|---|---|
| ~~Replay protection (seq enforcement)~~ **DONE** — P2-16: `InputEvent.seq` per-connection window in `network.rs::accept_input_sequence`, UP-exempt; tests `replay_guard_rejects_replays_and_stale_frames_but_never_blocks_key_up`, `replayed_input_frame_is_rejected_before_rate_limit_and_ownership`, `forwarded_events_carry_a_strictly_increasing_wire_sequence`, `input_event_round_trip_carries_sequence` (protocol v3) | closed here; ledger in `CHANGELOG.md` |
| `trust.json` fsync/atomic-rename durability audit | `INITIAL_AUDIT.md` §6 |
| Dev-dependency major upgrades (22 npm findings) | `INITIAL_AUDIT.md` D-19 / §12 8b |
| `// SAFETY:` comments on every `unsafe` block | `INITIAL_AUDIT.md` D-15 / §12 11 |
| Code signing / notarization | §5 of the audit (missing entirely) |
| Two-PC + Android/Mac field testing of all of the above | `FEATURE_VERIFICATION_MATRIX.md` |

## 7. Maintenance rule

Update this document in the same commit that changes a mitigation cited here. When a gap
closes, move it out of §6 **with its evidence** (test name, commit, or field-test record) —
never by deletion.
