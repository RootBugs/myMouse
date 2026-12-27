//! Peer session runtime.
//!
//! Owns the outbound pinned-TLS connection and every accepted inbound
//! connection, dispatches protocol messages to the existing clipboard/file
//! managers, and gives synchronous/async RPC handlers a safe channel-based
//! way to send outbound messages.

use crate::clipboard;
use crate::file_transfer::TransferRecord;
use crate::identity::Identity;
use crate::input::{CapturedEvent, InputBridge};
use crate::transport::{Client, PeerStream};
use crate::trust::Capabilities;
use crate::{emit, AppState};
use mymouse_protocol::{ClipboardKind, Message};
use serde_json::json;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const MAX_INPUT_EVENTS_PER_SECOND: usize = 250;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(1);
const INPUT_WATCHDOG_TIMEOUT: Duration = Duration::from_secs(3);

/// Maximum time an acked send waits for the runtime/writer to resolve it
/// before failing. Without this, `sendClipboard`/`offerFile`/pairing can hang
/// forever when no runtime or writer ever resolves the ack.
pub const SEND_ACK_TIMEOUT: Duration = Duration::from_secs(10);
/// Bound on the per-connection outgoing frame queue. A slow or stopped peer
/// can no longer grow memory without limit; producers get an explicit error
/// (or apply backpressure) once the queue is full.
pub const OUTGOING_QUEUE_CAPACITY: usize = 1024;

/// True only when `now` is later than `last` by strictly more than `timeout`.
/// Reversed clocks never make a connection look stale.
pub fn liveness_expires(last: Instant, now: Instant, timeout: Duration) -> bool {
    match now.checked_duration_since(last) {
        Some(elapsed) => elapsed > timeout,
        None => false,
    }
}

/// A duplicate `FileTransferAccept` is rejected by the transfer manager with
/// this exact error. It must be ignored at the dispatch site: treating it as a
/// transfer failure would kill a healthy in-progress transfer.
fn is_duplicate_accept_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::PermissionDenied
        && error.to_string() == "transfer is not offered"
}

/// Capability flags are enforced for every inbound message class, not just
/// during the Hello handshake. File control messages require `files` too; a
/// revoked peer has no capabilities and cannot manipulate transfers.
fn message_allowed_by_capabilities(capabilities: Option<&Capabilities>, message: &Message) -> bool {
    let is_file_message = matches!(
        message,
        Message::FileTransferOffer(_)
            | Message::FileTransferAccept { .. }
            | Message::FileTransferReject { .. }
            | Message::FileTransferChunk(_)
            | Message::FileTransferComplete { .. }
            | Message::FileTransferCancel { .. }
    );
    let Some(capabilities) = capabilities else {
        return !matches!(
            message,
            Message::InputEvent { .. } | Message::ClipboardUpdate(_)
        ) && !is_file_message;
    };
    match message {
        Message::InputEvent { .. } => capabilities.input,
        Message::ClipboardUpdate(_) => capabilities.clipboard,
        _ if is_file_message => capabilities.files,
        _ => true,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TransferOwnership {
    Outgoing,
    Incoming,
    /// Either side may end a transfer: the sender cancels its offer while the
    /// receiver may cancel an accepted transfer before completion.
    Either,
}

fn transfer_message_target(message: &Message) -> Option<(&str, TransferOwnership)> {
    match message {
        Message::FileTransferAccept { transfer_id }
        | Message::FileTransferReject { transfer_id, .. } => {
            Some((transfer_id, TransferOwnership::Outgoing))
        }
        Message::FileTransferCancel { transfer_id, .. } => {
            Some((transfer_id, TransferOwnership::Either))
        }
        Message::FileTransferChunk(chunk) => {
            Some((&chunk.transfer_id, TransferOwnership::Incoming))
        }
        Message::FileTransferComplete { transfer_id } => {
            Some((transfer_id, TransferOwnership::Incoming))
        }
        _ => None,
    }
}

fn reject_message(device_id: &str, reason: &str) -> serde_json::Value {
    json!({
        "notification": "messageRejected",
        "deviceId": device_id,
        "reason": reason,
    })
}

fn message_allowed_by_ownership(state: &AppState, peer_device_id: &str, message: &Message) -> bool {
    match transfer_message_target(message) {
        None => true,
        Some((transfer_id, TransferOwnership::Outgoing)) => {
            state.transfers.owns_outgoing(transfer_id, peer_device_id)
        }
        Some((transfer_id, TransferOwnership::Incoming)) => {
            state.transfers.owns_incoming(transfer_id, peer_device_id)
        }
        Some((transfer_id, TransferOwnership::Either)) => {
            state.transfers.owns_outgoing(transfer_id, peer_device_id)
                || state.transfers.owns_incoming(transfer_id, peer_device_id)
        }
    }
}

/// Final gate before an event reaches the OS. `enabled` is the user-controlled
/// emergency stop; `target` must be this machine; hotkeys are local-only.
fn can_inject(
    capabilities: Option<&Capabilities>,
    target: &str,
    local_device_id: &str,
    enabled: bool,
    event: &CapturedEvent,
) -> bool {
    enabled
        && target == local_device_id
        && !matches!(event, CapturedEvent::Hotkey(_))
        && capabilities.map(|caps| caps.input).unwrap_or(false)
}

/// A `Message::InputEvent` carrying a key/button UP. UP events must never be
/// dropped or rate-limited away, or a key/button can stay stuck on the target.
fn is_key_or_button_up_message(message: &Message) -> bool {
    match message {
        Message::InputEvent { payload, .. } => is_input_key_or_button_up_payload(payload),
        _ => false,
    }
}

/// Whether an `InputEvent` payload is a key/button UP event. UP events must
/// never be dropped. Payloads that fail to decode are treated as not-UP (they
/// are rejected separately by `decode_captured_event`).
pub fn is_input_key_or_button_up_payload(payload: &[u8]) -> bool {
    decode_captured_event(payload)
        .map(|event| event.is_key_or_button_up())
        .unwrap_or(false)
}

/// Decode an input payload with a byte budget equal to the frame size. A
/// hostile length prefix can never make bincode reserve gigabytes.
fn decode_captured_event(payload: &[u8]) -> Option<CapturedEvent> {
    use bincode::Options;
    bincode::options()
        .with_fixint_encoding()
        .with_limit(payload.len() as u64)
        .deserialize_from(std::io::Cursor::new(payload))
        .ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PeerKey {
    Outbound,
    Accepted(u64),
}

struct OutgoingFrame {
    message: Message,
    ack: Option<oneshot::Sender<Result<(), String>>>,
}

struct InboundFrame {
    key: PeerKey,
    generation: u64,
    peer_device_id: String,
    /// Fingerprint of the client certificate presented on an accepted stream.
    peer_fingerprint: Option<String>,
    message: Message,
}

struct Connection {
    tx: mpsc::Sender<OutgoingFrame>,
    tasks: Vec<JoinHandle<()>>,
    generation: u64,
    peer_device_id: String,
}

/// Identity of one exact connection instance. Setup frames such as `Hello`
/// must carry this ticket so a replaced connection cannot receive them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionTicket {
    pub peer_device_id: String,
    pub generation: u64,
}

enum RuntimeCommand {
    Send {
        message: Message,
        /// Explicit destination for topology handoff frames. `None` keeps the
        /// legacy outbound-first one-peer selection for other message classes.
        target: Option<String>,
        ack: oneshot::Sender<Result<(), String>>,
    },
    DisconnectPeer {
        peer_device_id: String,
        ack: oneshot::Sender<()>,
    },
    AttachOutbound {
        stream: PeerStream,
        peer_device_id: String,
        ack: oneshot::Sender<ConnectionTicket>,
    },
    SendToConnection {
        message: Message,
        ticket: ConnectionTicket,
        ack: oneshot::Sender<Result<(), String>>,
    },
    AttachInbound {
        stream: PeerStream,
        peer_device_id: String,
        ack: oneshot::Sender<Result<(), String>>,
    },
    ConnectionClosed {
        key: PeerKey,
        generation: u64,
        peer_device_id: String,
    },
    /// Generate and queue exactly one more outgoing file chunk. Re-queuing
    /// through the command channel lets the runtime service heartbeats, inbound
    /// frames and cancellation between chunks instead of blocking on a full
    /// file-sized synchronous drain.
    PumpFileTransfer {
        transfer_id: String,
        peer: PeerKey,
        generation: u64,
        peer_device_id: String,
    },
    Status {
        ack: oneshot::Sender<bool>,
    },
    Shutdown,
}

/// Cloneable handle used by RPC handlers and test-mode crossing code.
#[derive(Clone)]
pub struct PeerRuntimeHandle {
    commands: mpsc::UnboundedSender<RuntimeCommand>,
    /// Cloneable slot for this install's TLS identity, used by mutual-TLS
    /// outbound connections. Test mode never sets it.
    identity: Arc<Mutex<Option<Arc<Identity>>>>,
    /// Emergency stop shared with the RPC layer. Injection is blocked while
    /// false even if a trusted peer is still attached.
    input_gate: Arc<AtomicBool>,
    /// Synchronous mirror of the connection table for the OS input hook: local
    /// events are only swallowed when there is actually a peer to send to.
    peer_connected: Arc<AtomicBool>,
    /// Synchronous view of the peer selected for outbound messages. The input
    /// bridge reads this so frames are addressed to the actual peer, never to
    /// this machine's own device ID.
    active_peer_id: Arc<Mutex<Option<String>>>,
}

impl PeerRuntimeHandle {
    /// Install this install's TLS identity for outbound mutual-TLS handshakes.
    pub fn set_identity(&self, identity: Arc<Identity>) {
        *self.identity.lock().unwrap() = Some(identity);
    }

    /// Emergency stop: blocks every inbound input event without dropping the
    /// TLS connection, so clipboard/file transfers stay usable.
    pub fn set_input_enabled(&self, enabled: bool) {
        self.input_gate.store(enabled, Ordering::SeqCst);
    }

    pub fn input_enabled(&self) -> bool {
        self.input_gate.load(Ordering::SeqCst)
    }

    /// Hook-safe, non-async view of whether any peer is attached.
    pub fn connected_now(&self) -> bool {
        self.peer_connected.load(Ordering::SeqCst)
    }

    /// Shared slot naming the peer that will receive outbound frames.
    pub fn active_peer_id(&self) -> Arc<Mutex<Option<String>>> {
        self.active_peer_id.clone()
    }

    /// Queue a message for the connected peer. The ack resolves after the
    /// framed write completes, so callers keep the same error semantics as a
    /// direct `PeerStream::send`. The ack is bounded by [`SEND_ACK_TIMEOUT`].
    pub async fn send(&self, message: Message) -> Result<(), String> {
        self.send_to(message, None).await
    }

    /// Queue a message for one named peer. Topology handoff uses this so the
    /// frame stamped with the handoff target can never be delivered to a
    /// different accepted connection. The ack is bounded by [`SEND_ACK_TIMEOUT`].
    pub async fn send_to(&self, message: Message, target: Option<String>) -> Result<(), String> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::Send {
                message,
                target,
                ack: ack_tx,
            })
            .map_err(|_| "network runtime stopped".to_string())?;
        match tokio::time::timeout(SEND_ACK_TIMEOUT, ack_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("network runtime stopped".to_string()),
            Err(_) => Err("send timed out".to_string()),
        }
    }

    /// Queue a setup frame for one exact connection instance. Unlike a
    /// device-ID target, the ticket also carries the connection generation, so
    /// a replaced peer cannot receive a frame intended for its predecessor.
    /// The ack is bounded by [`SEND_ACK_TIMEOUT`].
    pub async fn send_to_connection(
        &self,
        message: Message,
        ticket: ConnectionTicket,
    ) -> Result<(), String> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::SendToConnection {
                message,
                ticket,
                ack: ack_tx,
            })
            .map_err(|_| "network runtime stopped".to_string())?;
        match tokio::time::timeout(SEND_ACK_TIMEOUT, ack_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("network runtime stopped".to_string()),
            Err(_) => Err("send timed out".to_string()),
        }
    }

    /// Drop every connection owned by a peer and clear the active handoff
    /// target. Used when trust is revoked for the currently connected peer.
    pub async fn disconnect_peer(&self, peer_device_id: &str) {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::DisconnectPeer {
                peer_device_id: peer_device_id.to_string(),
                ack: ack_tx,
            })
            .is_ok()
        {
            // Bounded: actually await the ack so revocation cannot proceed
            // while a dead peer's connection is still live.
            let _ = tokio::time::timeout(SEND_ACK_TIMEOUT, ack_rx).await;
        }
    }

    pub async fn connected(&self) -> bool {
        let (ack_tx, ack_rx) = oneshot::channel();
        if self
            .commands
            .send(RuntimeCommand::Status { ack: ack_tx })
            .is_err()
        {
            return false;
        }
        match tokio::time::timeout(SEND_ACK_TIMEOUT, ack_rx).await {
            Ok(Ok(connected)) => connected,
            _ => false,
        }
    }

    pub async fn attach_outbound(
        &self,
        stream: PeerStream,
        peer_device_id: String,
    ) -> Result<(), String> {
        self.attach_outbound_ticket(stream, peer_device_id)
            .await
            .map(|_| ())
    }

    async fn attach_outbound_ticket(
        &self,
        stream: PeerStream,
        peer_device_id: String,
    ) -> Result<ConnectionTicket, String> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::AttachOutbound {
                stream,
                peer_device_id,
                ack: ack_tx,
            })
            .map_err(|_| "network runtime stopped".to_string())?;
        match tokio::time::timeout(SEND_ACK_TIMEOUT, ack_rx).await {
            Ok(Ok(ticket)) => Ok(ticket),
            Ok(Err(_)) => Err("network runtime stopped".to_string()),
            Err(_) => Err("attach timed out".to_string()),
        }
    }

    pub async fn attach_inbound(
        &self,
        stream: PeerStream,
        peer_device_id: String,
    ) -> Result<(), String> {
        let (ack_tx, ack_rx) = oneshot::channel();
        self.commands
            .send(RuntimeCommand::AttachInbound {
                stream,
                peer_device_id,
                ack: ack_tx,
            })
            .map_err(|_| "network runtime stopped".to_string())?;
        match tokio::time::timeout(SEND_ACK_TIMEOUT, ack_rx).await {
            Ok(Ok(result)) => result,
            Ok(Err(_)) => Err("network runtime stopped".to_string()),
            Err(_) => Err("attach timed out".to_string()),
        }
    }

    /// Connect with an explicit certificate fingerprint. The transport's
    /// pinned verifier rejects any peer whose certificate does not match.
    pub async fn connect(
        &self,
        address: SocketAddr,
        fingerprint: String,
        peer_device_id: String,
    ) -> Result<ConnectionTicket, String> {
        let identity = self
            .identity
            .lock()
            .unwrap()
            .as_ref()
            .map(|id| (id.cert_der.clone(), id.key_der.clone()));
        // A hung TCP/TLS handshake must not block pairing forever.
        let stream = tokio::time::timeout(
            SEND_ACK_TIMEOUT,
            Client::connect_with_identity(address, &[fingerprint], identity),
        )
        .await
        .map_err(|_| "connection timed out".to_string())?
        .map_err(|error| error.to_string())?;
        self.attach_outbound_ticket(stream, peer_device_id).await
    }

    pub fn shutdown(&self) {
        // Reset synchronous mirrors immediately so `connected_now` /
        // `active_peer_id` are never observed stale, then ask the runtime to
        // abort tasks, drop connections and clean up transfers.
        self.peer_connected.store(false, Ordering::SeqCst);
        *self.active_peer_id.lock().unwrap() = None;
        let _ = self.commands.send(RuntimeCommand::Shutdown);
    }
}

/// Choose exactly one connection for an outbound frame. An explicit target
/// wins over every other selection rule so a handoff frame cannot be delivered
/// to a peer whose device ID does not match the frame. With no target, only the
/// single outbound connection may be used; an arbitrary accepted connection is
/// never selected by hash order.
fn select_send_key(
    connections: &HashMap<PeerKey, Connection>,
    target: Option<&str>,
) -> Option<PeerKey> {
    if let Some(target) = target {
        if connections
            .get(&PeerKey::Outbound)
            .is_some_and(|connection| connection.peer_device_id == target)
        {
            return Some(PeerKey::Outbound);
        }
        return connections
            .iter()
            .find(|(_, connection)| connection.peer_device_id == target)
            .map(|(key, _)| *key);
    }
    connections
        .contains_key(&PeerKey::Outbound)
        .then_some(PeerKey::Outbound)
}

fn peer_keys_for_device(
    connections: &HashMap<PeerKey, Connection>,
    peer_device_id: &str,
) -> Vec<PeerKey> {
    connections
        .iter()
        .filter(|(_, connection)| connection.peer_device_id == peer_device_id)
        .map(|(key, _)| *key)
        .collect()
}

struct PeerRuntime {
    state: Arc<Mutex<AppState>>,
    local_device_id: String,
    peer_device_id: String,
    /// Test mode keeps OS input hooks and the OS clipboard untouched.
    os_integration: bool,
    commands: mpsc::UnboundedReceiver<RuntimeCommand>,
    command_sender: mpsc::UnboundedSender<RuntimeCommand>,
    inbound_rx: mpsc::UnboundedReceiver<InboundFrame>,
    inbound_tx: mpsc::UnboundedSender<InboundFrame>,
    connections: HashMap<PeerKey, Connection>,
    next_accepted: u64,
    next_generation: u64,
    active_outbound_generation: u64,
    input_gate: Arc<AtomicBool>,
    peer_connected: Arc<AtomicBool>,
    active_peer_id: Arc<Mutex<Option<String>>>,
    last_input_window: Instant,
    input_events_in_window: usize,
    /// P2-16: highest input sequence accepted per exact connection, keyed by
    /// `(connection key, generation)`. A non-UP event whose sequence is at or
    /// below the mark on a live connection is a replayed frame and must be
    /// rejected. Keyed per connection (not per device) so a reconnect or a
    /// restarted peer starts from a clean window instead of being locked out
    /// by a stale high-water mark.
    last_input_seq: HashMap<(PeerKey, u64), u64>,
    /// Most recent live frame from each peer, keyed by device ID. Liveness must
    /// be judged against the peer that injected input, not any connected peer.
    last_peer_frames: HashMap<String, Instant>,
    /// Peer whose input is currently held on this machine, if any.
    input_source: Option<String>,
    /// Peer whose silence has already triggered a release in this episode.
    watchdog_notified_for: Option<String>,
    /// Seam for the host input release. Production uses the real OS bridge;
    /// tests supply a deterministic releaser.
    release_input: Arc<dyn Fn() -> bool + Send + Sync>,
}

impl PeerRuntime {
    fn start(
        state: Arc<Mutex<AppState>>,
        local_device_id: String,
        peer_device_id: String,
        os_integration: bool,
        input_gate: Arc<AtomicBool>,
    ) -> PeerRuntimeHandle {
        let (command_sender, commands) = mpsc::unbounded_channel();
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let peer_connected = Arc::new(AtomicBool::new(false));
        let active_peer_id = Arc::new(Mutex::new(None));
        let handle = PeerRuntimeHandle {
            commands: command_sender.clone(),
            identity: Arc::new(Mutex::new(None)),
            input_gate: input_gate.clone(),
            peer_connected: peer_connected.clone(),
            active_peer_id: active_peer_id.clone(),
        };
        tokio::spawn(async move {
            let mut runtime = Self {
                state,
                local_device_id,
                peer_device_id,
                os_integration,
                commands,
                command_sender,
                inbound_rx,
                inbound_tx,
                connections: HashMap::new(),
                next_accepted: 0,
                next_generation: 0,
                active_outbound_generation: 0,
                input_gate,
                peer_connected,
                active_peer_id,
                last_input_window: Instant::now(),
                input_events_in_window: 0,
                last_input_seq: HashMap::new(),
                last_peer_frames: HashMap::new(),
                input_source: None,
                watchdog_notified_for: None,
                release_input: Arc::new(InputBridge::release_all_injected),
            };
            runtime.run().await;
        });
        handle
    }

    async fn run(&mut self) {
        let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
        loop {
            tokio::select! {
                _ = heartbeat.tick() => {
                    self.send_heartbeat();
                    self.check_liveness(Instant::now());
                }
                command = self.commands.recv() => {
                    match command {
                        Some(RuntimeCommand::Shutdown) | None => break,
                        Some(command) => self.handle_command(command),
                    }
                }
                inbound = self.inbound_rx.recv() => {
                    if let Some(frame) = inbound {
                        self.dispatch(frame);
                    }
                }
            }
        }
        // Single shutdown path: reset mirrors, abort tasks, drop connections,
        // terminalize in-flight transfers.
        self.shutdown_cleanup();
    }

    /// Send one v2 `Status` heartbeat to the single active peer, if any.
    fn send_heartbeat(&self) {
        let target = {
            let active = self.active_peer_id.lock().unwrap();
            active.clone()
        };
        let Some(key) = select_send_key(&self.connections, target.as_deref()) else {
            return;
        };
        if let Some(connection) = self.connections.get(&key) {
            let _ = connection.tx.try_send(OutgoingFrame {
                message: Message::Status {
                    connected: true,
                    devices: vec![self.local_device_id.clone()],
                },
                ack: None,
            });
        }
    }

    /// Detect a silent input source and release injected input at most once per
    /// silent episode. Frames from unrelated peers do not count as proof of
    /// life for this source. Never re-enables injection: `input_gate` is
    /// deliberately not read or written here.
    fn check_liveness(&mut self, now: Instant) -> bool {
        let Some(source) = self.input_source.clone() else {
            return false;
        };
        let Some(last) = self.last_peer_frames.get(&source).copied() else {
            return false;
        };
        if !liveness_expires(last, now, INPUT_WATCHDOG_TIMEOUT) {
            self.watchdog_notified_for = None;
            return false;
        }
        if self.watchdog_notified_for.as_deref() == Some(source.as_str()) {
            return false;
        }
        let held_input = (self.release_input)();
        if held_input {
            emit(json!({
                "notification": "inputLost",
                "reason": "peer heartbeat timeout",
            }));
            self.watchdog_notified_for = Some(source);
        }
        held_input
    }

    fn handle_command(&mut self, command: RuntimeCommand) {
        match command {
            RuntimeCommand::Send {
                message,
                target,
                ack,
            } => {
                // No silent success: EVERY message kind, including
                // `Message::InputEvent`, resolves the caller's ack with a real
                // result. A key/button UP is never dropped and never reported
                // sent unless it was queued + written. On any send failure we
                // release locally held input and surface an error.
                let is_input = matches!(message, Message::InputEvent { .. });
                let is_input_up = is_key_or_button_up_message(&message);
                // Default sends follow the one active peer chosen by the
                // runtime; they never fall through to arbitrary connections.
                let effective = target.or_else(|| self.active_peer_id.lock().unwrap().clone());
                let Some(key) = select_send_key(&self.connections, effective.as_deref()) else {
                    // No peer to deliver to: never best-effort Ok. A key/button
                    // UP that cannot be delivered releases local held input.
                    self.recover_undelivered_input(is_input, is_input_up, "no peer connected");
                    let _ = ack.send(Err("no peer connected".into()));
                    return;
                };
                // Send to exactly one peer: broadcasting a file offer or a
                // clipboard update to every accepted connection would leak
                // data to peers that did not request it. An explicit target
                // keeps handoff frames from crossing peer connections.
                if let Some(connection) = self.connections.get(&key) {
                    let frame = OutgoingFrame {
                        message,
                        ack: Some(ack),
                    };
                    if is_input {
                        // Input ordering + key-up safety: no silent drop. We
                        // do NOT report sent unless the frame is queued. For a
                        // key/button UP we RESERVE capacity (`try_reserve`)
                        // ahead of the send so a full queue cannot eat a
                        // release; a key-up is never silently dropped. The
                        // real ack rides inside the frame and resolves after
                        // write; any failure surfaces to the caller + releases
                        // locally held input. (try_send is NOT used here.)
                        let tx = connection.tx.clone();
                        let (reason, failed_frame) = match tx.try_reserve() {
                            Ok(permit) => {
                                permit.send(frame);
                                (None, None)
                            }
                            Err(mpsc::error::TrySendError::Full(())) => {
                                (Some("outgoing queue full".to_string()), Some(frame))
                            }
                            Err(mpsc::error::TrySendError::Closed(())) => {
                                (Some("peer writer stopped".to_string()), Some(frame))
                            }
                        };
                        if let (Some(reason), Some(frame)) = (reason, failed_frame) {
                            self.recover_undelivered_input(is_input, is_input_up, &reason);
                            if let Some(ack) = frame.ack {
                                let _ = ack.send(Err(reason));
                            }
                        }
                    } else if let Err(error) = connection.tx.try_send(frame) {
                        // Reply on the carried ack so callers never hang or
                        // believe a frame was queued when it was not.
                        let (reason, frame) = match error {
                            mpsc::error::TrySendError::Full(frame) => {
                                ("outgoing queue full", frame)
                            }
                            mpsc::error::TrySendError::Closed(frame) => {
                                ("peer writer stopped", frame)
                            }
                        };
                        if let Some(ack) = frame.ack {
                            let _ = ack.send(Err(reason.into()));
                        }
                    }
                } else {
                    self.recover_undelivered_input(is_input, is_input_up, "no peer connected");
                    let _ = ack.send(Err("no peer connected".into()));
                }
            }
            RuntimeCommand::DisconnectPeer {
                peer_device_id,
                ack,
            } => {
                for key in peer_keys_for_device(&self.connections, &peer_device_id) {
                    if let Some(connection) = self.connections.remove(&key) {
                        // P2-16: the sequence window dies with its connection.
                        self.last_input_seq.remove(&(key, connection.generation));
                        for task in connection.tasks {
                            task.abort();
                        }
                    }
                }
                self.fail_peer_records(&peer_device_id);
                self.release_input_source_for_peer(&peer_device_id);
                self.refresh_active_peer();
                let _ = ack.send(());
            }
            RuntimeCommand::AttachOutbound {
                stream,
                peer_device_id,
                ack,
            } => {
                // Exactly one outbound peer is active. Abort the previous
                // tasks so a replaced peer cannot keep injecting input or
                // re-route `Send` when it eventually disconnects.
                if let Some(old) = self.connections.remove(&PeerKey::Outbound) {
                    // P2-16: the replaced connection's window dies with it.
                    self.last_input_seq
                        .remove(&(PeerKey::Outbound, old.generation));
                    for task in old.tasks {
                        task.abort();
                    }
                }
                self.next_generation += 1;
                let generation = self.next_generation;
                self.active_outbound_generation = generation;
                let (tx, tasks) = spawn_connection(
                    stream,
                    PeerKey::Outbound,
                    generation,
                    peer_device_id.clone(),
                    self.inbound_tx.clone(),
                    self.command_sender.clone(),
                );
                self.connections.insert(
                    PeerKey::Outbound,
                    Connection {
                        tx,
                        tasks,
                        generation,
                        peer_device_id: peer_device_id.clone(),
                    },
                );
                self.peer_device_id = peer_device_id.clone();
                self.peer_connected.store(true, Ordering::SeqCst);
                *self.active_peer_id.lock().unwrap() = Some(peer_device_id.clone());
                // F2: re-emit current inputState on (re)connect so a respawned
                // backend + UI converge on persisted stopped/running state.
                emit(json!({
                    "notification": "inputState",
                    "enabled": self.input_gate.load(Ordering::SeqCst),
                    "message": "peer connected",
                }));
                let _ = ack.send(ConnectionTicket {
                    peer_device_id,
                    generation,
                });
            }
            RuntimeCommand::SendToConnection {
                message,
                ticket,
                ack,
            } => {
                // Setup frames are bound to the exact connection instance that
                // created the ticket. A replaced connection must never receive
                // a Hello intended for its predecessor.
                let key = self
                    .connections
                    .iter()
                    .find(|(_, connection)| {
                        connection.generation == ticket.generation
                            && connection.peer_device_id == ticket.peer_device_id
                    })
                    .map(|(key, _)| *key);
                let Some(key) = key else {
                    let _ = ack.send(Err("connection is no longer active".into()));
                    return;
                };
                if let Some(connection) = self.connections.get(&key) {
                    if let Err(error) = connection.tx.try_send(OutgoingFrame {
                        message,
                        ack: Some(ack),
                    }) {
                        // The ack rides inside the frame; surface failure
                        // instead of silently dropping it.
                        let (reason, frame) = match error {
                            mpsc::error::TrySendError::Full(frame) => {
                                ("outgoing queue full", frame)
                            }
                            mpsc::error::TrySendError::Closed(frame) => {
                                ("peer writer stopped", frame)
                            }
                        };
                        if let Some(ack) = frame.ack {
                            let _ = ack.send(Err(reason.into()));
                        }
                    }
                } else {
                    let _ = ack.send(Err("connection is no longer active".into()));
                }
            }
            RuntimeCommand::AttachInbound {
                stream,
                peer_device_id,
                ack,
            } => {
                // Hello authorization and stream attachment run in separate
                // tasks, so trust can be revoked between them. This command is
                // serialized with DisconnectPeer on the same channel, making
                // this the authoritative moment to re-check: a peer revoked
                // after its handshake must never become a live connection.
                let still_trusted = self
                    .state
                    .lock()
                    .unwrap()
                    .trust
                    .capabilities(&peer_device_id)
                    .is_some();
                if !still_trusted {
                    let _ = ack.send(Err("peer no longer trusted".into()));
                    return;
                }
                let key = PeerKey::Accepted(self.next_accepted);
                self.next_accepted += 1;
                self.next_generation += 1;
                let generation = self.next_generation;
                let (tx, tasks) = spawn_connection(
                    stream,
                    key,
                    generation,
                    peer_device_id.clone(),
                    self.inbound_tx.clone(),
                    self.command_sender.clone(),
                );
                self.connections.insert(
                    key,
                    Connection {
                        tx,
                        tasks,
                        generation,
                        peer_device_id: peer_device_id.clone(),
                    },
                );
                self.peer_connected.store(true, Ordering::SeqCst);
                if !self.connections.contains_key(&PeerKey::Outbound) {
                    *self.active_peer_id.lock().unwrap() = Some(peer_device_id);
                }
                // F2: re-emit current inputState on (re)connect so a respawned
                // backend + UI converge on persisted stopped/running state.
                emit(json!({
                    "notification": "inputState",
                    "enabled": self.input_gate.load(Ordering::SeqCst),
                    "message": "peer connected",
                }));
                let _ = ack.send(Ok(()));
            }
            RuntimeCommand::PumpFileTransfer {
                transfer_id,
                peer,
                generation,
                peer_device_id,
            } => {
                if !self.connection_matches(peer, generation, &peer_device_id) {
                    self.fail_transfer(&transfer_id, "peer connection changed");
                    return;
                }
                let next = {
                    let mut state = self.state.lock().unwrap();
                    state
                        .transfers
                        .next_chunks(&transfer_id, crate::file_transfer::DEFAULT_CHUNK_BYTES)
                };
                match next {
                    Ok(messages) if messages.is_empty() => {
                        self.fail_transfer(&transfer_id, "transfer produced no chunks");
                    }
                    Ok(messages) => self.queue_transfer_step(
                        &transfer_id,
                        peer,
                        generation,
                        &peer_device_id,
                        messages,
                    ),
                    Err(error) => self.fail_transfer(&transfer_id, &error.to_string()),
                }
            }
            RuntimeCommand::ConnectionClosed {
                key,
                generation,
                peer_device_id,
            } => {
                // P2-16: this exact connection's sequence window dies with it,
                // including a stale close for a connection a newer one replaced.
                self.last_input_seq.remove(&(key, generation));
                // A stale reader must never remove the replacement connection.
                let stale_outbound = matches!(key, PeerKey::Outbound)
                    && generation != self.active_outbound_generation;
                if !stale_outbound {
                    if let Some(connection) = self.connections.remove(&key) {
                        for task in connection.tasks {
                            task.abort();
                        }
                    }
                    self.refresh_active_peer();
                }
                // ConnectionClosed travels on a different channel than inbound
                // frames. Discard any inbound frames already queued from this
                // exact connection so input/clipboard/pair frames cannot be
                // processed after disconnect; frames from other connections
                // are preserved.
                self.drain_inbound_for(key, generation);
                // Only terminalize when this peer has no live replacement; a
                // same-peer reconnect keeps its new transfers alive.
                if peer_keys_for_device(&self.connections, &peer_device_id).is_empty() {
                    self.fail_peer_records(&peer_device_id);
                    self.release_input_source_for_peer(&peer_device_id);
                }
            }
            RuntimeCommand::Status { ack } => {
                let _ = ack.send(!self.connections.is_empty());
            }
            RuntimeCommand::Shutdown => {
                self.shutdown_cleanup();
            }
        }
    }

    /// Drop queued inbound frames from a closed connection. `ConnectionClosed`
    /// travels on a separate channel, so frames already queued on `inbound_rx`
    /// must not be dispatched once the connection is gone. Frames from other
    /// connections are preserved in order.
    fn drain_inbound_for(&mut self, key: PeerKey, generation: u64) {
        let mut deferred = Vec::new();
        while let Ok(frame) = self.inbound_rx.try_recv() {
            if frame.key == key && frame.generation == generation {
                continue; // from the closed connection: discard
            }
            deferred.push(frame);
        }
        for frame in deferred {
            let _ = self.inbound_tx.send(frame);
        }
    }

    /// Single shutdown path: reset synchronous mirrors, abort every
    /// reader/writer task, drop connections, and terminalize in-flight
    /// transfers so nothing reports success after the runtime has stopped.
    fn shutdown_cleanup(&mut self) {
        self.peer_connected.store(false, Ordering::SeqCst);
        *self.active_peer_id.lock().unwrap() = None;
        let connections = std::mem::take(&mut self.connections);
        let mut peers: Vec<String> = Vec::new();
        for (_, connection) in connections {
            for task in connection.tasks {
                task.abort();
            }
            peers.push(connection.peer_device_id);
        }
        // Release any injected input held by a peer that is going away.
        self.input_source = None;
        self.watchdog_notified_for = None;
        // Terminalize in-flight transfers for every peer that was connected.
        let mut transfer_peers = peers;
        transfer_peers.sort();
        transfer_peers.dedup();
        let mut records = Vec::new();
        {
            let mut state = self.state.lock().unwrap();
            for peer in &transfer_peers {
                records.extend(state.transfers.fail_peer_transfers(peer));
            }
        }
        for record in records {
            emit_transfer_record(&record);
        }
    }

    /// Recompute the synchronous mirrors that the hook thread and RPC layer
    /// read without async access. The last peer disappearing must release local
    /// input and clean up its in-flight transfers; any surviving peer becomes
    /// the single active target so handoff frames have one destination.
    fn refresh_active_peer(&mut self) {
        if self.connections.is_empty() {
            self.peer_connected.store(false, Ordering::SeqCst);
            *self.active_peer_id.lock().unwrap() = None;
        } else {
            self.peer_connected.store(true, Ordering::SeqCst);
            let selected = { self.active_peer_id.lock().unwrap().clone() };
            // Never guess from HashMap order. Keep the previously selected peer
            // only if it is still live; otherwise default sends fail closed
            // until a peer is explicitly selected again.
            let next = self
                .connections
                .get(&PeerKey::Outbound)
                .or_else(|| {
                    selected.as_deref().and_then(|peer_id| {
                        self.connections
                            .values()
                            .find(|connection| connection.peer_device_id == peer_id)
                    })
                })
                .map(|connection| connection.peer_device_id.clone());
            *self.active_peer_id.lock().unwrap() = next;
        }
    }

    /// A queued command is only valid for the exact connection instance that
    /// created it. `PeerKey::Outbound` is reused when a new peer replaces the
    /// old one, so the key alone must never authorize another chunk.
    fn connection_matches(&self, key: PeerKey, generation: u64, peer_device_id: &str) -> bool {
        self.connections.get(&key).is_some_and(|connection| {
            connection.generation == generation && connection.peer_device_id == peer_device_id
        })
    }

    /// Record a terminal failure so `listTransfers` agrees with the emitted
    /// `transferUpdate`. Already-terminal history is preserved.
    fn fail_transfer(&mut self, transfer_id: &str, message: &str) {
        let record = {
            let mut state = self.state.lock().unwrap();
            state.transfers.mark_failed(transfer_id, message)
        };
        if let Some(record) = record {
            emit_transfer_record(&record);
        } else {
            emit_transfer_failure(transfer_id, message);
        }
    }

    fn fail_peer_records(&mut self, peer_device_id: &str) {
        let records = {
            let mut state = self.state.lock().unwrap();
            state.transfers.fail_peer_transfers(peer_device_id)
        };
        for record in records {
            emit_transfer_record(&record);
        }
    }

    /// An input frame could not be delivered. Never silently succeed. A
    /// key/button UP that cannot be delivered releases every locally held
    /// injected key/button + modifier so nothing stays stuck, and surfaces an
    /// error notification in addition to the caller's `Err` ack.
    fn recover_undelivered_input(&mut self, is_input: bool, is_input_up: bool, reason: &str) {
        if !is_input {
            return;
        }
        let released = InputBridge::release_all_injected();
        InputBridge::release_modifiers();
        emit(json!({
            "notification": "inputLost",
            "reason": reason,
            "keyUpUndelivered": is_input_up,
            "releasedHeldInput": released,
        }));
        emit(json!({
            "notification": "inputError",
            "reason": reason,
            "keyUpUndelivered": is_input_up,
        }));
    }

    /// A removed peer can no longer own injection on this machine. Release its
    /// held keys/buttons and forget both the owner and any armed watchdog
    /// notice so a later peer is not judged against the departed one.
    fn release_input_source_for_peer(&mut self, peer_device_id: &str) {
        if self.input_source.as_deref() != Some(peer_device_id) {
            return;
        }
        if (self.release_input)() {
            emit(json!({
                "notification": "inputLost",
                "reason": "peer disconnected",
            }));
        }
        self.input_source = None;
        self.watchdog_notified_for = None;
    }

    fn send_to(&mut self, key: PeerKey, message: Message) {
        if let Some(connection) = self.connections.get(&key) {
            // No silent success: surface a full/closed outgoing queue.
            if connection
                .tx
                .try_send(OutgoingFrame { message, ack: None })
                .is_err()
            {
                emit(json!({
                    "notification": "messageError",
                    "reason": "outgoing queue full or peer writer stopped",
                }));
            }
        }
    }

    /// Emit history, send one step of an outgoing transfer, and only then ask
    /// the runtime for the next turn. This keeps a large transfer from blocking
    /// heartbeat and command processing.
    fn queue_transfer_step(
        &mut self,
        transfer_id: &str,
        peer: PeerKey,
        generation: u64,
        peer_device_id: &str,
        messages: Vec<Message>,
    ) {
        if !self.connection_matches(peer, generation, peer_device_id) {
            self.fail_transfer(transfer_id, "peer connection changed");
            return;
        }
        let record_peer = {
            let state = self.state.lock().unwrap();
            state
                .transfers
                .history()
                .iter()
                .rev()
                .find(|entry| entry.transfer_id == transfer_id)
                .map(|entry| entry.peer_device_id.clone())
        };
        if record_peer.as_deref() != Some(peer_device_id) {
            self.fail_transfer(transfer_id, "transfer target changed");
            return;
        }
        let completed = messages
            .iter()
            .any(|message| matches!(message, Message::FileTransferComplete { .. }));
        {
            let record = {
                let state = self.state.lock().unwrap();
                state
                    .transfers
                    .history()
                    .iter()
                    .rev()
                    .find(|entry| entry.transfer_id == transfer_id)
                    .cloned()
            };
            if let Some(record) = record {
                emit_transfer_record(&record);
            }
        }
        for message in messages {
            self.send_to(peer, message);
        }
        if completed {
            let record = {
                let mut state = self.state.lock().unwrap();
                state.transfers.mark_outgoing_complete(transfer_id)
            };
            if let Some(record) = record {
                emit_transfer_record(&record);
            }
            return;
        }
        // Only ask for another chunk if the exact connection is still live.
        if self.connection_matches(peer, generation, peer_device_id) {
            let _ = self.command_sender.send(RuntimeCommand::PumpFileTransfer {
                transfer_id: transfer_id.to_string(),
                peer,
                generation,
                peer_device_id: peer_device_id.to_string(),
            });
        } else {
            self.fail_transfer(transfer_id, "peer connection changed");
        }
    }

    fn dispatch(&mut self, frame: InboundFrame) {
        // Frames from a replaced outbound connection are discarded even if
        // its reader was still draining buffered data.
        if frame.key == PeerKey::Outbound && frame.generation != self.active_outbound_generation {
            return;
        }
        // ConnectionClosed travels on a separate channel, so a frame can be
        // queued before disconnect and delivered after teardown. Only process
        // frames from a connection that is still live and matches the exact
        // generation; input/clipboard/pair frames are never applied after
        // disconnect.
        if !self.connection_matches(frame.key, frame.generation, &frame.peer_device_id) {
            return;
        }
        // Any live frame from a peer is proof of life for that peer, including
        // capability-rejected frames and Status heartbeats. Stale frames from a
        // replaced connection are already dropped above. Liveness is later
        // judged against the peer that actually injected input, so another
        // peer's traffic cannot mask the silence we care about.
        let peer_id = frame.peer_device_id.clone();
        self.last_peer_frames
            .insert(peer_id.clone(), Instant::now());
        if self.watchdog_notified_for.as_deref() == Some(peer_id.as_str()) {
            self.watchdog_notified_for = None;
        }
        let capabilities = {
            let state = self.state.lock().unwrap();
            state.trust.capabilities(&frame.peer_device_id).cloned()
        };
        if !message_allowed_by_capabilities(capabilities.as_ref(), &frame.message) {
            emit(reject_message(
                &frame.peer_device_id,
                "capability not granted",
            ));
            return;
        }
        let ownership_allowed = {
            let state = self.state.lock().unwrap();
            message_allowed_by_ownership(&state, &frame.peer_device_id, &frame.message)
        };
        if !ownership_allowed {
            emit(reject_message(
                &frame.peer_device_id,
                "transfer ownership mismatch",
            ));
            return;
        }
        let source_device_id = frame.peer_device_id.clone();
        match frame.message {
            Message::ClipboardUpdate(payload) => {
                let snapshot = {
                    let state = self.state.lock().unwrap();
                    state.clipboard.accept_remote(&payload, &source_device_id)
                };
                // D-14: `applied` must reflect the real OS clipboard write,
                // not merely the presence of a snapshot — a failed write used
                // to be reported to the UI as "applied".
                let mut applied = false;
                if let Some(snapshot) = &snapshot {
                    if self.os_integration {
                        applied = clipboard::os::write(snapshot);
                        if !applied {
                            eprintln!(
                                "mymouse: remote clipboard received but OS clipboard write FAILED (kind={})",
                                match payload.kind {
                                    ClipboardKind::Text => "text",
                                    ClipboardKind::Image => "image",
                                }
                            );
                        }
                    }
                }
                let kind = match payload.kind {
                    ClipboardKind::Text => "text",
                    ClipboardKind::Image => "image",
                };
                emit(json!({
                    "notification": "clipboardUpdate",
                    "deviceId": source_device_id,
                    "kind": kind,
                    "text": payload.text,
                    "dataBase64": payload.data_base64,
                    "mime": payload.mime,
                    "timestampMs": payload.timestamp_ms,
                    "seq": payload.seq,
                    "applied": applied,
                }));
            }
            Message::FileTransferOffer(offer) => {
                let transfer_id = offer.transfer_id.clone();
                let (replies, record) = {
                    let mut state = self.state.lock().unwrap();
                    let replies = state.transfers.handle_offer(offer, &frame.peer_device_id);
                    let record = state
                        .transfers
                        .history()
                        .iter()
                        .rev()
                        .find(|entry| entry.transfer_id == transfer_id)
                        .cloned();
                    (replies, record)
                };
                if let Some(record) = record {
                    emit_transfer_record(&record);
                }
                for reply in replies {
                    self.send_to(frame.key, reply);
                }
            }
            Message::FileTransferAccept { transfer_id } => {
                let result = {
                    let mut state = self.state.lock().unwrap();
                    state.transfers.handle_accept(&transfer_id)
                };
                match result {
                    Ok(messages) => self.queue_transfer_step(
                        &transfer_id,
                        frame.key,
                        frame.generation,
                        &frame.peer_device_id,
                        messages,
                    ),
                    // A second Accept from the receiver must not terminalize a
                    // transfer that is already in progress.
                    Err(error) if is_duplicate_accept_error(&error) => {}
                    Err(error) => self.fail_transfer(&transfer_id, &error.to_string()),
                }
            }
            Message::FileTransferReject {
                transfer_id,
                reason,
            } => {
                let record = {
                    let mut state = self.state.lock().unwrap();
                    state.transfers.handle_reject(&transfer_id, reason)
                };
                match record {
                    Some(record) => emit_transfer_record(&record),
                    None => self.fail_transfer(&transfer_id, "unknown transfer"),
                }
            }
            Message::FileTransferChunk(chunk) => {
                let transfer_id = chunk.transfer_id.clone();
                let result = {
                    let mut state = self.state.lock().unwrap();
                    state.transfers.handle_chunk(chunk).map(|final_record| {
                        let record = final_record.or_else(|| {
                            state
                                .transfers
                                .history()
                                .iter()
                                .rev()
                                .find(|entry| entry.transfer_id == transfer_id)
                                .cloned()
                        });
                        record
                    })
                };
                match result {
                    Ok(Some(record)) => emit_transfer_record(&record),
                    Ok(None) => self.fail_transfer(&transfer_id, "chunk had no transfer record"),
                    Err(error) => self.fail_transfer(&transfer_id, &error.to_string()),
                }
            }
            Message::FileTransferComplete { transfer_id } => {
                let result = {
                    let mut state = self.state.lock().unwrap();
                    state.transfers.handle_complete(&transfer_id)
                };
                match result {
                    Ok(record) => emit_transfer_record(&record),
                    Err(error) => self.fail_transfer(&transfer_id, &error.to_string()),
                }
            }
            Message::FileTransferCancel {
                transfer_id,
                reason,
            } => {
                let record = {
                    let mut state = self.state.lock().unwrap();
                    state.transfers.handle_cancel(&transfer_id, reason)
                };
                match record {
                    Some(record) => emit_transfer_record(&record),
                    None => self.fail_transfer(&transfer_id, "unknown transfer"),
                }
            }
            // PairCode arrives only on a connection that already passed the
            // pinned trusted-Hello gate. It can acknowledge an approved,
            // peer-bound session, but it must never grant trust or a pin.
            Message::PairCode { code } => {
                let verdict = {
                    let state = self.state.lock().unwrap();
                    let sessions_result = state.pairing_sessions.lock();
                    match sessions_result {
                        Ok(mut sessions) => match sessions.get_mut(&code) {
                            Some(session) => {
                                let presented_fingerprint =
                                    frame.peer_fingerprint.as_deref().unwrap_or("");
                                if session.matches(&code)
                                    && session
                                        .is_bound_to(&frame.peer_device_id, presented_fingerprint)
                                    && session.approved()
                                    && session.consume()
                                {
                                    Message::PairApprove
                                } else {
                                    Message::PairReject
                                }
                            }
                            None => Message::PairReject,
                        },
                        Err(_) => Message::PairReject,
                    }
                };
                if verdict == Message::PairApprove {
                    let state = self.state.lock().unwrap();
                    let sessions_result = state.pairing_sessions.lock();
                    if let Ok(mut sessions) = sessions_result {
                        sessions.remove(&code);
                    }
                }
                self.send_to(frame.key, verdict);
            }
            Message::InputEvent {
                target,
                payload,
                seq,
            } => {
                let payload_bytes = payload.len();
                let Some(event) = decode_captured_event(&payload) else {
                    emit(json!({
                        "notification": "inputRejected",
                        "reason": "invalid event payload",
                        "payloadBytes": payload_bytes,
                    }));
                    return;
                };
                // P2-16: reject a replayed frame before it can consume rate
                // limit quota or touch input ownership. A key/button UP is
                // never rejected (a lost release would leave a key stuck), but
                // it still cannot move the high-water mark backwards.
                if !self.accept_input_sequence(
                    frame.key,
                    frame.generation,
                    seq,
                    event.is_key_or_button_up(),
                ) {
                    emit(json!({
                        "notification": "inputRejected",
                        "deviceId": frame.peer_device_id,
                        "reason": "replayed input sequence",
                        "seq": seq,
                    }));
                    return;
                }
                let gate_open = self.input_gate.load(Ordering::SeqCst);
                if !can_inject(
                    capabilities.as_ref(),
                    &target,
                    &self.local_device_id,
                    gate_open,
                    &event,
                ) {
                    emit(json!({
                        "notification": "inputRejected",
                        "deviceId": frame.peer_device_id,
                        "reason": "input disabled or wrong target",
                    }));
                    return;
                }
                // Bound how much a compromised peer can move/type per second.
                // A key/button UP is NEVER dropped or rate-limited away: a lost
                // release can leave a key/button stuck on this machine. UP
                // events bypass the rate limit; everything else is still
                // bounded. (Rate-limit protection is otherwise unchanged.)
                let is_key_or_button_up = event.is_key_or_button_up();
                if !is_key_or_button_up {
                    if self.last_input_window.elapsed() >= Duration::from_secs(1) {
                        self.last_input_window = Instant::now();
                        self.input_events_in_window = 0;
                    }
                    if self.input_events_in_window >= MAX_INPUT_EVENTS_PER_SECOND {
                        emit(json!({
                            "notification": "inputRejected",
                            "reason": "rate limit exceeded",
                        }));
                        return;
                    }
                    self.input_events_in_window += 1;
                }
                // Only one peer may own injected input at a time. If a second
                // trusted peer takes over, release the first peer's held keys
                // instead of letting them outlive their source.
                if self
                    .input_source
                    .as_deref()
                    .is_some_and(|source| source != frame.peer_device_id)
                    && InputBridge::release_all_injected()
                {
                    emit(json!({
                        "notification": "inputLost",
                        "reason": "input source changed",
                    }));
                }
                self.input_source = Some(frame.peer_device_id.clone());
                // Test mode still emits delivery notifications, but never
                // touches the OS input stack.
                if self.os_integration {
                    InputBridge::inject(&event);
                }
                // Never dump raw event bytes (keystrokes/clipboard) to stdout.
                emit(json!({
                    "notification": "input",
                    "deviceId": frame.peer_device_id,
                    "kind": match &event {
                        CapturedEvent::Key { .. } => "key",
                        CapturedEvent::MouseMove { .. } => "mouse",
                        CapturedEvent::MouseButton { .. } => "mouseButton",
                        CapturedEvent::MouseWheel { .. } => "wheel",
                        CapturedEvent::Hotkey(_) => "hotkey",
                    },
                    "payloadBytes": payload_bytes,
                }));
            }
            // Heartbeats carry no user-visible state; their arrival already
            // refreshed `last_peer_frames` above.
            Message::Status { .. } => {}
            other => {
                emit(json!({
                    "notification": "message",
                    "debug": format!("{other:?}"),
                }));
            }
        }
    }

    /// P2-16: per-connection anti-replay gate for inbound input. Returns
    /// `true` when `seq` is fresh for this exact connection (or the event is
    /// a key/button UP, which must never be dropped), `false` when the
    /// connection has already seen this or a higher sequence — a replayed
    /// frame. The high-water mark never moves backwards, so an old frame
    /// arriving after a newer one stays rejected.
    fn accept_input_sequence(
        &mut self,
        key: PeerKey,
        generation: u64,
        seq: u64,
        is_key_or_button_up: bool,
    ) -> bool {
        let identity = (key, generation);
        match self.last_input_seq.get(&identity) {
            None => {
                self.last_input_seq.insert(identity, seq);
                true
            }
            Some(&last) if seq > last => {
                self.last_input_seq.insert(identity, seq);
                true
            }
            // Replayed or reordered-down: reject, but an UP still applies
            // (stuck-key safety wins over replay rejection) without lowering
            // the mark.
            Some(_) => is_key_or_button_up,
        }
    }
}

/// Start the runtime. `os_integration` is disabled in deterministic test mode
/// so injected input and remote clipboard data never touch the host OS.
pub fn start(
    state: Arc<Mutex<AppState>>,
    local_device_id: String,
    peer_device_id: String,
    os_integration: bool,
    input_gate: Arc<AtomicBool>,
) -> PeerRuntimeHandle {
    PeerRuntime::start(
        state,
        local_device_id,
        peer_device_id,
        os_integration,
        input_gate,
    )
}

fn spawn_connection(
    stream: PeerStream,
    key: PeerKey,
    generation: u64,
    peer_device_id: String,
    inbound_tx: mpsc::UnboundedSender<InboundFrame>,
    command_tx: mpsc::UnboundedSender<RuntimeCommand>,
) -> (mpsc::Sender<OutgoingFrame>, Vec<JoinHandle<()>>) {
    // Bounded outgoing queue: a slow/stopped peer cannot grow memory without
    // limit; producers get an explicit error once the queue is full.
    let (out_tx, mut out_rx) = mpsc::channel::<OutgoingFrame>(OUTGOING_QUEUE_CAPACITY);
    let peer_fingerprint = stream.peer_fingerprint().map(str::to_string);
    let (mut reader, mut writer) = stream.into_split();

    let read_tx = inbound_tx.clone();
    let read_commands = command_tx.clone();
    let read_peer_id = peer_device_id;
    let reader_task = tokio::spawn(async move {
        loop {
            match reader.recv().await {
                Ok(message) => {
                    if read_tx
                        .send(InboundFrame {
                            key,
                            generation,
                            peer_device_id: read_peer_id.clone(),
                            peer_fingerprint: peer_fingerprint.clone(),
                            message,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(error) => {
                    emit(json!({
                        "notification": "stream-error",
                        "error": error.to_string(),
                    }));
                    break;
                }
            }
        }
        let _ = read_commands.send(RuntimeCommand::ConnectionClosed {
            key,
            generation,
            peer_device_id: read_peer_id.clone(),
        });
    });

    let writer_task = tokio::spawn(async move {
        while let Some(frame) = out_rx.recv().await {
            let result = writer.send(&frame.message).await.map_err(|e| e.to_string());
            if let Some(ack) = frame.ack {
                let _ = ack.send(result);
            }
        }
    });

    (out_tx, vec![reader_task, writer_task])
}

fn emit_transfer_record(record: &TransferRecord) {
    emit(json!({
        "notification": "transferUpdate",
        "transferId": record.transfer_id,
        "direction": format!("{:?}", record.direction).to_lowercase(),
        "state": serde_json::to_value(&record.state).unwrap_or(json!("unknown")),
        "peerDeviceId": record.peer_device_id,
        "name": record.name,
        "size": record.size,
        "bytesTransferred": record.bytes_transferred,
        "path": record.path,
        "message": record.message,
    }));
}

fn emit_transfer_failure(transfer_id: &str, message: &str) {
    emit(json!({
        "notification": "transferUpdate",
        "transferId": transfer_id,
        "state": "failed",
        "message": message,
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trust::Capabilities;
    use mymouse_protocol::PROTOCOL_VERSION;
    use std::sync::atomic::AtomicUsize;

    fn caps() -> Capabilities {
        Capabilities::all()
    }

    fn connection(peer_device_id: &str) -> Connection {
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        Connection {
            tx,
            tasks: Vec::new(),
            generation: 0,
            peer_device_id: peer_device_id.to_string(),
        }
    }

    #[test]
    fn duplicate_accept_error_is_not_treated_as_a_transfer_failure() {
        use std::io::{Error, ErrorKind};
        assert!(is_duplicate_accept_error(&Error::new(
            ErrorKind::PermissionDenied,
            "transfer is not offered",
        )));
        assert!(!is_duplicate_accept_error(&Error::new(
            ErrorKind::PermissionDenied,
            "some other denial",
        )));
        assert!(!is_duplicate_accept_error(&Error::new(
            ErrorKind::NotFound,
            "transfer is not offered",
        )));
    }

    #[test]
    fn select_send_key_routes_to_explicit_target() {
        let mut connections = HashMap::new();
        connections.insert(PeerKey::Accepted(1), connection("pc-a"));
        connections.insert(PeerKey::Accepted(2), connection("pc-b"));

        assert_eq!(
            select_send_key(&connections, Some("pc-b")),
            Some(PeerKey::Accepted(2))
        );
        assert_eq!(select_send_key(&connections, Some("pc-c")), None);
        assert_eq!(
            select_send_key(&connections, Some("pc-a")),
            Some(PeerKey::Accepted(1))
        );

        // Default sends keep the existing outbound-first one-peer behaviour.
        connections.insert(PeerKey::Outbound, connection("pc-a"));
        assert_eq!(select_send_key(&connections, None), Some(PeerKey::Outbound));
        assert_eq!(
            select_send_key(&connections, Some("pc-b")),
            Some(PeerKey::Accepted(2))
        );
    }

    #[test]
    fn default_send_never_uses_arbitrary_accepted_peer() {
        // Regression: with several inbound peers and no selected active peer,
        // HashMap iteration order decided where clipboard/file data went.
        let mut connections = HashMap::new();
        connections.insert(PeerKey::Accepted(1), connection("pc-b"));
        connections.insert(PeerKey::Accepted(2), connection("pc-c"));

        assert_eq!(select_send_key(&connections, None), None);
    }

    #[test]
    fn refresh_active_peer_never_guesses_among_accepted_peers() {
        // Regression: after the selected inbound peer disappeared, an
        // arbitrary HashMap entry became the active target and silently
        // redirected clipboard/file sends to a different trusted peer.
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, connected, active) = test_runtime(state);
        for (key, peer) in [
            (PeerKey::Accepted(1), "pc-b"),
            (PeerKey::Accepted(2), "pc-c"),
        ] {
            let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
            runtime.connections.insert(
                key,
                Connection {
                    tx,
                    tasks: Vec::new(),
                    generation: 1,
                    peer_device_id: peer.into(),
                },
            );
        }
        *active.lock().unwrap() = Some("pc-c".into());
        runtime.connections.remove(&PeerKey::Accepted(2));

        runtime.refresh_active_peer();

        assert!(
            connected.load(Ordering::SeqCst),
            "another live peer still keeps the runtime connected"
        );
        assert_eq!(
            *active.lock().unwrap(),
            None,
            "a missing selected peer must not be replaced by an arbitrary accepted peer"
        );
    }

    #[tokio::test]
    async fn hello_is_bound_to_its_connection_generation() {
        // Regression: two concurrent connectPeer RPCs could both attach outbound
        // connections and the first Hello was written to the replacement peer.
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);

        let (client_a, _server_a) = tokio::io::duplex(64);
        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::AttachOutbound {
            stream: crate::transport::PeerStream::from_test_duplex(client_a),
            peer_device_id: "pc-b".into(),
            ack: ack_tx,
        });
        let ticket_a = ack_rx.await.unwrap();

        let (client_b, _server_b) = tokio::io::duplex(64);
        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::AttachOutbound {
            stream: crate::transport::PeerStream::from_test_duplex(client_b),
            peer_device_id: "pc-c".into(),
            ack: ack_tx,
        });
        let _ticket_b = ack_rx.await.unwrap();

        // Observe writes on the live connection while keeping its real ticket.
        let (new_tx, mut new_rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        let replacement = runtime.connections.get(&PeerKey::Outbound).unwrap();
        let generation = replacement.generation;
        let peer_device_id = replacement.peer_device_id.clone();
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx: new_tx,
                tasks: Vec::new(),
                generation,
                peer_device_id,
            },
        );

        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::SendToConnection {
            message: Message::Hello {
                version: PROTOCOL_VERSION,
                device_id: "pc-a".into(),
                name: "A".into(),
            },
            ticket: ticket_a,
            ack: ack_tx,
        });

        let result = ack_rx.await.unwrap();
        assert!(
            result.is_err(),
            "a Hello bound to a replaced connection must fail"
        );
        assert!(
            new_rx.try_recv().is_err(),
            "a stale Hello must never be written to the replacement peer"
        );
    }

    #[test]
    fn peer_keys_for_device_matches_only_the_named_peer() {
        let mut connections = HashMap::new();
        connections.insert(PeerKey::Outbound, connection("pc-a"));
        connections.insert(PeerKey::Accepted(1), connection("pc-b"));

        assert_eq!(
            peer_keys_for_device(&connections, "pc-b"),
            vec![PeerKey::Accepted(1)]
        );
        assert!(peer_keys_for_device(&connections, "missing").is_empty());
    }

    fn test_runtime(
        state: Arc<Mutex<crate::AppState>>,
    ) -> (PeerRuntime, Arc<AtomicBool>, Arc<Mutex<Option<String>>>) {
        let peer_connected = Arc::new(AtomicBool::new(false));
        let active_peer_id = Arc::new(Mutex::new(None));
        let (command_sender, commands) = mpsc::unbounded_channel();
        let (inbound_tx, inbound_rx) = mpsc::unbounded_channel();
        let runtime = PeerRuntime {
            state,
            local_device_id: "pc-a".into(),
            peer_device_id: "pc-b".into(),
            os_integration: false,
            commands,
            command_sender,
            inbound_rx,
            inbound_tx,
            connections: HashMap::new(),
            next_accepted: 0,
            next_generation: 1,
            active_outbound_generation: 1,
            input_gate: Arc::new(AtomicBool::new(true)),
            peer_connected: peer_connected.clone(),
            active_peer_id: active_peer_id.clone(),
            last_input_window: Instant::now(),
            input_events_in_window: 0,
            last_input_seq: HashMap::new(),
            last_peer_frames: HashMap::new(),
            input_source: None,
            watchdog_notified_for: None,
            release_input: Arc::new(InputBridge::release_all_injected),
        };
        (runtime, peer_connected, active_peer_id)
    }

    fn pairing_reply(rx: &mut mpsc::Receiver<OutgoingFrame>) -> Message {
        let frame = rx
            .try_recv()
            .expect("the peer must receive one pairing verdict");
        assert!(
            rx.try_recv().is_err(),
            "a pairing attempt must produce exactly one verdict"
        );
        frame.message
    }

    #[test]
    fn pair_code_requires_bound_authenticated_peer() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let bound_fingerprint = "a".repeat(64);
        let presented_fingerprint = "b".repeat(64);
        let code = {
            let st = state.lock().unwrap();
            let mut session = crate::pairing::PairSession::new("pc-a");
            let _ = session.bind_peer("pc-b", &bound_fingerprint);
            assert!(
                session.approve(),
                "the negative case must isolate the peer mismatch"
            );
            let code = session.code().to_string();
            st.pairing_sessions
                .lock()
                .unwrap()
                .insert(code.clone(), session);
            code
        };
        let (tx, mut rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        let (mut runtime, _connected, _active) = test_runtime(state.clone());
        runtime.connections.insert(
            PeerKey::Accepted(4),
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 4,
                peer_device_id: "pc-c".into(),
            },
        );

        runtime.dispatch(InboundFrame {
            key: PeerKey::Accepted(4),
            generation: 4,
            peer_device_id: "pc-c".into(),
            peer_fingerprint: Some(presented_fingerprint),
            message: Message::PairCode { code },
        });

        assert_eq!(pairing_reply(&mut rx), Message::PairReject);
        let st = state.lock().unwrap();
        assert!(
            !st.trust.is_trusted("pc-b"),
            "a rejected code must not grant trust"
        );
        assert!(
            !st.trust.is_trusted("pc-c"),
            "a rejected code must not grant trust"
        );
    }

    #[test]
    fn pair_code_from_approved_bound_peer_is_acknowledged() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let bound_fingerprint = "a".repeat(64);
        let code = {
            let st = state.lock().unwrap();
            let mut session = crate::pairing::PairSession::new("pc-a");
            let _ = session.bind_peer("pc-b", &bound_fingerprint);
            assert!(session.approve());
            let code = session.code().to_string();
            st.pairing_sessions
                .lock()
                .unwrap()
                .insert(code.clone(), session);
            code
        };
        let (tx, mut rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        let (mut runtime, _connected, _active) = test_runtime(state.clone());
        runtime.connections.insert(
            PeerKey::Accepted(5),
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 5,
                peer_device_id: "pc-b".into(),
            },
        );

        runtime.dispatch(InboundFrame {
            key: PeerKey::Accepted(5),
            generation: 5,
            peer_device_id: "pc-b".into(),
            // Case-insensitive comparison must accept the same pinned cert.
            peer_fingerprint: Some(bound_fingerprint.to_ascii_uppercase()),
            message: Message::PairCode { code: code.clone() },
        });

        assert_eq!(pairing_reply(&mut rx), Message::PairApprove);
        let st = state.lock().unwrap();
        assert!(
            !st.trust.is_trusted("pc-b"),
            "a code acknowledgement alone must not persist trust"
        );
        assert!(
            st.pairing_sessions.lock().unwrap().get(&code).is_none(),
            "the one-time session must be consumed after acknowledgement"
        );
    }

    #[test]
    fn liveness_expires_after_timeout() {
        let last = Instant::now();
        let timeout = Duration::from_secs(3);

        assert!(!liveness_expires(
            last,
            last + Duration::from_millis(2_999),
            timeout
        ));
        assert!(liveness_expires(
            last,
            last + Duration::from_millis(3_001),
            timeout
        ));
        assert!(!liveness_expires(
            last + Duration::from_secs(1),
            last,
            timeout
        ));
    }

    #[test]
    fn watchdog_fires_once_until_a_peer_frame_arrives() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let release = Arc::new(AtomicBool::new(true));
        let releaser = release.clone();
        runtime.release_input = Arc::new(move || releaser.load(Ordering::SeqCst));
        let now = Instant::now();

        runtime.input_source = Some("pc-b".into());
        runtime
            .last_peer_frames
            .insert("pc-b".into(), now - Duration::from_secs(4));
        runtime.watchdog_notified_for = None;
        runtime.input_gate.store(false, Ordering::SeqCst);

        assert!(runtime.check_liveness(now));
        assert!(!runtime.check_liveness(now));
        assert!(
            !runtime.input_gate.load(Ordering::SeqCst),
            "watchdog must not reopen injection"
        );

        runtime.last_peer_frames.insert("pc-b".into(), now);
        assert!(!runtime.check_liveness(now));
        assert_eq!(runtime.watchdog_notified_for, None);
    }

    #[test]
    fn silent_input_source_is_not_masked_by_another_peer() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let release = Arc::new(AtomicBool::new(true));
        let releaser = release.clone();
        runtime.release_input = Arc::new(move || releaser.load(Ordering::SeqCst));
        let now = Instant::now();

        runtime.input_source = Some("pc-a".into());
        runtime
            .last_peer_frames
            .insert("pc-a".into(), now - Duration::from_secs(4));
        runtime.last_peer_frames.insert("pc-b".into(), now);

        assert!(
            runtime.check_liveness(now),
            "a different peer's heartbeat must not hide a silent input source"
        );
    }

    #[test]
    fn watchdog_notice_requires_a_real_release() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let released = Arc::new(AtomicBool::new(false));
        let releaser = released.clone();
        runtime.release_input = Arc::new(move || releaser.load(Ordering::SeqCst));
        let now = Instant::now();

        runtime.input_source = Some("pc-b".into());
        runtime
            .last_peer_frames
            .insert("pc-b".into(), now - Duration::from_secs(4));

        assert!(
            !runtime.check_liveness(now),
            "no held input means there is no watchdog notice to arm"
        );
        assert_eq!(runtime.watchdog_notified_for, None);

        released.store(true, Ordering::SeqCst);
        assert!(runtime.check_liveness(now));
        assert_eq!(runtime.watchdog_notified_for.as_deref(), Some("pc-b"));
        assert!(
            !runtime.check_liveness(now),
            "one release must arm at most one notice per silent episode"
        );
    }

    #[test]
    fn disconnect_clears_input_ownership_for_the_removed_peer() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, connected, active) = test_runtime(state);
        let releases = Arc::new(AtomicUsize::new(0));
        let counter = releases.clone();
        runtime.release_input = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        runtime.input_source = Some("pc-b".into());
        runtime.watchdog_notified_for = Some("pc-b".into());
        connected.store(true, Ordering::SeqCst);
        *active.lock().unwrap() = Some("pc-b".into());

        let (ack_tx, _ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::DisconnectPeer {
            peer_device_id: "pc-b".into(),
            ack: ack_tx,
        });

        assert_eq!(
            runtime.input_source, None,
            "a removed peer must not keep ownership of injected input"
        );
        assert_eq!(runtime.watchdog_notified_for, None);
        assert_eq!(
            releases.load(Ordering::SeqCst),
            1,
            "held input must be released when its source disconnects"
        );
    }

    #[test]
    fn connection_closed_clears_input_ownership_when_no_replacement_exists() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let releases = Arc::new(AtomicUsize::new(0));
        let counter = releases.clone();
        runtime.release_input = Arc::new(move || {
            counter.fetch_add(1, Ordering::SeqCst);
            true
        });
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Accepted(1),
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        runtime.input_source = Some("pc-b".into());

        runtime.handle_command(RuntimeCommand::ConnectionClosed {
            key: PeerKey::Accepted(1),
            generation: 1,
            peer_device_id: "pc-b".into(),
        });

        assert_eq!(runtime.input_source, None);
        assert_eq!(releases.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn heartbeat_goes_only_to_the_active_peer() {
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, active) = test_runtime(state);
        let (inactive_tx, mut inactive_rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        let (active_tx, mut active_rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Accepted(1),
            Connection {
                tx: inactive_tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        runtime.connections.insert(
            PeerKey::Accepted(2),
            Connection {
                tx: active_tx,
                tasks: Vec::new(),
                generation: 2,
                peer_device_id: "pc-c".into(),
            },
        );
        *active.lock().unwrap() = Some("pc-c".into());

        runtime.send_heartbeat();

        assert!(
            inactive_rx.try_recv().is_err(),
            "heartbeat must not be broadcast"
        );
        let frame = active_rx
            .try_recv()
            .expect("active peer should receive a heartbeat");
        assert!(matches!(
            frame.message,
            Message::Status { connected: true, ref devices }
                if devices == &vec!["pc-a".to_string()]
        ));
        assert!(
            active_rx.try_recv().is_err(),
            "one tick must produce exactly one heartbeat"
        );
    }

    #[test]
    fn accept_sends_every_chunk_for_large_file() {
        // Regression: handle_accept produced a single 256 KiB chunk and the
        // runtime never asked for the rest, so larger transfers stalled forever.
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("large.bin");
        let size = crate::file_transfer::DEFAULT_CHUNK_BYTES * 2 + 17;
        std::fs::write(&source, vec![7u8; size]).unwrap();

        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        let (offer, _) = app.transfers.create_offer(&source, "pc-b").unwrap();
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state);

        let (tx, mut rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        runtime.dispatch(InboundFrame {
            key: PeerKey::Outbound,
            generation: 1,
            peer_device_id: "pc-b".into(),
            peer_fingerprint: None,
            message: Message::FileTransferAccept {
                transfer_id: offer.transfer_id,
            },
        });

        fn drain_outbound(
            rx: &mut mpsc::Receiver<OutgoingFrame>,
            chunk_count: &mut usize,
            chunk_bytes: &mut usize,
            complete_count: &mut usize,
        ) {
            while let Ok(frame) = rx.try_recv() {
                match frame.message {
                    Message::FileTransferChunk(chunk) => {
                        *chunk_count += 1;
                        *chunk_bytes += chunk.data.len();
                    }
                    Message::FileTransferComplete { .. } => *complete_count += 1,
                    _ => {}
                }
            }
        }

        let mut chunk_count = 0usize;
        let mut chunk_bytes = 0usize;
        let mut complete_count = 0usize;

        drain_outbound(
            &mut rx,
            &mut chunk_count,
            &mut chunk_bytes,
            &mut complete_count,
        );
        assert_eq!(chunk_count, 1, "accept must queue only the first chunk");
        let first_pump = runtime.commands.try_recv();
        assert!(
            matches!(first_pump, Ok(RuntimeCommand::PumpFileTransfer { .. })),
            "accept must enqueue an incremental pump, not block the runtime"
        );

        // Drive one event-loop turn at a time. Each pump may queue exactly one
        // further chunk while heartbeats and commands keep running between turns.
        if let Ok(command) = first_pump {
            runtime.handle_command(command);
            drain_outbound(
                &mut rx,
                &mut chunk_count,
                &mut chunk_bytes,
                &mut complete_count,
            );
        }
        while let Ok(command) = runtime.commands.try_recv() {
            runtime.handle_command(command);
            drain_outbound(
                &mut rx,
                &mut chunk_count,
                &mut chunk_bytes,
                &mut complete_count,
            );
        }
        assert_eq!(chunk_count, 3, "all file chunks must be sent by the pump");
        assert_eq!(chunk_bytes, size, "all file bytes must be sent by the pump");
        assert_eq!(complete_count, 1, "transfer must complete by the pump");
    }

    #[tokio::test]
    async fn pump_cannot_send_a_replaced_outbound_peers_file_chunks() {
        // Regression: PumpFileTransfer carried only PeerKey::Outbound. A pump
        // queued for pc-b could be processed after pc-c replaced that key,
        // sending pc-b's file bytes to the wrong trusted peer.
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("replaced.bin");
        let size = crate::file_transfer::DEFAULT_CHUNK_BYTES * 2 + 17;
        std::fs::write(&source, vec![7u8; size]).unwrap();

        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        let (offer, _) = app.transfers.create_offer(&source, "pc-b").unwrap();
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state);

        let (old_tx, mut old_rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx: old_tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        runtime.dispatch(InboundFrame {
            key: PeerKey::Outbound,
            generation: 1,
            peer_device_id: "pc-b".into(),
            peer_fingerprint: None,
            message: Message::FileTransferAccept {
                transfer_id: offer.transfer_id.clone(),
            },
        });
        while old_rx.try_recv().is_ok() {}

        let queued_pump = runtime
            .commands
            .try_recv()
            .expect("accept must queue an incremental pump");

        let (client, _server) = tokio::io::duplex(64);
        let stream = crate::transport::PeerStream::from_test_duplex(client);
        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::AttachOutbound {
            stream,
            peer_device_id: "pc-c".into(),
            ack: ack_tx,
        });
        ack_rx.await.unwrap();

        // Keep the replacement connection's real generation and peer id, but
        // route its writes to an observable channel.
        let (new_tx, mut new_rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        let replacement = runtime.connections.get(&PeerKey::Outbound).unwrap();
        let generation = replacement.generation;
        let peer_device_id = replacement.peer_device_id.clone();
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx: new_tx,
                tasks: Vec::new(),
                generation,
                peer_device_id,
            },
        );

        runtime.handle_command(queued_pump);

        assert!(
            new_rx.try_recv().is_err(),
            "a pump queued for pc-b must not send file chunks to replacement pc-c"
        );
        let record = {
            let state = runtime.state.lock().unwrap();
            state
                .transfers
                .history()
                .iter()
                .rev()
                .find(|entry| entry.transfer_id == offer.transfer_id)
                .cloned()
                .unwrap()
        };
        assert_eq!(record.state, crate::file_transfer::TransferState::Failed);
    }

    #[test]
    fn truncated_offer_marks_outgoing_history_failed() {
        // Regression: a zero-progress read emitted a failed transferUpdate but
        // left the transfer InProgress in listTransfers forever.
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("truncated.bin");
        std::fs::write(&source, vec![9u8; 64]).unwrap();

        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        let (offer, _) = app.transfers.create_offer(&source, "pc-b").unwrap();
        std::fs::write(&source, Vec::new()).unwrap();
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );

        runtime.dispatch(InboundFrame {
            key: PeerKey::Outbound,
            generation: 1,
            peer_device_id: "pc-b".into(),
            peer_fingerprint: None,
            message: Message::FileTransferAccept {
                transfer_id: offer.transfer_id.clone(),
            },
        });

        let record = {
            let state = runtime.state.lock().unwrap();
            state
                .transfers
                .history()
                .iter()
                .rev()
                .find(|entry| entry.transfer_id == offer.transfer_id)
                .cloned()
                .unwrap()
        };
        assert_eq!(record.state, crate::file_transfer::TransferState::Failed);
        assert!(record.message.unwrap().contains("file ended"));
    }

    #[test]
    fn truncated_file_during_pump_marks_outgoing_history_failed() {
        // Regression: a file that shrinks between chunks failed the pump but
        // left the history InProgress, so the UI never saw a terminal state.
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("shrinking.bin");
        let size = crate::file_transfer::DEFAULT_CHUNK_BYTES * 2;
        std::fs::write(&source, vec![5u8; size]).unwrap();

        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        let (offer, _) = app.transfers.create_offer(&source, "pc-b").unwrap();
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let (tx, mut rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );

        runtime.dispatch(InboundFrame {
            key: PeerKey::Outbound,
            generation: 1,
            peer_device_id: "pc-b".into(),
            peer_fingerprint: None,
            message: Message::FileTransferAccept {
                transfer_id: offer.transfer_id.clone(),
            },
        });
        while rx.try_recv().is_ok() {}
        let queued_pump = runtime
            .commands
            .try_recv()
            .expect("accept must queue an incremental pump");
        std::fs::write(&source, Vec::new()).unwrap();

        runtime.handle_command(queued_pump);

        let record = {
            let state = runtime.state.lock().unwrap();
            state
                .transfers
                .history()
                .iter()
                .rev()
                .find(|entry| entry.transfer_id == offer.transfer_id)
                .cloned()
                .unwrap()
        };
        assert_eq!(record.state, crate::file_transfer::TransferState::Failed);
    }

    #[test]
    fn disconnect_peer_clears_active_handoff_state() {
        // Regression: revoking a connected peer removed trust but left the
        // runtime mirrors set, so the hook kept swallowing local input for a
        // peer that was no longer trusted.
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, peer_connected, active_peer_id) = test_runtime(state);

        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Outbound,
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        peer_connected.store(true, Ordering::SeqCst);
        *active_peer_id.lock().unwrap() = Some("pc-b".into());

        let (ack_tx, _ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::DisconnectPeer {
            peer_device_id: "pc-b".into(),
            ack: ack_tx,
        });

        assert!(runtime.connections.is_empty());
        assert!(!peer_connected.load(Ordering::SeqCst));
        assert!(active_peer_id.lock().unwrap().is_none());
    }

    #[test]
    fn disconnect_terminalizes_only_that_peers_transfers() {
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.transfers
            .set_settings(crate::file_transfer::FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024 * 1024,
            });
        app.trust.grant("pc-b", caps());
        app.trust.grant("pc-c", caps());
        app.transfers.handle_offer(
            mymouse_protocol::FileOffer {
                transfer_id: "from-b".into(),
                from_device_id: "pc-b".into(),
                name: "b.txt".into(),
                size: 4,
                sha256: "x".into(),
                mime: None,
            },
            "pc-b",
        );
        app.transfers.handle_offer(
            mymouse_protocol::FileOffer {
                transfer_id: "from-c".into(),
                from_device_id: "pc-c".into(),
                name: "c.txt".into(),
                size: 4,
                sha256: "x".into(),
                mime: None,
            },
            "pc-c",
        );
        app.transfers.accept("from-b").unwrap();
        app.transfers.accept("from-c").unwrap();
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state);
        for (key, peer) in [
            (PeerKey::Accepted(0), "pc-b"),
            (PeerKey::Accepted(1), "pc-c"),
        ] {
            let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
            runtime.connections.insert(
                key,
                Connection {
                    tx,
                    tasks: Vec::new(),
                    generation: 1,
                    peer_device_id: peer.into(),
                },
            );
        }

        let (ack_tx, _ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::DisconnectPeer {
            peer_device_id: "pc-b".into(),
            ack: ack_tx,
        });

        let state = runtime.state.lock().unwrap();
        let b = state
            .transfers
            .history()
            .iter()
            .find(|entry| entry.transfer_id == "from-b")
            .unwrap();
        assert_eq!(b.state, crate::file_transfer::TransferState::Cancelled);
        assert!(!dir.path().join("b.txt.from-b.part").exists());
        let c = state
            .transfers
            .history()
            .iter()
            .find(|entry| entry.transfer_id == "from-c")
            .unwrap();
        assert_eq!(c.state, crate::file_transfer::TransferState::Accepted);
        assert!(dir.path().join("c.txt.from-c.part").exists());
    }

    #[tokio::test]
    async fn explicit_target_send_to_missing_peer_is_not_silently_ok() {
        // F1 regression: a handoff frame queued just as its peer is revoked or
        // disconnected must NOT be reported as sent. No silent success: an
        // explicit target with no live connection resolves `Err`, and a key-up
        // can never vanish. (The forwarding task must not die; it just isn't
        // told "ok".)
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::Send {
            message: Message::InputEvent {
                target: "pc-b".into(),
                payload: Vec::new(),
                seq: 1,
            },
            target: Some("revoked-peer".into()),
            ack: ack_tx,
        });
        assert!(
            ack_rx.await.unwrap().is_err(),
            "a send to a missing peer must surface an error, not silent Ok"
        );
    }

    #[tokio::test]
    async fn explicit_target_input_send_is_not_acked_without_a_writer() {
        // F1 regression: `Message::InputEvent` is no longer best-effort. The
        // ack must NOT report `Ok` before the frame is written; with no writer
        // draining the queue, success is never silently reported.
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Accepted(1),
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::Send {
            message: Message::InputEvent {
                target: "pc-b".into(),
                payload: Vec::new(),
                seq: 1,
            },
            target: Some("pc-b".into()),
            ack: ack_tx,
        });
        let ack = tokio::time::timeout(Duration::from_millis(200), ack_rx).await;
        // No writer task drains `_rx`, so a `Ok` ack must NOT arrive. Either
        // the ack times out or it resolves non-Ok; never a silent Ok.
        match ack {
            Ok(Ok(inner)) => assert!(inner.is_err(), "must not ack Ok without a write"),
            Ok(Err(_)) => {} // ack channel closed; not a silent Ok
            Err(_) => {}     // timed out; not a silent Ok
        }
    }

    #[tokio::test]
    async fn targeted_non_handoff_send_reports_a_dead_writer() {
        // Regression: all targeted sends acked Ok(()) before queueing so a
        // handoff could not hang. That also made file offers report success
        // when the peer's writer had already exited.
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, _connected, _active) = test_runtime(state);
        let (tx, rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        drop(rx);
        runtime.connections.insert(
            PeerKey::Accepted(1),
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::Send {
            message: Message::FileTransferOffer(mymouse_protocol::FileOffer {
                transfer_id: "t1".into(),
                from_device_id: "pc-a".into(),
                name: "a.txt".into(),
                size: 1,
                sha256: "x".into(),
                mime: None,
            }),
            target: Some("pc-b".into()),
            ack: ack_tx,
        });
        let ack = tokio::time::timeout(Duration::from_millis(200), ack_rx)
            .await
            .expect("a non-handoff send must not hang when its writer is gone")
            .expect("ack channel must stay open");

        assert!(
            ack.is_err(),
            "a file offer with a dead writer must not be reported as sent"
        );
    }

    #[tokio::test]
    async fn attach_inbound_rejects_peer_revoked_after_hello_gate() {
        // Regression: trust could be revoked after Hello authorization but
        // before the gated task attached the stream. The runtime must re-check
        // trust when it serializes the attach command, or the revoked peer
        // becomes live and can receive clipboard/file data.
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        app.trust.revoke("pc-b");
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, connected, active) = test_runtime(state);

        let (client, _server) = tokio::io::duplex(64);
        let stream = crate::transport::PeerStream::from_test_duplex(client);
        let (ack_tx, ack_rx) = oneshot::channel();
        runtime.handle_command(RuntimeCommand::AttachInbound {
            stream,
            peer_device_id: "pc-b".into(),
            ack: ack_tx,
        });

        assert!(ack_rx.await.unwrap().is_err());
        assert!(runtime.connections.is_empty());
        assert!(!connected.load(Ordering::SeqCst));
        assert!(active.lock().unwrap().is_none());
    }

    #[test]
    fn injection_requires_gate_capability_and_matching_target() {
        let event = CapturedEvent::Key {
            key: "A".into(),
            ctrl: false,
            alt: false,
            shift: false,
            down: true,
        };
        assert!(can_inject(
            Some(&caps()),
            "local-pc",
            "local-pc",
            true,
            &event
        ));
        assert!(!can_inject(
            Some(&caps()),
            "local-pc",
            "local-pc",
            false,
            &event
        ));
        assert!(!can_inject(
            Some(&caps()),
            "other-pc",
            "local-pc",
            true,
            &event
        ));
        assert!(!can_inject(None, "local-pc", "local-pc", true, &event));
        let no_input = Capabilities {
            input: false,
            clipboard: true,
            files: true,
            screen: false,
        };
        assert!(!can_inject(
            Some(&no_input),
            "local-pc",
            "local-pc",
            true,
            &event
        ));
        assert!(!can_inject(
            Some(&caps()),
            "local-pc",
            "local-pc",
            true,
            &CapturedEvent::Hotkey("Ctrl+Alt+Shift+M")
        ));
    }

    #[test]
    fn capabilities_gate_message_classes() {
        let none = Capabilities {
            input: false,
            clipboard: false,
            files: false,
            screen: false,
        };
        let input = Message::InputEvent {
            target: "local-pc".into(),
            payload: Vec::new(),
            seq: 1,
        };
        let clipboard = Message::ClipboardUpdate(mymouse_protocol::ClipboardPayload {
            device_id: "pc-b".into(),
            kind: mymouse_protocol::ClipboardKind::Text,
            text: Some("x".into()),
            data_base64: None,
            mime: None,
            timestamp_ms: 1,
            seq: 1,
        });
        let offer = Message::FileTransferOffer(mymouse_protocol::FileOffer {
            transfer_id: "t1".into(),
            from_device_id: "pc-b".into(),
            name: "a.txt".into(),
            size: 1,
            sha256: "x".into(),
            mime: None,
        });
        assert!(!message_allowed_by_capabilities(Some(&none), &input));
        assert!(!message_allowed_by_capabilities(Some(&none), &clipboard));
        assert!(!message_allowed_by_capabilities(Some(&none), &offer));
        assert!(message_allowed_by_capabilities(Some(&caps()), &input));
        assert!(message_allowed_by_capabilities(Some(&caps()), &clipboard));
        assert!(message_allowed_by_capabilities(Some(&caps()), &offer));
        assert!(message_allowed_by_capabilities(
            None,
            &Message::Hello {
                version: PROTOCOL_VERSION,
                device_id: "pc-b".into(),
                name: "Peer".into(),
            }
        ));
    }

    #[test]
    fn control_messages_require_files_and_ownership() {
        let no_files = Capabilities {
            input: true,
            clipboard: true,
            files: false,
            screen: false,
        };
        let accept = Message::FileTransferAccept {
            transfer_id: "t1".into(),
        };
        let cancel = Message::FileTransferCancel {
            transfer_id: "t1".into(),
            reason: None,
        };
        assert!(!message_allowed_by_capabilities(Some(&no_files), &accept));
        assert!(!message_allowed_by_capabilities(Some(&no_files), &cancel));
        assert!(!message_allowed_by_capabilities(None, &accept));
        assert!(!message_allowed_by_capabilities(None, &cancel));

        let rejected = reject_message("pc-b", "transfer ownership mismatch");
        assert_eq!(rejected["notification"], "messageRejected");
        assert_eq!(rejected["deviceId"], "pc-b");
        assert_eq!(rejected["reason"], "transfer ownership mismatch");

        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("owned.txt");
        std::fs::write(&source, b"hello").unwrap();
        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        app.trust.grant("pc-c", caps());
        let (offer, _) = app.transfers.create_offer(&source, "pc-c").unwrap();
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state);

        runtime.dispatch(InboundFrame {
            key: PeerKey::Accepted(1),
            generation: 1,
            peer_device_id: "pc-b".into(),
            peer_fingerprint: None,
            message: Message::FileTransferCancel {
                transfer_id: offer.transfer_id.clone(),
                reason: None,
            },
        });

        let state = runtime.state.lock().unwrap();
        let record = state
            .transfers
            .history()
            .iter()
            .rev()
            .find(|entry| entry.transfer_id == offer.transfer_id)
            .expect("the offer history record must survive");
        assert_eq!(record.peer_device_id, "pc-c");
        assert_eq!(record.state, crate::file_transfer::TransferState::Offered);
    }

    #[test]
    fn sender_can_cancel_an_incoming_transfer() {
        // Regression: Cancel was hard-coded to outgoing ownership, so a sender
        // could not cancel an offer the receiver had already accepted. The
        // manager supports both directions; only the inbound gate was wrong.
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        app.transfers.handle_offer(
            mymouse_protocol::FileOffer {
                transfer_id: "incoming-cancel".into(),
                from_device_id: "pc-b".into(),
                name: "a.txt".into(),
                size: 4,
                sha256: "x".into(),
                mime: None,
            },
            "pc-b",
        );
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state);
        // The stale-frame guard requires a live connection matching this frame.
        let mut conn = connection("pc-b");
        conn.generation = 1;
        runtime.connections.insert(PeerKey::Accepted(1), conn);

        runtime.dispatch(InboundFrame {
            key: PeerKey::Accepted(1),
            generation: 1,
            peer_device_id: "pc-b".into(),
            peer_fingerprint: None,
            message: Message::FileTransferCancel {
                transfer_id: "incoming-cancel".into(),
                reason: Some("changed mind".into()),
            },
        });

        let record = {
            let state = runtime.state.lock().unwrap();
            state
                .transfers
                .history()
                .iter()
                .rev()
                .find(|entry| entry.transfer_id == "incoming-cancel")
                .cloned()
                .expect("the incoming transfer must remain in history")
        };
        assert_eq!(
            record.state,
            crate::file_transfer::TransferState::Cancelled,
            "the offering peer must be able to cancel its own incoming transfer"
        );
        assert_eq!(record.message.as_deref(), Some("changed mind"));
    }

    #[test]
    fn inbound_frames_queued_before_disconnect_are_not_dispatched_after_close() {
        // Regression: ConnectionClosed travels on the commands channel while
        // inbound frames travel on a separate channel. A frame queued before
        // disconnect could still be dispatched after the connection was torn
        // down, injecting input / applying clipboard / consuming pairing.
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, _connected, _active) = test_runtime(state.clone());
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Accepted(1),
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        // Queue an inbound file offer BEFORE the connection-closed notification.
        runtime
            .inbound_tx
            .send(InboundFrame {
                key: PeerKey::Accepted(1),
                generation: 1,
                peer_device_id: "pc-b".into(),
                peer_fingerprint: None,
                message: Message::FileTransferOffer(mymouse_protocol::FileOffer {
                    transfer_id: "after-close".into(),
                    from_device_id: "pc-b".into(),
                    name: "late.txt".into(),
                    size: 1,
                    sha256: "x".into(),
                    mime: None,
                }),
            })
            .unwrap();
        runtime.handle_command(RuntimeCommand::ConnectionClosed {
            key: PeerKey::Accepted(1),
            generation: 1,
            peer_device_id: "pc-b".into(),
        });
        // Drain exactly like `run()` does after the close is processed.
        while let Ok(frame) = runtime.inbound_rx.try_recv() {
            runtime.dispatch(frame);
        }
        let st = state.lock().unwrap();
        assert!(
            st.transfers
                .history()
                .iter()
                .all(|t| t.transfer_id != "after-close"),
            "an inbound frame queued before disconnect must not be processed after disconnect"
        );
    }

    #[tokio::test]
    async fn acked_send_does_not_hang_forever_without_writer_ack() {
        // Regression: `send`/`send_to`/`send_to_connection` awaited the ack
        // oneshot with no timeout, so sendClipboard/offerFile/pairing could
        // hang forever when no runtime/writer ever resolved it.
        let (commands_tx, _commands_rx) = mpsc::unbounded_channel::<RuntimeCommand>();
        let handle = PeerRuntimeHandle {
            commands: commands_tx,
            identity: Arc::new(Mutex::new(None)),
            input_gate: Arc::new(AtomicBool::new(true)),
            peer_connected: Arc::new(AtomicBool::new(true)),
            active_peer_id: Arc::new(Mutex::new(None)),
        };
        // No runtime drains `commands`, so no ack is ever sent.
        let result = tokio::time::timeout(
            Duration::from_secs(15),
            handle.send(Message::Status {
                connected: true,
                devices: vec![],
            }),
        );
        let inner = result.await.expect("an acked send must not hang forever");
        assert!(
            inner.is_err(),
            "an unanswered ack must surface an error, not hang"
        );
    }

    #[tokio::test]
    async fn shutdown_resets_state_aborts_tasks_and_cleans_transfers() {
        // Regression: shutdown left connected_now/active_peer_id stale, did not
        // abort reader/writer tasks, and left in-flight transfers dangling.
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, peer_connected, active_peer_id) = test_runtime(state.clone());
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        let finished = Arc::new(AtomicBool::new(false));
        let flag = finished.clone();
        let task = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50));
            flag.store(true, Ordering::SeqCst);
        });
        runtime.connections.insert(
            PeerKey::Accepted(1),
            Connection {
                tx,
                tasks: vec![task],
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );
        peer_connected.store(true, Ordering::SeqCst);
        *active_peer_id.lock().unwrap() = Some("pc-b".into());
        {
            let mut st = state.lock().unwrap();
            st.transfers.handle_offer(
                mymouse_protocol::FileOffer {
                    transfer_id: "in-flight".into(),
                    from_device_id: "pc-b".into(),
                    name: "a.txt".into(),
                    size: 4,
                    sha256: "x".into(),
                    mime: None,
                },
                "pc-b",
            );
        }
        runtime
            .command_sender
            .send(RuntimeCommand::Shutdown)
            .unwrap();
        runtime.run().await;

        assert!(
            !peer_connected.load(Ordering::SeqCst),
            "connected_now must not stay stale"
        );
        assert!(
            active_peer_id.lock().unwrap().is_none(),
            "active_peer_id must be cleared"
        );
        assert!(
            runtime.connections.is_empty(),
            "all connections must be dropped"
        );

        tokio::time::sleep(Duration::from_millis(100));
        assert!(
            !finished.load(Ordering::SeqCst),
            "reader/writer tasks must be aborted on shutdown"
        );

        let st = state.lock().unwrap();
        let record = st
            .transfers
            .history()
            .iter()
            .rev()
            .find(|t| t.transfer_id == "in-flight")
            .expect("transfer history must survive shutdown");
        assert_eq!(
            record.state,
            crate::file_transfer::TransferState::Cancelled,
            "in-flight transfers must be terminalized on shutdown"
        );
    }

    // ===================== P2-16: input replay protection =====================

    #[test]
    fn replay_guard_rejects_replays_and_stale_frames_but_never_blocks_key_up() {
        // The per-connection window: fresh sequences advance it, a replay or
        // an older frame is rejected, a gap (from receiver-side rate limiting)
        // is not a replay, a key/button UP always applies, and a new
        // connection (reconnect / restarted peer) starts a clean window so a
        // restarted sender can never be locked out by a stale high-water mark.
        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(Mutex::new(
            crate::AppState::new(dir.path().to_path_buf()).unwrap(),
        ));
        let (mut runtime, ..) = test_runtime(state);
        let key = PeerKey::Accepted(1);

        assert!(runtime.accept_input_sequence(key, 1, 1, false));
        assert!(runtime.accept_input_sequence(key, 1, 2, false));
        // Exact replay and older sequence on the same connection: rejected.
        assert!(!runtime.accept_input_sequence(key, 1, 2, false));
        assert!(!runtime.accept_input_sequence(key, 1, 1, false));
        // A gap is a legitimate consequence of receiver-side drops: accepted.
        assert!(runtime.accept_input_sequence(key, 1, 5, false));
        assert!(
            !runtime.accept_input_sequence(key, 1, 4, false),
            "the high-water mark must never move backwards"
        );
        // Key/button UP is exempt from replay rejection (stuck-key safety)
        // but still cannot lower the mark.
        assert!(runtime.accept_input_sequence(key, 1, 4, true));
        assert!(!runtime.accept_input_sequence(key, 1, 4, false));
        // A different connection identity starts an independent window.
        assert!(runtime.accept_input_sequence(key, 2, 1, false));
        assert!(runtime.accept_input_sequence(PeerKey::Outbound, 1, 1, false));
        assert!(!runtime.accept_input_sequence(key, 2, 1, false));
    }

    #[tokio::test]
    async fn replayed_input_frame_is_rejected_before_rate_limit_and_ownership() {
        // End-to-end wiring: a replayed InputEvent must not consume rate
        // limit quota or re-apply input, while the first frame and a
        // legitimate gap are applied.
        let dir = tempfile::tempdir().unwrap();
        let mut app = crate::AppState::new(dir.path().to_path_buf()).unwrap();
        app.trust.grant("pc-b", caps());
        let state = Arc::new(Mutex::new(app));
        let (mut runtime, ..) = test_runtime(state);
        let (tx, _rx) = mpsc::channel(OUTGOING_QUEUE_CAPACITY);
        runtime.connections.insert(
            PeerKey::Accepted(1),
            Connection {
                tx,
                tasks: Vec::new(),
                generation: 1,
                peer_device_id: "pc-b".into(),
            },
        );

        let payload = bincode::serialize(&CapturedEvent::Key {
            key: "A".into(),
            ctrl: false,
            alt: false,
            shift: false,
            down: true,
        })
        .unwrap();
        let frame = |seq: u64| InboundFrame {
            key: PeerKey::Accepted(1),
            generation: 1,
            peer_device_id: "pc-b".into(),
            peer_fingerprint: None,
            message: Message::InputEvent {
                target: "pc-a".into(),
                payload: payload.clone(),
                seq,
            },
        };

        runtime.dispatch(frame(1));
        assert_eq!(
            runtime.input_events_in_window, 1,
            "the first frame of the connection is applied"
        );
        assert_eq!(runtime.input_source.as_deref(), Some("pc-b"));

        runtime.dispatch(frame(1));
        assert_eq!(
            runtime.input_events_in_window, 1,
            "a replayed frame must not consume rate-limit quota"
        );

        runtime.dispatch(frame(3));
        assert_eq!(
            runtime.input_events_in_window, 2,
            "a gap from receiver-side drops is not a replay"
        );

        runtime.dispatch(frame(1));
        assert_eq!(
            runtime.input_events_in_window, 2,
            "an older frame stays rejected after a newer one arrived"
        );
    }
}
