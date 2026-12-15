# myMouse

myMouse is a local-first software KVM app: share one keyboard and mouse across
nearby computers, with its own protocol, trust store, and interface. It is a
from-scratch alternative, not a wrapper around any installed application.

## Documentation

Repository-level documentation lives in [`../docs/`](../docs/). Start here:

- [`../docs/PROJECT_STATUS.md`](../docs/PROJECT_STATUS.md) — honest status
  summary and commit ledger.
- [`../docs/KNOWN_LIMITATIONS.md`](../docs/KNOWN_LIMITATIONS.md) — what the
  product does **not** do.
- [`../docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md) — system design and
  build/verification entry points.
- [`../docs/IMPLEMENTATION_ROADMAP.md`](../docs/IMPLEMENTATION_ROADMAP.md) —
  milestone plan (M0–M4).
- [`../docs/testing/FEATURE_VERIFICATION_MATRIX.md`](../docs/testing/FEATURE_VERIFICATION_MATRIX.md) —
  per-feature three-state evidence (Implemented / Tested / Hardware-verified).
- [`../docs/security/THREAT_MODEL.md`](../docs/security/THREAT_MODEL.md) —
  security assumptions and gaps.
- [`../docs/audit/INITIAL_AUDIT.md`](../docs/audit/INITIAL_AUDIT.md) — defect
  log and remediation plan.

Contribution guide: [`../CONTRIBUTING.md`](../CONTRIBUTING.md).

**Runtime-verified scope: Windows host ↔ Windows target, driven by the
two-instance pinned-TLS harness on this host.** Clipboard updates, small file
transfers, and a synthetic cursor crossing travel between two real backend
processes over the existing v2 pinned-TLS transport; the UI sends clipboard text
and offers/accepts files and refreshes on backend notifications. Production now
also has topology-backed `MouseMove` edge handoff, but it is unit-tested and
wired to the live Windows hook path — not physically tested. No two *separate
physical* PCs were available here, so all two-machine behaviour remains
harness-verified rather than field-verified. See the
[Phase 1 audit](../docs/phase1-audit.md).

A reproducible two-process loopback benchmark is available with
`npm run benchmark`; its report is [docs/benchmarks.md](../docs/benchmarks.md).
Those numbers are harness values on one host — not field latency, not a
physical two-PC session, and not a comparison with any upstream product.
The peer-liveness watchdog is implemented and unit-tested: it sends one v2
`Status` heartbeat per second, releases held injected input after more than
three seconds without a live frame from the peer that supplied that input, and
emits `inputLost`. Hardware-level
`SendInput` release and a real silent-peer interruption remain untested.

Android (`apps/android/`) and the Rust FFI crate (`shared/android-bridge/`) are
**built and JVM-tested on this Windows host, but not device-tested**: with the
Android SDK (platforms 34/35, build-tools 34.0.0) and JDK 21 present,
`gradlew.bat assembleDebug testDebugUnitTest` completes **BUILD SUCCESSFUL**
(debug APK ≈ 16.3 MB) and the JVM unit tests pass (13 tests across
TrustStoreCodec/PairingApproval/TlsProviderChoice). No emulator or physical
device run has happened, the UniFFI native library is not built, and remote
screen video is unimplemented — treat Android *runtime* behaviour as unverified.
See [`apps/android/README.md`](apps/android/README.md) for build
steps, Gradle tasks, permissions, and emulator smoke test instructions.
Mac (`apps/mac/`) remains a source-only scaffold on this Windows host. Remote
screen is unimplemented. Builds are **unsigned** until a code-signing certificate
is provided.

## What is included

- Electron + React desktop UI with a device dashboard, backend-driven adjacency
  layout view, and device-management panel. The view renders persisted topology;
  there is not yet a full drag-and-drop editor.
- Persistent per-install identity: a stable UUID and system-derived device name
  are stored in `device.json`. `Hello`, `localIdentity`, and mDNS discovery carry
  the real name; production input events are stamped with the connected peer's
  device ID.
- Rust backend with a versioned binary protocol, LAN (mDNS) discovery that
  advertises the real TLS listener port and certificate fingerprint, QR /
  six-digit or discovery-based `pairDiscovered` approval, pinned TLS 1.3 per
  pair, an adjacency layout model, and Windows low-level input capture/
  injection. Captured events cover key down/up, mouse buttons (including X1/X2),
  and wheel input; capture and injection share canonical key names for modifiers,
  navigation, F1–F24, and exact `VK(n)` values. Remote hotkey events are rejected
  from the wire.
- Two-instance end-to-end tests that link two backend processes over pinned TLS
  and verify a cursor crossing, exact clipboard text delivery, and exact file
  bytes (offer → accept → chunks → complete). A larger-file regression test
  covers multi-chunk transfers above 256 KiB.
- A reproducible benchmark harness (`npm run benchmark`) that records input
  delivery, clipboard/file throughput, cold connect, and idle CPU/RAM from two
  backend processes. Reconnect time is reported as unmeasured.
- A peer-liveness watchdog that reuses v2 `Status` heartbeats and releases held
  injected keys/buttons after a silent peer, without re-enabling injection.
- Pinned outbound connection RPC (`connectPeer`) that requires a verified
  64-hex SHA-256 fingerprint and rejects a mismatch with stored trust.
- Discovery-backed pairing RPCs: `discoveredPeers` lists nearby peers (id, name,
  address, port, fingerprint), a `discoveredPeer` notification is emitted when a
  peer is found, and `pairDiscovered { peerId, fingerprint, verified }` requires
  the full 64-hex fingerprint to be entered and marked verified out of band.
  The advertised fingerprint is only a hint; the backend connects with the
  supplied pin first and saves `trust.json` / the mutual-TLS client pin only
  after the pinned TLS handshake succeeds. Discovery alone never grants trust.
- A self-signed TLS identity generated on first run and persisted in the myMouse
  config directory. `localIdentity` exposes its public fingerprint and listen
  port; the private key is never returned over RPC or logged.
- A pinned inbound listener (`MYMOUSE_PORT`, default 24800) using mutual TLS:
  the client must present the certificate pinned for a trusted device, and its
  v2 `Hello` device ID must match that certificate. Untrusted peers are closed
  before any clipboard/file/input message is handled.
- Backend-to-UI notifications for clipboard/file events; the React app refreshes
  its state when they arrive.

## Prerequisites

- Windows 10/11 x64.
- Node.js 26+ and npm (the version CI and the verification host use — see
  [`../CONTRIBUTING.md`](../CONTRIBUTING.md)).
- Rust toolchain (stable) if building from source.
- For packaging: electron-builder downloads its Windows tooling on first use.

## Build from source

```powershell
cd myMouse
npm install
npm run build          # typecheck + Vite + Electron sources
npm run test -- --run  # frontend tests
npm run smoke          # two-instance pinned-TLS delivery smoke test
npm run benchmark      # measured two-process loopback report
npm run dist           # unsigned Windows build (see below)
```

`npm run dist` compiles the backend in release mode, builds the UI, and runs
electron-builder. Outputs:

- `myMouse/dist/win-unpacked/myMouse.exe` — portable unpacked app.
- `myMouse/dist/myMouse Setup 0.1.0.exe` — NSIS installer.
- `myMouse/dist/win-unpacked/resources/mymouse-backend.exe` — bundled backend.

Verify the artifacts with:

```powershell
powershell -File myMouse\installer\verify.ps1
```

## Install and first run

1. Run the NSIS installer (or `dist/win-unpacked/myMouse.exe` for the portable
   build). Choose "just me" unless you intentionally want a machine-wide
   install.
2. Windows Firewall will likely prompt on first launch. Allow myMouse on the
   **private network** so mDNS discovery and the pinned TLS listener can work.
   Blocking it prevents pairing.
3. Windows SmartScreen may warn because the build is unsigned. This is expected
   until a code-signing certificate is supplied.

### Launch at Windows start

**Autostart is off by default and stays off until you explicitly enable it.**
myMouse never silently enables autostart. If a future settings control offers
it, it will require your explicit action.

## Pairing two computers

1. Install myMouse on both machines and keep them on the same LAN.
2. On the host, start a pairing session. myMouse shows a QR code and a six-digit
   code.
3. On the joining machine, scan the QR code or enter the six-digit code, then
   confirm the host name that appears.
4. The host approves the request by entering the joining peer's device ID and
   full 64-hex fingerprint, ticking the out-of-band verification checkbox, and
   pressing Approve. Pairing codes are single-use. On approval the two installs
   exchange and pin a per-pair TLS certificate fingerprint. A wrong code or an
   unpinned certificate is rejected before input forwarding is enabled.
5. Grant only the capabilities you want (input, clipboard, files, screen).
   Capabilities can be revoked later from Device management.
6. To pair via discovery, keep both installs on the same LAN. The backend
   advertises over mDNS (`_mymouse._tcp.local.`) the **real TLS listener port**
   (default 24800, configurable with `MYMOUSE_PORT`; the old fixed discovery port
   45552 is gone) and the local certificate fingerprint as TXT records `port` and
   `fp`. The `discoveredPeers` RPC returns each discovered peer's id, name,
   address, port, and fingerprint; a `discoveredPeer` notification is emitted
   when a peer is found.
7. In Device management, compare the full fingerprint shown on the other
   machine, type it into **Confirm full fingerprint**, tick **I verified this
   fingerprint out of band**, then press Pair on **each** machine. This calls
   `pairDiscovered` with `peerId`, the full `fingerprint`, and `verified: true`.
   The mDNS fingerprint is unauthenticated, so it is never trusted by itself:
   the backend connects with the supplied pin first and saves `trust.json` and
   the mutual-TLS client pin only after the handshake succeeds. Discovery alone
   never grants trust or connects.
8. For a manual/verification path, **Settings → Show my fingerprint** still
   exposes this install's public fingerprint and listen port, and **Settings →
   Peer connection** (`connectPeer`) accepts the peer's address, device ID, and
   *verified* 64-hex fingerprint. There is no unpinned fallback. The discovery →
   pairing → auto-connect flow is implemented in the backend and covered by
   unit/integration tests here, but has not been verified between real physical
   PCs or a tablet.

## Control and layout

- Each physical monitor is a node. `layout.json` lives beside `device.json` in
  the per-user config directory. `setLayout` validates the topology, writes it
  atomically, applies it to the live hook, and emits `layoutChanged`;
  `getLayout` returns the current state to the UI. Missing `layout.json` means an
  empty layout; malformed or invalid JSON is an error, not silently replaced.
- A topology has `nodes` (`deviceId`, `monitorIndex`, `width`, `height`) and
  `edges` (`from`, `to`, `side`). IDs, dimensions, unique monitor slots, unique
  source/side edges, and edge endpoints are validated before persistence.
- `Layout::cross_from_index()` uses the shared crossing math. The production
  input bridge starts with no handoff target: ordinary captured input stays on
  this PC. A captured `MouseMove` that crosses a configured edge sends exactly
  one scaled move to the single connected peer whose ID matches the edge target,
  then forwards subsequent events to that peer until Escape/local stop. With no
  peer, a different peer, or after pause/escape, no handoff occurs.
- The two-instance harness still verifies a synthetic crossing forwarded to one
  peer over pinned TLS. Live Windows cursor handoff is implemented and
  unit-tested but has not been validated on two physical machines.
- Only one input source is active at a time. Injected events are filtered from
  capture so control cannot loop back.
- **Peer liveness:** the runtime sends one v2 `Status` heartbeat per second on
  the active connection. More than three seconds without a live frame from the
  peer that supplied input releases that injected input once and emits
  `inputLost`. Frames from other peers do not mask the silent source, and a
  fresh frame from the source clears the latch. The watchdog never writes the injection gate;
  Escape/local stop and emergency pause remain authoritative. Tracker and
  timeout behaviour is unit-tested; actual `SendInput` release is not
  hardware-audited.
- **Emergency stop:** Dashboard → **Emergency stop** pauses capture without
  unhooking OS hooks and releases held modifiers, returning control to the local
  host. **Resume input** resumes capture cleanly. Remote hotkey events are
  rejected from the wire; a local hotkey is the only escape path and is never
  trusted from a peer.

## Trust management

Paired devices, capability grants, and pinned fingerprints (including those
pinned by `pairDiscovered`) are stored in `trust.json` in the per-user config
directory. Device management now sends real `setDeviceCapabilities` and
`revokeDevice` calls; capability toggles are per device and are enforced for
every inbound message class. Invalid device IDs are rejected outright instead of
being sanitised into another device's trust entry. Revoking removes the pin, so
the peer must pair again. Incomplete `.part` files are removed when the last peer
disconnects, and only 16 incoming transfers can be active at a time.

## Known limitations

See [docs/KNOWN_LIMITATIONS.md](../docs/KNOWN_LIMITATIONS.md). In short:

- No injection into UAC prompts, the secure desktop, or locked sessions.
- Clipboard/file delivery is verified between two processes in test mode; no
  two-physical-PC session was run here. Discovery → pairing → auto-connect is
  implemented and unit/integration tested, but not verified on real hardware;
  full-fingerprint confirmation and explicit approval are still required on both
  peers. Remote screen is not implemented.
- Safety gates (capability enforcement, emergency stop, 250 events/s rate limit,
  bounded protocol decoding, hotkey rejection, strict IDs, one-time pairing
  codes, file size/count limits) are covered by unit/integration tests. TLS 1.3
  is configured at the rustls builder level; no live TLS 1.2 downgrade attempt
  was executed here. OS-level `SendInput` behaviour is covered by code paths and
  test-mode notifications, not by a hardware-level audit. The liveness watchdog
  is unit-tested and wired, but a physical peer loss with a held key/button was
  not exercised.
- Performance values in [docs/benchmarks.md](../docs/benchmarks.md) are two-process
  loopback data from one Windows host. They are not field latency, not a
  comparison with another KVM, and reconnect time is explicitly unmeasured.
- Windows capture/injection now maps key down/up, mouse buttons (including
  X1/X2), wheel events, canonical modifier/navigation/function keys, and exact
  `VK(n)` values. Complex layouts, IMEs, dead keys, and per-monitor DPI
  compensation remain incomplete.
- Production topology persistence and one-peer edge handoff are implemented and
  unit-tested, but there was no second physical PC/tablet to validate a live
  cursor crossing, multi-monitor geometry, or return-to-local movement. The
  layout view renders backend state; it is not a full visual editor.
- Android has a real pinned-TLS bridge implementation and **builds on this host**
  (`gradlew.bat assembleDebug` BUILD SUCCESSFUL, 13 JVM unit tests pass), but no
  emulator or physical device test has run and remote screen video is
  unimplemented; Mac is source-only on Windows.
- Builds are unsigned; autostart is off until you enable it.

## Development layout

```
myMouse/
  apps/android/     Android app sources (Kotlin pinned-TLS bridge; builds + JVM tests, no device run)
  apps/mac/         Apple Silicon Mac target/helper scaffold (Swift)
  electron/         Electron main, preload, JSON-RPC bridge
  src/              React UI
  shared/protocol/  Versioned binary message protocol
  shared/android-bridge/  Rust FFI bridge scaffold for Android
  backend/          Rust/Tokio backend (discovery, pairing, TLS, layout, input)
  scripts/          Two-instance smoke test
  installer/        Windows build and artifact verification
```

Repository-level documentation (limitations, benchmarks, audits, architecture)
lives in [`../docs/`](../docs/) at the repository root.

The test-mode backend (`--test-mode`) exists only for automated smoke tests. It
uses a fixed shared test certificate and a static peer list; production always
uses mDNS discovery and per-pair pinned certificates.

## License

Licensed under the **Apache License, Version 2.0** — see [`../LICENSE`](../LICENSE).
The trade-off and dependency-compatibility check are recorded in
[`../docs/adr/0001-license-selection.md`](../docs/adr/0001-license-selection.md).
Security reports: [`../SECURITY.md`](../SECURITY.md).
