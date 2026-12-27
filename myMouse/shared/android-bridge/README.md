# myMouse Android Bridge (Rust crate)

FFI-shaped primitives shared with the Android app. The crate reuses
`mymouse-protocol` for the wire format; it never defines a second protocol.

## Status (honest, source-only unless stated)

| Area | Status | Notes |
|---|---|---|
| Protocol encode/decode | Implemented + host-tested | Reuses `mymouse-protocol` v3 (`u16 LE version 3` + bincode 1.3 fixint LE `Message`; `InputEvent` carries the P2-16 anti-replay `seq`). |
| Length-prefixed frames | Implemented + host-tested | `u32 BE payload length` + payload; `MAX_FRAME_LEN = 1 MiB`. `encode_frame`, `decode_frame`, `frame_length`, `is_valid_frame_length`. |
| Golden wire bytes | Implemented + host-tested | `input_event_frame_matches_kotlin_wire_layout` pins the exact bytes that `WireProtocol.kt` must emit. |
| Pin helpers | Implemented + host-tested | `normalize_fingerprint` (colon/space/case tolerant -> 64 lowercase hex) and `certificate_fingerprint` (SHA-256 of DER end-entity cert), matching the Windows backend. |
| Pairing code/URI/session | Implemented + host-tested | 6-digit code, `mymouse://pair?code=&id=`, TTL-checked in-memory session. `PairingSession` is aligned with backend `PairSession` (`backend/src/pairing.rs`, read-only): `CODE_TTL` = 300s; `matches` constant-time + unexpired + unconsumed; `bind_peer(peer, client_cert_sha256)` (validated id + 64-hex fp, lowercased, no rebind, rejects consumed/approved/expired); `bound_peer_id` / `bound_fingerprint` / `is_bound_to`; `approve` requires a bound peer + fingerprint; `consume` one-time after approval; no self-grant. See `pairing.rs`. |
| Trust model | Implemented + host-tested | Capabilities, records, JSON store load/save. |
| Discovery model | Implemented + host-tested | Shared peer model and service-name parsing; Android NSD runtime lives in platform code, not here. |
| Pinned TLS socket runtime | **Source-only in Kotlin**, not in this crate | Rust crate has config/fingerprint helpers only; the live TLS socket is `PinnedTlsBridge.kt` (`javax.net.ssl`) in `apps/android`. |
| UniFFI bindings | **Scaffolded** | `uniffi/mymouse_bridge.udl` and `uniffi/README.md` describe the intended export surface; no generated Kotlin classes or `.so` were produced in this environment. `BridgeProvider` must only use a generated class when one is actually present. |
| APK / device verification | **Not done** | No Android SDK/NDK/Gradle on this host. |

## Host verification (actually run here)

```powershell
& "$env:USERPROFILE\.cargo\bin\cargo.exe" test --manifest-path myMouse/shared/android-bridge/Cargo.toml
```

31 tests pass on the host toolchain (protocol/framing/fingerprint, backend-aligned `PairingSession` C1/C2, and byte-exact `CapturedEvent` C3 regression tests).
Host tests do **not** prove Android runtime behaviour, TLS handshake with a real
Windows host, or accessibility injection.

## Wire contract (do not drift)

- Transport frame: `u32 big-endian length` + exactly that many payload bytes.
  Length must be `1..=1_048_576`; trailing bytes are rejected by `decode_frame`.
- Payload: bincode 1.3 `serialize()` defaults (fixint, little-endian):
  enum variant `u32 LE`; string/vec length `u64 LE`; `Option` = `u8` 0/1;
  `bool` = `u8`; struct fields in declaration order; 2-byte LE version header = 2.
- TLS identity: SHA-256 hex of the **DER end-entity certificate only**, compared
  to the pinned value (lowercase, 64 hex digits). No CA chain or DNS name is
  accepted as an alternative trust anchor. SNI `mymouse.local` matches the backend.
- Mutual TLS (C1): the backend production listener (`bind_pinned`, read-only)
  requires `client_auth_mandatory` and pins the **client-certificate** SHA-256
  fingerprint. Android presents a persisted per-device keypair
  (`X509KeyManager`, `PinnedTlsBridge.kt`); `transport::certificate_fingerprint`
  computes the SHA-256 DER fingerprint; `transport::fingerprint_eq` /
  `constant_time_eq` compare in constant time; `transport::is_valid_id` /
  `transport::is_hex_fingerprint` match backend validation. The device's
  client-cert fingerprint is registered through host pairing
  (`pairingUri(peerId, fingerprint)` + `approvePairing(code, peerId, fingerprint, verified=true)`).
- Hello first (C2): `transport::hello_message(device_id, name)` builds the
  myMouse **v2 `Hello`** (`PROTOCOL_VERSION` = 2); it MUST be the first frame on
  a pinned mutual-TLS connection. Then `PairCode` once; require `PairApprove`.
  `transport::is_valid_id` rejects malformed device ids.
- No self-grant (C2): `PairingSession` never grants trust; trust/pinning is
  granted on the host by `approvePairing`, separate from this in-memory state.
- `Message::InputEvent.payload` carries **backend-exact `CapturedEvent`** bytes
  (C3): bincode 1.3 fixint LE `CapturedEvent` from `backend/src/input.rs`
  (`Key`/`MouseMove`/`MouseButton`/`MouseWheel`; inbound `Hotkey` rejected).
  `InputEventCodec.kt` mirrors this; `encode_captured_event` is the Rust
  reference. Golden vectors in `src/protocol.rs` pin exact bytes. Backend only
  injects when `Message::InputEvent.target == local_device_id` (`can_inject`)
  and `caps.input`. `Message::InputEvent`'s own framing inside `mymouse-protocol`
  is unchanged.

## UniFFI / Android NDK (not run in this environment)

With NDK installed:

```powershell
cargo install cargo-ndk uniffi-bindgen-cli@0.28
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cargo ndk -t arm64-v8a -o ../apps/android/app/src/main/jniLibs build --release --manifest-path Cargo.toml
# Generate Kotlin bindings from uniffi/mymouse_bridge.udl (scaffold) with uniffi-bindgen.
```

Generated bindings must implement `MyMouseBridge` and be placed under
`apps/android/app/src/main/java/com/mymouse/android/bridge/generated/` to be
selected by `BridgeProvider`. Until then the Kotlin pinned-TLS bridge is used.
