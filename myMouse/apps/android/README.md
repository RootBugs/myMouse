# myMouse Android app

Source tree for the Android companion. There is **no APK in this workspace** and
**nothing was device-tested**: this host has Java but no Android SDK, no Android
NDK and no Gradle, and no installed `kotlinc`. Kotlin sources were type-checked
with the cached Kotlin 1.9.24 compiler against temporary local Android stubs;
that is a static syntax/type check, **not** an Android build. Real compilation
must happen on a machine with Android SDK/Gradle before any runtime claim is made.

## Status (honest)

| Area | Status | Notes |
|---|---|---|
| Bridge API (`MyMouseBridge`, `BridgeSession`) | Implemented, source-only | Pairing helpers, `connect`, `connectAndPair`, message send/receive, close. |
| Bridge selection | Implemented, source-only | `BridgeProvider`: real generated native binding if present → Kotlin `PinnedTlsBridge` → explicitly-labelled `StubMyMouseBridge` (network throws). |
| v2 wire codec | Implemented, source-only | `WireProtocol.kt` mirrors bincode 1.3 fixint LE + 2-byte LE version; frame header is `u32 BE`. Byte layout is pinned by the Rust golden test in `shared/android-bridge/src/transport.rs`. |
| Pinned TLS | Implemented, source-only | **Mutual** TLS. Server pinned by SHA-256 of the DER end-entity cert against 64 lowercase hex chars; hostname/CA chain cannot substitute; post-handshake pin re-check. Client side presents a **persisted per-device keypair** (Android Keystore alias `mymouse_device_identity`, generated once) via `X509KeyManager`; `SSLContext.init` is never called with `null` key managers. The backend production listener requires `client_auth_mandatory` + pinned client cert. **C1.** |
| Device client-cert fingerprint | Implemented, source-only | `PinnedTlsBridge.deviceClientCertFingerprint()`: SHA-256 over DER of this device's persisted client cert (lowercase hex; backend `certificate_fingerprint` parity), cached + persisted (SharedPreferences `mymouse_device_client_cert_sha256` when a `Context` is provided). Registered with the host through pairing. **C1.** |
| Pairing UI | Implemented, source-only | QR/manual code + host id + address/port + host-fingerprint; pairing code comes from host `pairingUri`. **C2 no self-grant:** no local trusted-device entry is written; trust is granted on the host by `approvePairing`; `PairApprove` on the pinned mutual-TLS socket is required. |
| File transfer UI | Implemented, source-only | Real v2 offer/accept/chunk/complete with SHA-256 and size verification, 64 MiB local cap, sanitized filenames. Requires a paired pinned host. |
| Remote screen touch input | Implemented, source-only | Touch gestures are encoded as backend-exact bincode `CapturedEvent` and sent as v2 `InputEvent` frames, `target` = peer local id, only to a trusted peer with input+screen. |
| Remote screen **video** | Not implemented | No decoder/renderer dependency; the UI says so and does not claim streaming. |
| Clipboard sync | Protocol supported, UI not implemented | Full v2 `ClipboardUpdate` encode/decode exists; there is no clipboard UI and no permission-safe user flow here. |
| Accessibility injection | Implemented with guards, **hardware-unverified** | Explicit user enablement, capability toggle, pinned-peer authorization, token-bucket limit (60/s, burst 8), sticky panic disable. Raw key injection is not possible via public APIs: keys are decoded but only a HOME/BACK/RECENTS whitelist is injected. |
| QR scanner | Source-only | Uses zxing dependency; needs camera permission/Play Services on a real device. |
| UniFFI native library | Not present | No UDL/generated classes/`.so` in this tree. `BridgeProvider` logs and falls through; it never fabricates JNI. |
| Kotlin static check | Passed, not an Android build | All `src/main/java/**/*.kt` compiled with cached Kotlin 1.9.24 against temporary Android/AndroidX stubs. |
| APK build / device test | **Not done** | Android SDK/NDK/Gradle unavailable. |

## Bridge API (`com.mymouse.android.bridge`)

- `MyMouseBridge.protocolVersion()`, `implementationName()` — honest diagnostics.
- `generatePairingCode()`, `buildPairingUri(code, peerId)`, `parsePairingUri(uri)`,
  `verifyCode(expected, entered)` — pure helpers matching `pairing.rs`.
- `normalizeFingerprint(value)` — accepts colons/spaces/uppercase, returns 64 lowercase hex chars.
- `suspend connect(request)` — mutual TLS + pin check + **v2 `Hello` FIRST** (version 2, device id/name); for already-trusted peers. **C2.**
- `suspend connectAndPair(request)` — mutual TLS + pinned server + **trusted v2 `Hello` first**, then `PairCode` once, requires `PairApprove`; no self-grant. **C2.**
- `PinnedTlsBridge.deviceClientCertFingerprint()` — SHA-256 DER fingerprint of this device's persisted client keypair; register it through host `pairingUri` + `approvePairing`. **C1.**
- `verifyCode(expected, entered)` — 6-digit check + constant-time comparison (`WireProtocol.constantTimeEquals`).
- `BridgeSession.send`, `awaitMessage`, listeners, `close` — one serialized writer, one reader coroutine.

`BridgeConnectRequest` carries host, port, peer id/name, pinned fingerprint,
pairing code, local device id/name and a timeout.

## Wire and pinning rules

Read from source, not guessed:

- `mymouse_protocol::encode` writes `u16 LE 2` then bincode 1.3 fixint LE
  `Message`. Enum tags are `u32 LE`; string/vec lengths are `u64 LE`; options are
  `u8`; structs have no names/padding.
- The Rust bridge and Windows backend wrap that with `u32 BE length` (1 byte..1 MiB).
  `WireProtocol.readFrame/writeFrame` do exactly this.
- The backend pins `sha256(DER end-entity certificate)` as lowercase hex and
  ignores intermediates and DNS names. The Kotlin trust manager and the
  post-handshake check do the same.
- **Mutual TLS (C1):** backend `bind_pinned` requires `client_auth_mandatory`
  and rejects a client cert whose `sha256(DER)` is not in `client_pins`. Android
  presents a persisted per-device keypair via `X509KeyManager`; the device's
  client-cert SHA-256 DER fingerprint is registered through host pairing
  (`pairingUri(peerId, fingerprint)` + `approvePairing(..., verified=true)`),
  which inserts it into `client_pins`. Never `SSLContext.init(null, ...)`.
- **v2 Hello first (C2):** `Hello { version = 2, device_id, name }` is the first
  frame on every pinned mutual-TLS connection; backend gates `PairCode` on the
  trusted-Hello connection. `PairCode` is sent once; `PairApprove` required.
  `PairingSession`/`PairSession` (shared + backend) are peer+fingerprint bound,
  one-time (`consume`), TTL=300s, constant-time; no self-grant.
- C2 host pairing contract (`PinnedTlsBridge.PAIRING_CONTRACT`; host endpoints
  are read-only `backend/src/main.rs`, NOT edited here):
  1. host `pairingUri(peerId=<deviceId>, fingerprint=<deviceClientCertFingerprint>)`
     → `mymouse://pair?code=<6-digit>&id=<hostId>`; session bound to THIS device + cert;
  2. host `approvePairing(code, peerId, fingerprint, verified=true)` → approves +
     grants trust + pins client cert (out-of-band full-fingerprint verification); NO self-grant;
  3. Android: pinned mutual TLS + v2 `Hello` first + one-time `PairCode` + `PairApprove`.

## InputEvent payload (backend-exact bincode `CapturedEvent`)

C3: `Message::InputEvent.payload` is **not** `MINP/1`. It is the exact
bincode 1.3 fixint little-endian `CapturedEvent` bytes the Windows backend
(`backend/src/network.rs::decode_captured_event`) deserializes, injected only
when `Message::InputEvent.target == local_device_id` (`can_inject`) and
`caps.input`:

- `Key` (variant 0): `key: String`, `ctrl`, `alt`, `shift`, `down` (bools u8)
- `Hotkey` (variant 1): inbound from a peer is **rejected**; never emitted
- `MouseMove` (variant 2): `x`, `y` i32 LE
- `MouseButton` (variant 3): `button` u32 LE (`Left`0 `Right`1 `Middle`2 `X1`3 `X2`4),
  `down` u8, `x`, `y` i32 LE
- `MouseWheel` (variant 4): `delta`, `x`, `y` i32 LE

Strings are `u64 LE` length + UTF-8; structs have no padding; `Message::InputEvent`
still uses `target: String` + `u64 LE` payload length inside the v2
`u16 LE version 2` + u32-LE-variant `Message`, `u32 BE` frame. Android
`InputEventCodec` emits/consumes exactly these bytes; Android `Kind.SWIPE/HOME/
BACK/RECENTS` are local injection kinds and are not sent to a backend.
Golden vectors pin the bytes in `shared/android-bridge/src/protocol.rs` and
`shared/android-bridge/src/transport.rs`. Decoding rejects truncated, oversized,
unknown, or out-of-range input. Raw key injection is not available via public
Accessibility APIs; `Key`/`MouseWheel` are not injected on Android.

## Safety / panic

- No input path is active until the user enables `MyMouseAccessibilityService` in
  Android settings and the `cap_input` toggle is on.
- `InputRouter.authorize(peerId, fingerprint)` is called only by a paired,
  pinned session; revocation happens on session close.
- C4/H1: `InputRouter.isAuthorized` re-checks panic, current peer, fingerprint
  (session pin == stored pin == authorized pin, constant-time), trust (device
  still in trust store), and per-device `input` capability **plus** the live
  global toggle on every event; `Message::InputEvent.target` must equal this
  device's local id. Revocation (`TrustedDevicesActivity` revoke) removes trust,
  closes the pinned session, clears `SessionRegistry.current`, revokes cached
  InputRouter auth, and cancels any pending gesture.
- Token bucket: 60 events/second, burst 8; excess is dropped and logged.
- Settings → **PANIC: disable input now** sets a sticky disable, revokes
  authorization, clears pending gesture state and closes the socket. Clearing
  requires the explicit **Re-enable input** button.

## Gradle tasks (not run in this environment)

Android SDK/NDK/Gradle were not installed on this Windows host. `gradlew.bat` is a placeholder; run `gradle wrapper` on a machine with Gradle, or install the wrapper JAR, before using the wrapper.

```powershell
# From myMouse/apps/android
gradle wrapper                 # generate wrapper jar if missing
.\gradlew.bat :app:assembleDebug
.\gradlew.bat :app:lintDebug
.\gradlew.bat :app:testDebugUnitTest
.\gradlew.bat :app:connectedDebugAndroidTest  # requires emulator/device
```

## Emulator smoke test (not run here)

No emulator/device was available. On a machine with Android SDK + emulator:

1. Create/start an emulator (API 26+; API 35 recommended): `avdmanager create ...` / `emulator -avd <name>`.
2. Build and install: `.\gradlew.bat :app:installDebug`.
3. Launch app and confirm MainActivity renders and navigation buttons open Pairing, Trusted devices, File transfer, Remote screen, and Settings.
4. In Settings, open Accessibility settings and confirm the myMouse service is listed; enable it only for testing.
5. Pairing flow: enter a 6-digit code and host id; host `pairingUri` + `approvePairing` (with this device's client-cert SHA-256) must approve; confirm NO local trusted-device entry is created (no self-grant).
6. QR flow: scan a `mymouse://pair?code=123456&id=host1` QR and confirm fields populate.
7. File transfer: with no paired session, confirm the UI refuses and says no transfer will be attempted; then repeat with a real paired, files-enabled host to verify offer/chunk/verify.
8. Remote screen: confirm placeholder clearly states streaming is not implemented.
9. Capture `adb logcat` and screenshot for evidence. Do **not** claim device verification without this run.

## Real device verification required

Before calling Phase 3 shipped: build APK on SDK-equipped machine, run emulator smoke test, then verify on a real Android device with a real Windows host (pairing, pinned TLS rejection, input injection, panic disable, file transfer, QR scan).
