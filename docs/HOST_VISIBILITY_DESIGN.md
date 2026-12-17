# Task 2 — host-visibility notification for unknown-cert untrusted peers (DESIGN NOTE, NOT IMPLEMENTED)

> **STATUS 2026-12-17 (moved here from `backend/tests/` per audit D-05): NOT IMPLEMENTED,
> and the requirement below is unreachable as written — by design.**
>
> `transport.rs` rejects any client certificate whose fingerprint is not already in
> `client_pins` **during the TLS handshake** (`PinnedClientVerifier::verify_client_cert`,
> `client_auth_mandatory = true`). That pin gate is intentional security: an unknown cert
> never completes mutual TLS, so the trigger condition below ("an untrusted peer completes
> pinned mutual-TLS presenting an unknown cert") **cannot occur**. The note's own
> "Minimal channel design → transport.rs" section would require weakening the pin gate to
> make it occur — deliberately NOT done.
>
> **The reachable variant of this feature that *is* real** (audit D-05, still open): a peer
> that *is* pinned but gets rejected at `authorize_inbound_hello` (e.g. trust revoked, all
> capabilities disabled) produces only an `inboundRejected` notification with a reason
> string — **no fingerprint, no device name** — so the host UI cannot offer a re-pairing
> flow. That is the implementable gap; if this feature is ever built, build that one.
>
> This file lives in `docs/` (not `backend/tests/`) so it is discoverable; it is a dated
> design record, not a claim of implementation. See `docs/audit/INITIAL_AUDIT.md` D-05.

Scope of THIS job owns only `backend/src/pairing.rs`, `backend/src/main.rs`,
`backend/src/network.rs`, `backend/tests/**`. The required change below cannot
be completed without touching `backend/src/transport.rs`, which is **not**
owned here. Task 1 (constant-time `PairSession::matches` / `is_bound_to`) IS
implemented; this note does NOT claim task 2 was implemented.

## Requirement recap

When an **untrusted** peer completes pinned mutual-TLS v2 `Hello` presenting a
client-certificate SHA-256 fingerprint that is **not already in `client_pins`**,
surface a host-local notification carrying:
- joining peer id (`Message::Hello.device_id`)
- device name (`Message::Hello.name`)
- full (64-hex lowercase) client-cert fingerprint

so the host UI can call the EXISTING `pairingUri(peerId, fingerprint)` and then
`approvePairing(code, peerId, fingerprint, verified=true)`. Approval stays
strictly **host-local**: never auto-approve, never accept approval over the
peer TLS connection, and an untrusted peer's inbound frames must remain
un-dispatched until trust is granted host-side.

## Current blocker (verified in this tree)

`backend/src/transport.rs` `PinnedClientVerifier::verify_client_cert`
(used by `Server::bind_pinned`, `client_auth_mandatory = true`, TLS1.3-only)
currently returns `Err(RustlsError::General("unpinned client certificate"))`
for any client cert whose SHA-256 fingerprint is not already in
`pins` (== `AppState::client_pins`, an `Arc<RwLock<...>>` shared with
`Server::bind_pinned`). A peer whose fingerprint is not already pinned
therefore **cannot complete the TLS handshake**, so `Server::accept()` never
yields it, `gate_inbound_stream` is never called, and no notification can be
emitted. `authorize_inbound_hello` (`main.rs`) would additionally drop it
(`!st.trust.is_trusted(device_id)` / cert mismatch -> `None` ->
`inboundRejected`). The triggering condition in the requirement can only exist
if `transport.rs` is changed. `transport.rs` is owned by another party:
**cross-owner need** (see bottom).

## Existing pieces to reuse (do not re-add)

- `main.rs::emit(serde_json::Value)` — prints one JSON notification line on
  stdout (host IPC); existing notifications include `inboundRejected`,
  `inboundPeer`, `discoveredPeer`. Add a new `notification` name, e.g.
  `"untrustedPeerPairingRequest"`.
- `pairing::PairSession` (`pairing.rs`) — `PairSession::new(peer_id)`,
  `bind_peer`, `pairing_uri`, `matches` (constant-time),
  `is_bound_to` (constant-time), `approve`. `pairingUri` ALREADY calls
  `session.bind_peer(peer_id, fingerprint)` and inserts into
  `st.pairing_sessions` keyed by generated `code`, returning
  `mymouse://pair?code=...&id=...`.
- RPC `"pairingUri"` (`main.rs`, `"pairingUri" => ...`) — host-local, reads
  `peerId` + `fingerprint`, `is_valid_id`, `is_hex_fingerprint`, binds,
  returns URI. Called by host UI on receipt of the notification.
- RPC `"approvePairing"` (`main.rs`, `"approvePairing" => ...`) — host-local
  over the backend's own stdin IPC (NOT reachable from any `PeerStream`),
  requires `verified==true`, `is_valid_id`, `is_hex_fingerprint`, session
  `matches(code)`, `is_bound_to(peer_id, fingerprint)`, constant-time pinned
  check, `session.approve()`, then grants trust (`st.trust.grant_if_absent`,
  `set_fingerprint`, save `trust.json`) and inserts lowercased fingerprint
  into `st.client_pins`. `code` comes from the `pairingUri` output.
- `AppState::client_pins` (`main.rs`, `ClientPinMap`) — check
  `pins.read().map(|m| m.contains_key(&fp_lowercase))`.
- `transport::PeerStream::peer_fingerprint()` — full 64-hex lowercase SHA-256
  of the peer's client cert (set in `PeerStream::from_server`).
- `network::attach_inbound` — only called for a peer that already passed
  `gate_inbound_stream`; do NOT attach untrusted peers.

## Minimal channel design

### transport.rs (OWNED BY ANOTHER PARTY — required, cannot do here)
1. `PinnedClientVerifier::verify_client_cert`: keep cryptographic verification
   (client must prove possession of the cert key) but STOP requiring
   `pins.contains_key`. Distinguish `KnownPinned` vs `UnknownClientCert`.
   Either (a) accept `Ok(ClientCertVerified::assertion())` and forward the
   connection, letting app layer drop it, or (b) return a new signal. Simplest
   compatible: accept at TLS, forward `PeerStream`, let `main.rs` decide. A
   "pairing mode" flag on `bind_pinned` could keep the current strict pinned
   behavior for already-trusted operation while opening a separate,
   non-dispatching accept lane for unknown-cert peers.
2. `PeerStream::from_server` already captures `peer_fingerprint`; ensure it is
   set for unknown certs too. Expose the negotiated state if needed.
3. Carry `peer_name`: `Message::Hello.name` is read at app layer; no transport
   change needed for name.

### network.rs (OWNED)
- `network::start(...)` receives `Arc<Mutex<AppState>>`; notification can be
  emitted from `main.rs`, no new Network state strictly required.
- `attach_inbound` must remain called only after `gate_inbound_stream` returns
  Ok. Add a separate non-dispatching path for the notification; never route
  untrusted inbound messages to clipboard/input/file handling.

### main.rs (OWNED)
Exact edit points:
1. `async fn gate_inbound_stream(state, stream) -> Result<String, String>`
   (`main.rs`): after reading the first frame and verifying
   `Message::Hello { version == PROTOCOL_VERSION, device_id, name }`, BEFORE
   `authorize_inbound_hello` rejects, capture:
   `presented = stream.peer_fingerprint()` (already read here),
   `peer_id = device_id`, `peer_name = name`.
   Call a new `notify_unknown_untrusted_peer(state, peer_id, peer_name, presented)`.
2. `fn authorize_inbound_hello(...)` (`main.rs`): keep returning `None` for
   untrusted/unknown; the notification is emitted independently and does not
   change the `None` result. Still reject. Still require
   `st.trust.is_trusted` + `st.trust.allows_peer` + constant-time pinned
   fingerprint match for DISPATCH; notification only.
3. New `fn notify_unknown_untrusted_peer(state, peer_id, peer_name, fp)`:
   - require `fp` is 64-hex lowercase (reuse `is_hex_fingerprint`);
   - require `!st.trust.is_trusted(peer_id)` (untrusted);
   - require `!st.client_pins.read()?.contains_key(&fp_lowercase)`
     (fingerprint NOT already in `client_pins`);
   - `emit(json!({ "notification": "untrustedPeerPairingRequest",
       "peerId": peer_id, "deviceName": peer_name, "fingerprint": fp_lowercase }));`
   - do NOT insert into `client_pins`, do NOT grant trust, do NOT auto-approve,
     do NOT mark session approved. Notification only.
4. `async fn accept_inbound_loop(...)` (`main.rs`):
   call `gate_inbound_stream`; on `Err`, still emit existing `inboundRejected`;
   the notification in (2/3) happens inside `gate_inbound_stream`. Unknown-cert
   peers (once transport forwards them) flow through here without being
   attached. NOTE: with current `transport.rs`, this arm is unreachable for
   unknown-cert peers because TLS rejects them first.
5. Pairing-approval safety already holds: `approvePairing` is only reachable
   via host stdin (`run_ipc` reads `stdin` lines); `gate_inbound_stream` only
   routes `Message::Hello` then hands a TRUSTED stream to `network::attach_inbound`;
   pairing RPCs are NOT `mymouse_protocol::Message` variants. Keep it that way:
   never read `approvePairing`/approval from a `PeerStream`. Never auto-approve.

### Existing API surface used by host UI (no edits needed here, listed for the UI owner)
- `pairingUri(peerId, fingerprint)` -> `mymouse://pair?code=CODE&id=...`
- `approvePairing(code, peerId, fingerprint, verified=true)` (host-local)

## Ordering / safety requirements for implementation
- Emit notification only AFTER pinned mutual TLS completed (client proved key
  possession) AND first frame is v2 `Hello` (`version == PROTOCOL_VERSION`).
- Notification must not itself change trust/pins/sessions.
- Unknown-cert peer must not be dispatched any inbound message before host
  approval; after `approvePairing`, `client_pins` gains fingerprint, trust
  gains peer, peer must re-gate (re-present Hello) on its connection to pass
  `authorize_inbound_hello`.
- `pairingUri` + `approvePairing` both re-validate `is_valid_id` /
  `is_hex_fingerprint`; `approvePairing` re-checks constant-time `is_bound_to`
  and `matches`; `verified=true` required. Host-local only.

## Cross-owner needs
- `backend/src/transport.rs` (NOT owned in this job): `PinnedClientVerifier`
  must stop rejecting unknown client certs for the notification lane and forward
  those `PeerStream`s; expose `peer_fingerprint` for unknown certs. Without it,
  the triggering condition cannot occur; task 2 cannot be implemented within
  network.rs/main.rs alone.
- Host UI / electron (NOT owned): consume `untrustedPeerPairingRequest`, then
  call `pairingUri(peerId, fingerprint)` and `approvePairing(code, peerId,
  fingerprint, verified=true)`. Full-fingerprint out-of-band human verification
  remains mandatory.
