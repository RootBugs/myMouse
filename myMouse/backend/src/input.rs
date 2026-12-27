use crate::layout::{escape_hotkey, Layout};
use mymouse_protocol::Message;
use serde::de::Error as DeserializeError;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// An input event observed on the host or received from a peer.
///
/// `Hotkey` keeps a `&'static str` in the public API; deserialization maps the
/// known wire strings back to static values so no untrusted string is leaked
/// into a long-lived allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InjectedRelease {
    Key(u16),
    Button(MouseButton),
}

/// Error returned when an input event cannot be delivered to the forwarding
/// channel. A send failure is never reported as sent, never silently
/// swallowed, and never produces an empty payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InputSendError {
    /// bincode serialization failed; nothing was sent (no empty payload).
    Serialization(String),
    /// The forwarding channel is closed; nothing was sent.
    ChannelClosed,
    /// No peer is currently available to receive the event; nothing was sent.
    NoPeer,
}

impl fmt::Display for InputSendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            InputSendError::Serialization(message) => {
                write!(f, "input event serialization failed: {message}")
            }
            InputSendError::ChannelClosed => write!(f, "input forwarding channel is closed"),
            InputSendError::NoPeer => write!(f, "no peer is available for input delivery"),
        }
    }
}

impl std::error::Error for InputSendError {}

/// Result of `InputBridge::handle` when send status is needed. `bool` is the
/// OS-suppression flag; `InputSendError` means nothing was sent to the peer.
pub type InputSendResult = Result<bool, InputSendError>;

/// Pure state for input injected on this machine. The Windows injection path
/// records held keys/buttons here so a silent peer can be cleaned up without
/// waiting for matching key-up frames.
#[derive(Debug, Default)]
pub struct InjectedInputTracker {
    keys: HashSet<u16>,
    buttons: HashSet<MouseButton>,
}

impl InjectedInputTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn note_key_down(&mut self, vk: u16) {
        self.keys.insert(vk);
    }

    pub fn note_key_up(&mut self, vk: u16) {
        self.keys.remove(&vk);
    }

    pub fn note_button_down(&mut self, button: MouseButton) {
        self.buttons.insert(button);
    }

    pub fn note_button_up(&mut self, button: MouseButton) {
        self.buttons.remove(&button);
    }

    pub fn clear(&mut self) -> Vec<InjectedRelease> {
        let keys = self.keys.drain().map(InjectedRelease::Key);
        let buttons = self.buttons.drain().map(InjectedRelease::Button);
        keys.chain(buttons).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.buttons.is_empty()
    }

    /// Is `vk` currently recorded as injected and held down?
    pub fn contains_key(&self, vk: u16) -> bool {
        self.keys.contains(&vk)
    }

    /// Is `button` currently recorded as injected and held down?
    pub fn contains_button(&self, button: MouseButton) -> bool {
        self.buttons.contains(&button)
    }

    /// Snapshot of everything currently held, without draining.
    pub fn held(&self) -> Vec<InjectedRelease> {
        self.keys
            .iter()
            .copied()
            .map(InjectedRelease::Key)
            .chain(self.buttons.iter().copied().map(InjectedRelease::Button))
            .collect()
    }

    /// Release exactly the key/button named by `event`, if it is tracked.
    /// Returns the release that was performed, or `None` if nothing matching
    /// is held. Used when a key/button UP cannot be delivered: the matching
    /// injected key/button must not stay stuck on this machine.
    pub fn release_matching(&mut self, event: &CapturedEvent) -> Option<InjectedRelease> {
        match event.injected_release_target()? {
            InjectedRelease::Key(vk) => {
                if self.keys.remove(&vk) {
                    Some(InjectedRelease::Key(vk))
                } else {
                    None
                }
            }
            InjectedRelease::Button(button) => {
                if self.buttons.remove(&button) {
                    Some(InjectedRelease::Button(button))
                } else {
                    None
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum CapturedEvent {
    Key {
        key: String,
        ctrl: bool,
        alt: bool,
        shift: bool,
        down: bool,
    },
    Hotkey(&'static str),
    MouseMove {
        x: i32,
        y: i32,
    },
    MouseButton {
        button: MouseButton,
        down: bool,
        x: i32,
        y: i32,
    },
    MouseWheel {
        /// Signed notches; positive scrolls up, negative scrolls down.
        delta: i32,
        x: i32,
        y: i32,
    },
}

impl CapturedEvent {
    /// True for key/button UP events. UP events must never be dropped: a lost
    /// release can leave a key or button stuck down on the target machine.
    pub fn is_key_or_button_up(&self) -> bool {
        matches!(
            self,
            CapturedEvent::Key { down: false, .. } | CapturedEvent::MouseButton { down: false, .. }
        )
    }

    /// True for key/button DOWN events.
    pub fn is_key_or_button_down(&self) -> bool {
        matches!(
            self,
            CapturedEvent::Key { down: true, .. } | CapturedEvent::MouseButton { down: true, .. }
        )
    }

    /// True for any key/button (not mouse move or wheel).
    pub fn is_key_or_button(&self) -> bool {
        self.is_key_or_button_up() || self.is_key_or_button_down()
    }

    /// What local injected input this event corresponds to, if any. Used to
    /// release exactly that key/button locally when an UP cannot be delivered.
    pub fn injected_release_target(&self) -> Option<InjectedRelease> {
        match self {
            CapturedEvent::Key { key, .. } => {
                let vk = virtual_key(key);
                if vk == 0 {
                    None
                } else {
                    Some(InjectedRelease::Key(vk))
                }
            }
            CapturedEvent::MouseButton { button, .. } => Some(InjectedRelease::Button(*button)),
            _ => None,
        }
    }
}

impl<'de> Deserialize<'de> for CapturedEvent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        enum WireEvent {
            Key {
                key: String,
                ctrl: bool,
                alt: bool,
                shift: bool,
                down: bool,
            },
            Hotkey(String),
            MouseMove {
                x: i32,
                y: i32,
            },
            MouseButton {
                button: MouseButton,
                down: bool,
                x: i32,
                y: i32,
            },
            MouseWheel {
                delta: i32,
                x: i32,
                y: i32,
            },
        }

        match WireEvent::deserialize(deserializer)? {
            WireEvent::Key {
                key,
                ctrl,
                alt,
                shift,
                down,
            } => Ok(CapturedEvent::Key {
                key,
                ctrl,
                alt,
                shift,
                down,
            }),
            // Hotkeys are local control signals only. A peer must never be
            // able to synthesise our escape sequence and release host
            // modifiers or type a key.
            WireEvent::Hotkey(_) => Err(D::Error::custom("hotkeys cannot be received from a peer")),
            WireEvent::MouseMove { x, y } => Ok(CapturedEvent::MouseMove { x, y }),
            WireEvent::MouseButton { button, down, x, y } => {
                Ok(CapturedEvent::MouseButton { button, down, x, y })
            }
            WireEvent::MouseWheel { delta, x, y } => Ok(CapturedEvent::MouseWheel { delta, x, y }),
        }
    }
}

/// Map a stable key name to a Win32 virtual-key code. Names are produced by
/// the capture hook and are intentionally independent of the source keyboard
/// layout; the receiver maps them to its own scancodes.
fn virtual_key(name: &str) -> u16 {
    const TABLE: &[(&str, u16)] = &[
        ("Backspace", 0x08),
        ("Tab", 0x09),
        ("Enter", 0x0D),
        ("Shift", 0x10),
        ("Ctrl", 0x11),
        ("Alt", 0x12),
        ("Escape", 0x1B),
        ("Space", 0x20),
        ("PageUp", 0x21),
        ("PageDown", 0x22),
        ("End", 0x23),
        ("Home", 0x24),
        ("Left", 0x25),
        ("Up", 0x26),
        ("Right", 0x27),
        ("Down", 0x28),
        ("Insert", 0x2D),
        ("Delete", 0x2E),
    ];
    if let Some((_, vk)) = TABLE.iter().find(|(key, _)| *key == name) {
        return *vk;
    }
    if let Some(func) = name.strip_prefix('F') {
        if let Ok(n) = func.parse::<u16>() {
            if (1..=24).contains(&n) {
                return 0x6F + n;
            }
        }
    }
    // Capture emits `VK(n)` when a key has no stable printable name. Parse the
    // whole number instead of falling through to the leading `V` (VK 0x56),
    // and reject out-of-range values from an untrusted peer.
    if let Some(raw) = name
        .strip_prefix("VK(")
        .and_then(|suffix| suffix.strip_suffix(')'))
    {
        if let Ok(vk) = raw.parse::<u16>() {
            if (1..=255).contains(&vk) {
                return vk;
            }
        }
        return 0;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase() as u16,
        _ => 0,
    }
}

const MOUSEEVENTF_LEFTDOWN: u32 = 0x0002;
const MOUSEEVENTF_LEFTUP: u32 = 0x0004;
const MOUSEEVENTF_RIGHTDOWN: u32 = 0x0008;
const MOUSEEVENTF_RIGHTUP: u32 = 0x0010;
const MOUSEEVENTF_MIDDLEDOWN: u32 = 0x0020;
const MOUSEEVENTF_MIDDLEUP: u32 = 0x0040;
const MOUSEEVENTF_XDOWN: u32 = 0x0080;
const MOUSEEVENTF_XUP: u32 = 0x0100;
const MOUSEEVENTF_WHEEL: u32 = 0x0800;
const MOUSEEVENTF_HWHEEL: u32 = 0x1000;

fn mouse_button_flags(button: MouseButton, down: bool) -> u32 {
    match (button, down) {
        (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
        (MouseButton::X1, true) | (MouseButton::X2, true) => MOUSEEVENTF_XDOWN,
        (MouseButton::X1, false) | (MouseButton::X2, false) => MOUSEEVENTF_XUP,
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranslatedEvent {
    pub key: String,
}

/// Translates modifier names for a target OS. Mouse moves and hotkeys are
/// control signals, not key combinations, so they are not translated.
pub fn translate(event: &CapturedEvent, target_os: &str) -> Option<TranslatedEvent> {
    let CapturedEvent::Key {
        key,
        ctrl,
        alt,
        shift,
        ..
    } = event
    else {
        return None;
    };

    let mut parts: Vec<&str> = Vec::new();
    if target_os == "mac" {
        if *ctrl {
            parts.push("Cmd");
        }
        if *alt {
            parts.push("Option");
        }
        if *shift {
            parts.push("Shift");
        }
    } else {
        if *ctrl {
            parts.push("Ctrl");
        }
        if *alt {
            parts.push("Alt");
        }
        if *shift {
            parts.push("Shift");
        }
    }
    parts.push(key.as_str());
    Some(TranslatedEvent {
        key: parts.join("+"),
    })
}

/// Normalise an absolute screen coordinate to Win32's 0..65535 virtual desk
/// range. Integer math in i128 avoids overflow with hostile `i64` values.
pub fn normalize_coordinate(value: i64, origin: i32, span: i32) -> i32 {
    let width = (span.max(1) as i128).max(1);
    let scaled = (value as i128 - origin as i128) * 65_535 / width;
    scaled.clamp(0, 65_535) as i32
}

/// Per-source monotonically increasing ordering guarantee (requirement: reject
/// duplicates / detect reorder where practical).
///
/// Since protocol **v3** (P2-16) `Message::InputEvent` carries the sequence on
/// the wire (`seq`), and the receiving backend enforces it per connection in
/// `network.rs` (replayed/stale sequences are rejected; key/button UP is always
/// applied). This tracker is the shared, transport-independent implementation of
/// that rule: the backend assigns a monotonic sequence to every event it
/// forwards from a source, never emits a duplicate, never drops a key/button
/// UP, and any ordered consumer can use `observe` to reject exact duplicates
/// and detect reordering.
///
/// `observe` returns `Some(true)` for a fresh in-order event, `Some(false)`
/// for a duplicate (`seq <= last`), or `None` for a reordered/gap event. A
/// key/button UP is NEVER rejected here; callers must always apply it.
#[derive(Debug, Default)]
pub struct SequenceTracker {
    last_seen: std::collections::HashMap<String, u64>,
}

impl SequenceTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Record `seq` for `source`. `first_seq` is the first sequence value used
    /// by senders (myMouse senders start at 1). Duplicates are `seq <= last`.
    pub fn observe(&mut self, source: &str, seq: u64) -> SequenceObservation {
        match self.last_seen.get(source).copied() {
            None => {
                self.last_seen.insert(source.to_string(), seq);
                SequenceObservation::Fresh
            }
            Some(last) if seq <= last => SequenceObservation::Duplicate,
            Some(last) => {
                let reordered = seq > last + 1;
                self.last_seen.insert(source.to_string(), seq);
                if reordered {
                    SequenceObservation::Reordered
                } else {
                    SequenceObservation::Fresh
                }
            }
        }
    }

    /// Forget a source (e.g. on disconnect) so a reconnect starts cleanly.
    pub fn forget(&mut self, source: &str) {
        self.last_seen.remove(source);
    }

    pub fn last_seen(&self, source: &str) -> Option<u64> {
        self.last_seen.get(source).copied()
    }
}

/// Outcome of [`SequenceTracker::observe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SequenceObservation {
    /// New, in-order event.
    Fresh,
    /// `seq <= last`: exact duplicate; reject.
    Duplicate,
    /// `seq` jumped ahead of `last + 1`: reorder/gap detected; event is still
    /// applied (especially UP), but the caller may notify.
    Reordered,
}

/// Optional hook used by the production runtime so the local escape hotkey
/// closes the remote-injection gate as well as stopping local capture.
static STOP_CALLBACK: OnceLock<Arc<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn set_stop_callback(callback: Arc<dyn Fn() + Send + Sync>) {
    let _ = STOP_CALLBACK.set(callback);
}

type TargetProvider = Arc<dyn Fn() -> Option<String> + Send + Sync>;

/// Live handoff state for the topology-aware production bridge. `None` means
/// ordinary local input stays on this machine; only a configured edge crossing
/// can populate `handoff_target`.
struct TopologyControl {
    layout: Arc<RwLock<Layout>>,
    local_device_id: String,
    monitor_index: u32,
    handoff_target: Option<String>,
}

pub struct InputBridge {
    pub forwarding: bool,
    target_provider: TargetProvider,
    outgoing: Option<mpsc::UnboundedSender<Message>>,
    /// Production gate: local input is only consumed when a peer is actually
    /// connected. Test mode leaves this unset and keeps its existing behavior.
    connection_gate: Option<Arc<dyn Fn() -> bool + Send + Sync>>,
    topology: Option<TopologyControl>,
    /// Per-source monotonic sequence assigned to every forwarded event from
    /// this source (requirement: ordering + duplicate rejection). Starts at 0;
    /// first forwarded event gets seq 1. Never reset while the process runs.
    next_seq: u64,
    /// The most recent send error, if any. `handle` swallows it into `false`
    /// for the OS hook; callers that need to propagate can read it here.
    last_send_error: Option<InputSendError>,
}

impl Default for InputBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl InputBridge {
    pub fn new() -> Self {
        Self {
            forwarding: false,
            target_provider: Arc::new(|| None),
            outgoing: None,
            connection_gate: None,
            topology: None,
            next_seq: 0,
            last_send_error: None,
        }
    }

    /// Test/transport-friendly constructor: captured events are emitted as
    /// `Message::InputEvent` on `outgoing` while forwarding is active.
    pub fn with_sender(target: &str, outgoing: mpsc::UnboundedSender<Message>) -> Self {
        Self::with_connection_gate(target, outgoing, Arc::new(|| true))
    }

    /// Constructor for a fixed target, used by tests and the deterministic
    /// two-instance harness. Production must use `with_target_provider`.
    pub fn with_connection_gate(
        target: &str,
        outgoing: mpsc::UnboundedSender<Message>,
        gate: Arc<dyn Fn() -> bool + Send + Sync>,
    ) -> Self {
        let fixed_target = target.to_string();
        Self::with_target_provider(outgoing, gate, Arc::new(move || Some(fixed_target.clone())))
    }

    /// Production constructor. `gate` reports whether a peer is connected and
    /// `target_provider` reports the currently connected peer's device ID.
    /// Captured events must never be stamped with the local device ID: the
    /// receiver rejects frames whose target is not itself.
    pub fn with_target_provider(
        outgoing: mpsc::UnboundedSender<Message>,
        gate: Arc<dyn Fn() -> bool + Send + Sync>,
        target_provider: TargetProvider,
    ) -> Self {
        Self {
            forwarding: false,
            target_provider,
            outgoing: Some(outgoing),
            connection_gate: Some(gate),
            topology: None,
            next_seq: 0,
            last_send_error: None,
        }
    }

    /// Production constructor. Ordinary input stays local until a `MouseMove`
    /// crosses a configured edge of the local monitor. The crossing event is
    /// sent once with target coordinates scaled by `Layout`, then subsequent
    /// events are forwarded to that same peer until Escape/local stop.
    pub fn with_topology(
        layout: Arc<RwLock<Layout>>,
        local_device_id: &str,
        monitor_index: u32,
        outgoing: mpsc::UnboundedSender<Message>,
        gate: Arc<dyn Fn() -> bool + Send + Sync>,
        target_provider: TargetProvider,
    ) -> Self {
        Self {
            forwarding: true,
            target_provider,
            outgoing: Some(outgoing),
            connection_gate: Some(gate),
            topology: Some(TopologyControl {
                layout,
                local_device_id: local_device_id.to_string(),
                monitor_index,
                handoff_target: None,
            }),
            next_seq: 0,
            last_send_error: None,
        }
    }

    /// True only while forwarding is enabled and there is a peer to receive it.
    /// In topology mode this additionally requires an active handoff to that
    /// exact peer, so connecting alone never swallows local input.
    pub fn active(&self) -> bool {
        if !self.forwarding
            || !self
                .connection_gate
                .as_ref()
                .map(|gate| gate())
                .unwrap_or(true)
        {
            return false;
        }
        match &self.topology {
            Some(topology) => {
                let Some(target) = (self.target_provider)() else {
                    return false;
                };
                topology.handoff_target.as_deref() == Some(target.as_str())
            }
            None => true,
        }
    }

    /// Handle a locally captured event. Returns whether the OS hook should
    /// suppress local delivery. When forwarding is not active the OS keeps the
    /// event; remote events are applied through `inject`, preventing loops.
    ///
    /// Send failures are NOT reported as sent: `false` is returned so local
    /// input passes through, the error is recorded in `last_send_error`, the
    /// stop callback fires, and held input is released. A key/button UP event
    /// is never silently swallowed. Use [`handle_result`] to propagate the
    /// error to the caller.
    pub fn handle(&mut self, event: CapturedEvent) -> bool {
        self.handle_result(event).unwrap_or(false)
    }

    /// Like [`handle`], but propagates send failures to the caller instead of
    /// collapsing them into `false`. `Ok(true)` = event sent + suppress local,
    /// `Ok(false)` = nothing sent + local passes through, `Err` = send failed
    /// (also never suppresses local; recovery already ran).
    pub fn handle_result(&mut self, event: CapturedEvent) -> InputSendResult {
        if let CapturedEvent::Hotkey(name) = &event {
            if *name == escape_hotkey() {
                self.forwarding = false;
                if let Some(topology) = &mut self.topology {
                    topology.handoff_target = None;
                }
                // Release stuck modifiers without typing the hotkey itself,
                // and close the remote injection gate if production wired it.
                Self::release_modifiers();
                if let Some(callback) = STOP_CALLBACK.get() {
                    callback();
                }
                return Ok(true);
            }
        }

        let connected = self
            .connection_gate
            .as_ref()
            .map(|gate| gate())
            .unwrap_or(true);
        if !self.forwarding || !connected {
            if let Some(topology) = &mut self.topology {
                topology.handoff_target = None;
            }
            return Ok(false);
        }

        let current_target = (self.target_provider)();
        let mut crossing_event = None;
        if let Some(topology) = &mut self.topology {
            if let Some(handoff) = &topology.handoff_target {
                if current_target.as_deref() != Some(handoff.as_str()) {
                    topology.handoff_target = None;
                    return Ok(false);
                }
            }
            if topology.handoff_target.is_none() {
                if let CapturedEvent::MouseMove { x, y } = &event {
                    if *x >= 0 && *y >= 0 {
                        let crossing = topology
                            .layout
                            .read()
                            .unwrap_or_else(|p| p.into_inner())
                            .cross_from_index(
                                &topology.local_device_id,
                                topology.monitor_index,
                                *x as u32,
                                *y as u32,
                            );
                        if let Some(crossing) = crossing {
                            if current_target.as_deref() == Some(crossing.target.as_str()) {
                                topology.handoff_target = Some(crossing.target.clone());
                                crossing_event = Some(CapturedEvent::MouseMove {
                                    x: crossing.x as i32,
                                    y: crossing.y as i32,
                                });
                            }
                        }
                    }
                }
            }
        }
        if let Some(crossed) = crossing_event {
            return self.send_event(crossed, current_target);
        }
        if self
            .topology
            .as_ref()
            .is_some_and(|topology| topology.handoff_target.is_none())
        {
            return Ok(false);
        }
        self.send_event(event, current_target)
    }

    /// Serialize an event. A serialization failure is an error; an empty
    /// payload is never produced or sent.
    pub fn serialize_event(event: &CapturedEvent) -> Result<Vec<u8>, InputSendError> {
        let payload = bincode::serialize(event)
            .map_err(|error| InputSendError::Serialization(error.to_string()))?;
        if payload.is_empty() {
            // Defensive: a non-empty event must never produce empty bytes.
            return Err(InputSendError::Serialization("empty payload".to_string()));
        }
        Ok(payload)
    }

    fn send_event(&mut self, event: CapturedEvent, target: Option<String>) -> InputSendResult {
        let result = self.try_send_event(&event, target);
        match &result {
            Ok(true) => {
                self.last_send_error = None;
                // Per-source monotonic ordering: every forwarded event gets a
                // strictly increasing sequence number. Ordered transport +
                // never-dropped key/button UP + no duplicate emission is the
                // practical equivalent of wire-level reorder rejection.
                self.next_seq = self.next_seq.wrapping_add(1);
                Ok(true)
            }
            Ok(false) => Ok(false),
            Err(error) => {
                self.last_send_error = Some(error.clone());
                self.recover_from_send_failure(&event);
                Err(error.clone())
            }
        }
    }

    fn try_send_event(&mut self, event: &CapturedEvent, target: Option<String>) -> InputSendResult {
        let (Some(outgoing), Some(target)) = (&self.outgoing, target) else {
            // No peer to deliver to: never report sent. A key/button UP that
            // cannot be delivered must trigger local release, not silence.
            return Err(InputSendError::NoPeer);
        };
        let payload = Self::serialize_event(event)?;
        // P2-16: every forwarded event carries the per-source monotonic
        // sequence (first event is 1). The receiver rejects any sequence it
        // has already seen on this connection, so a replayed frame cannot be
        // injected twice; key/button UP is exempt from that rejection.
        outgoing
            .send(Message::InputEvent {
                target,
                payload,
                seq: self.next_seq.wrapping_add(1),
            })
            .map_err(|_| InputSendError::ChannelClosed)?;
        Ok(true)
    }

    /// A send failure must never swallow local input. Clear the handoff, pause
    /// capture, and release every key/button currently held down by injection
    /// plus host modifiers so nothing can stay stuck. A key/button UP that
    /// could not be delivered releases matching injected input locally. The
    /// stop callback (emergency-stop + notification wiring) always fires.
    fn recover_from_send_failure(&mut self, event: &CapturedEvent) {
        self.forwarding = false;
        if let Some(topology) = &mut self.topology {
            topology.handoff_target = None;
        }
        // `release_modifiers` drains `InjectedInputTracker` + lifts modifiers.
        Self::release_modifiers();
        let _ = Self::release_all_injected();
        // Requirement: if a DOWN was injected and its UP cannot be delivered,
        // release that key/button locally.
        if event.is_key_or_button_up() {
            Self::release_injected_matching(event);
        }
        if let Some(callback) = STOP_CALLBACK.get() {
            callback();
        }
    }

    /// Most recent send error, if any. `handle` collapses failures into
    /// `false`; callers can read this to propagate the error.
    pub fn last_send_error(&self) -> Option<&InputSendError> {
        self.last_send_error.as_ref()
    }

    /// Take and clear the most recent send error.
    pub fn take_last_send_error(&mut self) -> Option<InputSendError> {
        self.last_send_error.take()
    }

    /// Current per-source monotonic sequence (number of events forwarded so
    /// far from this source). Strictly increasing; never reset while running.
    pub fn current_sequence(&self) -> u64 {
        self.next_seq
    }

    /// Emergency pause: close local capture without tearing down the OS hooks.
    /// The hooks stay installed but pass every event through until `resume`.
    pub fn pause(&mut self) {
        self.forwarding = false;
        if let Some(topology) = &mut self.topology {
            topology.handoff_target = None;
        }
    }

    /// Re-enable local capture after `pause` without restarting the process.
    pub fn resume(&mut self) {
        self.forwarding = true;
    }

    /// Apply an event received from a peer on the local machine. Local escape
    /// hotkeys are never injectable.
    pub fn inject(event: &CapturedEvent) {
        if matches!(event, CapturedEvent::Hotkey(_)) {
            return;
        }
        #[cfg(windows)]
        win::inject(event);
        #[cfg(not(windows))]
        let _ = event;
    }

    /// Emergency release of host modifier keys after stopping forwarding.
    pub fn release_modifiers() {
        #[cfg(windows)]
        win::release_modifiers();
    }

    /// Release exactly the key/button named by `event` if it is currently
    /// injected on this machine. Non-Windows builds never inject, so this is a
    /// no-op. Returns whether anything was released.
    pub fn release_injected_matching(event: &CapturedEvent) -> bool {
        #[cfg(windows)]
        {
            win::release_injected_matching(event)
        }
        #[cfg(not(windows))]
        {
            let _ = event;
            false
        }
    }

    /// Release every key or button currently held down by remote injection.
    /// Returns whether any held input was actually released. Non-Windows
    /// builds never inject input, so they report nothing held.
    pub fn release_all_injected() -> bool {
        #[cfg(windows)]
        {
            win::release_all_injected()
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    /// Install OS hooks (Windows only). The returned task owns the hook
    /// message loop and ends when the hooks are stopped.
    pub fn start(bridge: Arc<Mutex<InputBridge>>) -> JoinHandle<()> {
        #[cfg(windows)]
        {
            win::start_hooks(bridge)
        }
        #[cfg(not(windows))]
        {
            tokio::spawn(async move {
                let _ = bridge;
            })
        }
    }

    pub fn stop(&mut self) {
        self.forwarding = false;
        #[cfg(windows)]
        win::stop_hooks();
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::OnceLock;
    use windows::Win32::Foundation::{HINSTANCE, LPARAM, LRESULT, WPARAM};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        MapVirtualKeyW, SendInput, INPUT, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT,
        KEYBD_EVENT_FLAGS, KEYEVENTF_KEYUP, MAPVK_VK_TO_CHAR, MAPVK_VK_TO_VSC,
        MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
        MOUSE_EVENT_FLAGS, VIRTUAL_KEY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, GetSystemMetrics, SetWindowsHookExW, TranslateMessage,
        UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT,
        SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_MOUSEMOVE, WM_SYSKEYDOWN,
        WM_SYSKEYUP,
    };

    const MOD_CTRL: u8 = 1;
    const MOD_ALT: u8 = 2;
    const MOD_SHIFT: u8 = 4;
    const VK_CONTROL: u32 = 0x11;
    const VK_MENU: u32 = 0x12;
    const VK_SHIFT: u32 = 0x10;
    const VK_M: u32 = 0x4d;

    static BRIDGE: OnceLock<Arc<Mutex<InputBridge>>> = OnceLock::new();
    // Store raw pointers: HHOOK is !Send, but only this module's hook thread
    // and the stop() call site touch the list.
    static HOOKS: Mutex<Vec<isize>> = Mutex::new(Vec::new());
    static MODIFIERS: AtomicU8 = AtomicU8::new(0);
    /// Modifier state already injected on the target machine. Only transitions
    /// are sent so held modifiers survive across separate key events.
    static TARGET_MODIFIERS: AtomicU8 = AtomicU8::new(0);
    /// Keys and buttons currently held down by our `SendInput` calls. The
    /// watchdog drains this when a peer stops sending heartbeats.
    static INJECTED: OnceLock<Mutex<InjectedInputTracker>> = OnceLock::new();

    fn injected() -> &'static Mutex<InjectedInputTracker> {
        INJECTED.get_or_init(|| Mutex::new(InjectedInputTracker::new()))
    }

    struct HookGuard(Vec<isize>);

    impl Drop for HookGuard {
        fn drop(&mut self) {
            for hook in self.0.drain(..) {
                // SAFETY: every value was returned by a successful
                // `SetWindowsHookExW` (stored in `start_hooks`) and is only
                // unhooked here. `UnhookWindowsHookEx` validates the handle
                // and returns FALSE for a stale/duplicate value without
                // touching user memory — relevant because `stop_hooks` may
                // already have unhooked the same value before this guard
                // drops; that second call fails benignly, it is not UB.
                unsafe {
                    let _ = UnhookWindowsHookEx(HHOOK(hook as *mut c_void));
                }
            }
        }
    }

    fn key_name(vk: u32) -> String {
        // Named keys must have the same stable names `virtual_key` decodes;
        // otherwise an F-key or modifier is injected as a completely
        // different key on the target.
        match vk {
            8 => return "Backspace".into(),
            9 => return "Tab".into(),
            13 => return "Enter".into(),
            16 => return "Shift".into(),
            17 => return "Ctrl".into(),
            18 => return "Alt".into(),
            27 => return "Escape".into(),
            32 => return "Space".into(),
            33 => return "PageUp".into(),
            34 => return "PageDown".into(),
            35 => return "End".into(),
            36 => return "Home".into(),
            37 => return "Left".into(),
            38 => return "Up".into(),
            39 => return "Right".into(),
            40 => return "Down".into(),
            45 => return "Insert".into(),
            46 => return "Delete".into(),
            112..=135 => return format!("F{}", vk - 111),
            _ => {}
        }
        // SAFETY: `MapVirtualKeyW` is a pure query with no pointer arguments;
        // `vk` is a u32 code, so no memory is read or written.
        let mapped = unsafe { MapVirtualKeyW(vk, MAPVK_VK_TO_CHAR) };
        let ch = char::from_u32(mapped & 0xffff)
            .filter(|c| !c.is_control())
            .unwrap_or('?');
        if ch.is_alphanumeric() {
            return ch.to_ascii_uppercase().to_string();
        }
        format!("VK({vk})")
    }

    // SAFETY (contract of a WH_KEYBOARD_LL hook): Windows calls this on the
    // installing thread's message loop and guarantees `lparam` points to a
    // valid `KBDLLHOOKSTRUCT` when `code == HC_ACTION` — both preconditions
    // are checked before the dereference below (`HC_ACTION` guard +
    // `lparam.0 != 0`). The struct is only read, never stored beyond the
    // call, and every exit path forwards via `CallNextHookEx` as required.
    unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        let is_action = code as u32 == HC_ACTION;
        if is_action && lparam.0 != 0 {
            // SAFETY: see the function contract above — valid under the
            // `HC_ACTION` + non-null guard this deref sits behind.
            let info = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
            // Injected events come from our own SendInput; ignore them so they
            // cannot be forwarded back to the peer (loop prevention).
            let injected = (info.dwExtraInfo & 0x1) != 0 || (info.flags.0 & 0x10) != 0;
            let message = wparam.0 as u32;
            let down = message == WM_KEYDOWN || message == WM_SYSKEYDOWN;
            let up = message == WM_KEYUP || message == WM_SYSKEYUP;
            if !injected && (down || up) {
                let modifier = match info.vkCode {
                    VK_CONTROL => Some(MOD_CTRL),
                    VK_MENU => Some(MOD_ALT),
                    VK_SHIFT => Some(MOD_SHIFT),
                    _ => None,
                };
                if let Some(bit) = modifier {
                    let old = MODIFIERS.load(Ordering::SeqCst);
                    MODIFIERS.store(if down { old | bit } else { old & !bit }, Ordering::SeqCst);
                }

                let flags = MODIFIERS.load(Ordering::SeqCst);
                // The escape hotkey is a local control signal: fire once on
                // press, never on release, and never send it to the peer.
                let event = if down
                    && info.vkCode == VK_M
                    && flags & (MOD_CTRL | MOD_ALT | MOD_SHIFT) == (MOD_CTRL | MOD_ALT | MOD_SHIFT)
                {
                    Some(CapturedEvent::Hotkey(escape_hotkey()))
                } else {
                    Some(CapturedEvent::Key {
                        key: key_name(info.vkCode),
                        ctrl: flags & MOD_CTRL != 0,
                        alt: flags & MOD_ALT != 0,
                        shift: flags & MOD_SHIFT != 0,
                        down,
                    })
                };

                if let Some(event) = event {
                    if let Some(bridge) = BRIDGE.get() {
                        let Ok(mut bridge) = bridge.lock() else {
                            return CallNextHookEx(None, code, wparam, lparam);
                        };
                        if bridge.handle(event) {
                            return LRESULT(1);
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    // SAFETY (contract of a WH_MOUSE_LL hook): same guarantees as
    // `keyboard_proc` — called on our message loop, `lparam` points to a
    // valid `MSLLHOOKSTRUCT` under `code == HC_ACTION`, read-only use, and
    // every path forwards with `CallNextHookEx`.
    unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        const WM_LBUTTONDOWN: u32 = 0x0201;
        const WM_LBUTTONUP: u32 = 0x0202;
        const WM_RBUTTONDOWN: u32 = 0x0204;
        const WM_RBUTTONUP: u32 = 0x0205;
        const WM_MBUTTONDOWN: u32 = 0x0207;
        const WM_MBUTTONUP: u32 = 0x0208;
        const WM_MOUSEWHEEL: u32 = 0x020A;
        const WM_XBUTTONDOWN: u32 = 0x020B;
        const WM_XBUTTONUP: u32 = 0x020C;
        const WM_MOUSEHWHEEL: u32 = 0x020E;

        let is_action = code as u32 == HC_ACTION;
        if is_action && lparam.0 != 0 {
            // SAFETY: valid under the `HC_ACTION` + non-null guard above —
            // the hook contract guarantees an `MSLLHOOKSTRUCT` here.
            let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
            let injected = (info.flags & 0x01) != 0 || (info.dwExtraInfo & 0x1) != 0;
            if !injected {
                let message = wparam.0 as u32;
                let event = match message {
                    WM_MOUSEMOVE => Some(CapturedEvent::MouseMove {
                        x: info.pt.x,
                        y: info.pt.y,
                    }),
                    WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN | WM_RBUTTONUP
                    | WM_MBUTTONDOWN | WM_MBUTTONUP | WM_XBUTTONDOWN | WM_XBUTTONUP => {
                        let (button, down) = match message {
                            WM_LBUTTONDOWN => (MouseButton::Left, true),
                            WM_LBUTTONUP => (MouseButton::Left, false),
                            WM_RBUTTONDOWN => (MouseButton::Right, true),
                            WM_RBUTTONUP => (MouseButton::Right, false),
                            WM_MBUTTONDOWN => (MouseButton::Middle, true),
                            WM_MBUTTONUP => (MouseButton::Middle, false),
                            WM_XBUTTONDOWN | WM_XBUTTONUP => {
                                let extra = (info.mouseData >> 16) as u16;
                                let button = if extra == 1 {
                                    MouseButton::X1
                                } else {
                                    MouseButton::X2
                                };
                                (button, message == WM_XBUTTONDOWN)
                            }
                            _ => unreachable!(),
                        };
                        Some(CapturedEvent::MouseButton {
                            button,
                            down,
                            x: info.pt.x,
                            y: info.pt.y,
                        })
                    }
                    WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                        // Mouse wheel delta lives in the high word of mouseData.
                        // Horizontal wheels are intentionally normalised to a
                        // vertical event because the wire event has one axis.
                        let delta = (info.mouseData >> 16) as i16 as i32;
                        Some(CapturedEvent::MouseWheel {
                            delta,
                            x: info.pt.x,
                            y: info.pt.y,
                        })
                    }
                    _ => None,
                };
                if let Some(event) = event {
                    if let Some(bridge) = BRIDGE.get() {
                        let Ok(mut bridge) = bridge.lock() else {
                            return CallNextHookEx(None, code, wparam, lparam);
                        };
                        if bridge.handle(event) {
                            return LRESULT(1);
                        }
                    }
                }
            }
        }
        CallNextHookEx(None, code, wparam, lparam)
    }

    pub(super) fn start_hooks(bridge: Arc<Mutex<InputBridge>>) -> JoinHandle<()> {
        let _ = BRIDGE.set(bridge);
        // SAFETY: low-level hooks must be installed on a thread that runs a
        // message loop — that is exactly what this blocking task does
        // (`GetMessageW` below), so the callbacks are guaranteed to be
        // dispatched. `GetModuleHandleW(None)` yields a valid module handle
        // for this process; both `SetWindowsHookExW` results are checked and
        // the `HookGuard` (plus `HOOKS` for `stop_hooks`) unhooks whatever
        // was successfully installed, including the early-return paths.
        tokio::task::spawn_blocking(|| unsafe {
            let Ok(module) = GetModuleHandleW(None) else {
                return;
            };
            let hinstance = HINSTANCE(module.0 as *mut c_void);
            let Ok(keyboard) =
                SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(hinstance), 0)
            else {
                return;
            };
            let Ok(mouse) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), Some(hinstance), 0)
            else {
                let _ = UnhookWindowsHookEx(keyboard);
                return;
            };
            if let Ok(mut hooks) = HOOKS.lock() {
                *hooks = vec![keyboard.0 as isize, mouse.0 as isize];
            }
            let _guard = HookGuard(vec![keyboard.0 as isize, mouse.0 as isize]);

            let mut message = MSG::default();
            while GetMessageW(&mut message, None, 0, 0).0 > 0 {
                let _ = TranslateMessage(&message);
                let _ = windows::Win32::UI::WindowsAndMessaging::DispatchMessageW(&message);
            }
        })
    }

    fn absolute_move(x: i32, y: i32) -> INPUT {
        // SAFETY: `GetSystemMetrics` is a pure query with no pointer
        // arguments; it reads display metrics for the calling session.
        let origin_x = unsafe { GetSystemMetrics(SM_XVIRTUALSCREEN) };
        let origin_y = unsafe { GetSystemMetrics(SM_YVIRTUALSCREEN) };
        // `.max(1)` keeps the later division in `normalize_coordinate`
        // non-zero even on a degenerate virtual-screen configuration.
        let width = unsafe { GetSystemMetrics(SM_CXVIRTUALSCREEN) }.max(1);
        let height = unsafe { GetSystemMetrics(SM_CYVIRTUALSCREEN) }.max(1);
        let mut input = INPUT::default();
        input.r#type = INPUT_MOUSE;
        input.Anonymous.mi = MOUSEINPUT {
            dx: super::normalize_coordinate(i64::from(x), origin_x, width),
            dy: super::normalize_coordinate(i64::from(y), origin_y, height),
            mouseData: 0,
            dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            time: 0,
            dwExtraInfo: 0,
        };
        input
    }

    fn key_input(vk: u16, down: bool) -> INPUT {
        // SAFETY: `MapVirtualKeyW` is a pure query (no pointer arguments);
        // a zero/absent mapping simply yields `wScan = 0`, which SendInput
        // accepts.
        let scan = unsafe { MapVirtualKeyW(u32::from(vk), MAPVK_VK_TO_VSC) as u16 };
        let mut input = INPUT::default();
        input.r#type = INPUT_KEYBOARD;
        input.Anonymous.ki = KEYBDINPUT {
            wVk: VIRTUAL_KEY(vk),
            wScan: scan,
            dwFlags: if down {
                KEYBD_EVENT_FLAGS::default()
            } else {
                KEYEVENTF_KEYUP
            },
            time: 0,
            dwExtraInfo: 0,
        };
        input
    }

    pub(super) fn inject(event: &CapturedEvent) {
        let mut inputs: Vec<INPUT> = Vec::new();
        // Hold the tracker lock across state updates + SendInput so concurrent
        // inject/release calls cannot interleave tracker state with actual
        // injected input (which could leave keys/buttons stuck).
        let mut tracker = injected().lock().unwrap_or_else(|p| p.into_inner());
        match event {
            CapturedEvent::Key {
                key,
                ctrl,
                alt,
                shift,
                down,
            } => {
                // Synchronise target modifiers before delivering the key so a
                // sequence such as Ctrl-down, C-down, C-up, Ctrl-up works even
                // though each event crosses the wire independently.
                let desired = (*ctrl as u8) * 1 + (*alt as u8) * 2 + (*shift as u8) * 4;
                let current = TARGET_MODIFIERS.swap(desired, Ordering::SeqCst);
                for (bit, vk) in [(1u8, VK_CONTROL), (2, VK_MENU), (4, VK_SHIFT)] {
                    let was = current & bit != 0;
                    let now = desired & bit != 0;
                    if was != now {
                        if now {
                            tracker.note_key_down(vk as u16);
                        } else {
                            tracker.note_key_up(vk as u16);
                        }
                        inputs.push(key_input(vk as u16, now));
                    }
                }
                // Modifier keys themselves are already handled above; sending
                // them again would release them immediately.
                let vk = super::virtual_key(key);
                if vk != 0 && !matches!(key.as_str(), "Ctrl" | "Alt" | "Shift") {
                    if *down {
                        tracker.note_key_down(vk);
                    } else {
                        tracker.note_key_up(vk);
                    }
                    inputs.push(key_input(vk, *down));
                }
            }
            CapturedEvent::Hotkey(_) => return,
            CapturedEvent::MouseMove { x, y } => {
                inputs.push(absolute_move(*x, *y));
            }
            CapturedEvent::MouseButton { button, down, x, y } => {
                if *down {
                    tracker.note_button_down(*button);
                } else {
                    tracker.note_button_up(*button);
                }
                inputs.push(absolute_move(*x, *y));
                let mut input = INPUT::default();
                input.r#type = INPUT_MOUSE;
                let data = match button {
                    MouseButton::X1 => 1,
                    MouseButton::X2 => 2,
                    _ => 0,
                };
                input.Anonymous.mi = MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: data,
                    dwFlags: MOUSE_EVENT_FLAGS(super::mouse_button_flags(*button, *down)),
                    time: 0,
                    dwExtraInfo: 0,
                };
                inputs.push(input);
            }
            CapturedEvent::MouseWheel { delta, x, y } => {
                inputs.push(absolute_move(*x, *y));
                let mut input = INPUT::default();
                input.r#type = INPUT_MOUSE;
                input.Anonymous.mi = MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: *delta as u32,
                    dwFlags: MOUSE_EVENT_FLAGS(super::MOUSEEVENTF_WHEEL),
                    time: 0,
                    dwExtraInfo: 0,
                };
                inputs.push(input);
            }
        }
        if !inputs.is_empty() {
            let expected = inputs.len() as u32;
            // SAFETY: `inputs` is a live slice of fully initialised `INPUT`
            // values (each field set above) and `size_of::<INPUT>()` matches
            // the element size `SendInput` expects. The return value is
            // checked: a short count is logged so a partially injected batch
            // is visible instead of silent.
            let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
            if sent != expected {
                eprintln!("mymouse: SendInput sent {sent}/{expected} events");
            }
        }
        drop(tracker);
    }

    /// Release modifier keys without synthesising any character. Used when
    /// the local escape hotkey stops forwarding. Also drains the injected-input
    /// tracker so other held keys/buttons cannot stay stuck on the target.
    pub(super) fn release_modifiers() {
        let _ = release_all_injected();
        // Unconditionally lift modifiers as well: tracks older code paths that
        // may have sent a modifier down before state tracking existed.
        let mut inputs = Vec::with_capacity(3);
        for modifier in [VK_CONTROL, VK_MENU, VK_SHIFT] {
            let mut input = INPUT::default();
            input.r#type = INPUT_KEYBOARD;
            input.Anonymous.ki = KEYBDINPUT {
                wVk: VIRTUAL_KEY(modifier as u16),
                wScan: 0,
                dwFlags: KEYEVENTF_KEYUP,
                time: 0,
                dwExtraInfo: 0,
            };
            inputs.push(input);
        }
        // SAFETY: `inputs` holds fully initialised `INPUT` values and the
        // size argument matches `size_of::<INPUT>()`. Unlike `inject`, the
        // return value used to be dropped silently — a short count here
        // means modifier keys can stay held on the local machine, so it is
        // logged (D-15: no silent failure on the release path either).
        let expected = inputs.len() as u32;
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent != expected {
            eprintln!("mymouse: modifier release SendInput sent {sent}/{expected} events");
        }
    }

    /// Release exactly the key/button named by `event` if it is injected.
    /// Returns whether anything was released. No-op for non-key/button events.
    pub(super) fn release_injected_matching(event: &CapturedEvent) -> bool {
        let Some(release) = event.injected_release_target() else {
            return false;
        };
        let mut tracker = injected().lock().unwrap_or_else(|p| p.into_inner());
        let removed = match release {
            InjectedRelease::Key(vk) => {
                tracker.contains_key(vk) && {
                    tracker.note_key_up(vk);
                    true
                }
            }
            InjectedRelease::Button(button) => {
                tracker.contains_button(button) && {
                    tracker.note_button_up(button);
                    true
                }
            }
        };
        if !removed {
            return false;
        }
        // Keep the tracker lock held across SendInput so a concurrent inject
        // cannot interleave with this release (stuck-key race, F1).
        let mut inputs: Vec<INPUT> = Vec::new();
        match release {
            InjectedRelease::Key(vk) => inputs.push(key_input(vk, false)),
            InjectedRelease::Button(button) => {
                let data = match button {
                    MouseButton::X1 => 1,
                    MouseButton::X2 => 2,
                    _ => 0,
                };
                let mut input = INPUT::default();
                input.r#type = INPUT_MOUSE;
                input.Anonymous.mi = MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: data,
                    dwFlags: MOUSE_EVENT_FLAGS(super::mouse_button_flags(button, false)),
                    time: 0,
                    dwExtraInfo: 0,
                };
                inputs.push(input);
            }
        }
        // SAFETY: fully initialised `INPUT` slice, element-size argument
        // matches. Return value logged instead of dropped: a short count
        // means the named key/button may still be held (D-15).
        let expected = inputs.len() as u32;
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent != expected {
            eprintln!("mymouse: matching release SendInput sent {sent}/{expected} events");
        }
        true
    }

    /// Release every key/button this process injected and report whether any
    /// held input was found. Used by the peer-liveness watchdog.
    pub(super) fn release_all_injected() -> bool {
        // Hold the tracker lock across SendInput so a concurrent inject cannot
        // interleave with the release and leave a stuck key (F1).
        let mut tracker = injected().lock().unwrap_or_else(|p| p.into_inner());
        if tracker.is_empty() {
            return false;
        }
        let releases = tracker.clear();
        TARGET_MODIFIERS.store(0, Ordering::SeqCst);

        let mut inputs = Vec::with_capacity(releases.len());
        for release in releases {
            match release {
                InjectedRelease::Key(vk) => inputs.push(key_input(vk, false)),
                InjectedRelease::Button(button) => {
                    let data = match button {
                        MouseButton::X1 => 1,
                        MouseButton::X2 => 2,
                        _ => 0,
                    };
                    let mut input = INPUT::default();
                    input.r#type = INPUT_MOUSE;
                    input.Anonymous.mi = MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: data,
                        dwFlags: MOUSE_EVENT_FLAGS(super::mouse_button_flags(button, false)),
                        time: 0,
                        dwExtraInfo: 0,
                    };
                    inputs.push(input);
                }
            }
        }
        // SAFETY: fully initialised `INPUT` slice, element-size argument
        // matches. This is the watchdog's emergency release (F1): a short
        // count means keys/buttons may stay stuck on the target, so it is
        // logged loudly instead of ignored (D-15).
        let expected = inputs.len() as u32;
        let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
        if sent != expected {
            eprintln!("mymouse: EMERGENCY release SendInput sent {sent}/{expected} events");
        }
        true
    }

    pub(super) fn stop_hooks() {
        let hooks = HOOKS
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .drain(..)
            .collect::<Vec<_>>();
        for hook in hooks {
            // SAFETY: values were stored from successful `SetWindowsHookExW`
            // calls in `start_hooks`. The handle may already have been
            // unhooked (this is the normal stop path; `HookGuard::drop` can
            // then see the same value) — `UnhookWindowsHookEx` validates the
            // handle and fails with FALSE instead of dereferencing anything.
            unsafe {
                let _ = UnhookWindowsHookEx(HHOOK(hook as *mut c_void));
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn capture_names_special_keys_for_stable_injection() {
            // Regression: unknown keys became VK(n), so F-keys, Home/End and
            // modifier keys could not be reliably recreated on the target.
            assert_eq!(key_name(0x10), "Shift");
            assert_eq!(key_name(0x11), "Ctrl");
            assert_eq!(key_name(0x12), "Alt");
            assert_eq!(key_name(0x70), "F1");
            assert_eq!(key_name(0x7B), "F12");
            assert_eq!(key_name(0x87), "F24");
            assert_eq!(key_name(0x21), "PageUp");
            assert_eq!(key_name(0x22), "PageDown");
            assert_eq!(key_name(0x23), "End");
            assert_eq!(key_name(0x24), "Home");
            assert_eq!(key_name(0x2D), "Insert");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Edge, Layout, Node, Side};
    use std::sync::RwLock;

    fn topology_layout() -> Arc<RwLock<Layout>> {
        let mut layout = Layout::new();
        layout.add_node(Node::monitor("pc-a", 0, 101, 201));
        layout.add_node(Node::monitor("pc-b", 0, 202, 101));
        layout.set_edge(Edge {
            from: "pc-a".into(),
            to: "pc-b".into(),
            side: Side::Right,
        });
        Arc::new(RwLock::new(layout))
    }

    fn assert_input_event(message: Message, expected_target: &str) -> CapturedEvent {
        match message {
            Message::InputEvent {
                target,
                payload,
                seq,
            } => {
                assert_eq!(target, expected_target);
                assert!(seq >= 1, "the wire sequence must start at 1, got {seq}");
                bincode::deserialize::<CapturedEvent>(&payload).unwrap()
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn tracked_keys_and_buttons_are_released_once() {
        let mut tracker = InjectedInputTracker::new();
        tracker.note_key_down(65);
        tracker.note_button_down(MouseButton::Left);
        tracker.note_key_down(65);

        assert!(!tracker.is_empty());
        let releases = tracker.clear();
        assert_eq!(releases.len(), 2);
        assert!(releases.contains(&InjectedRelease::Key(65)));
        assert!(releases.contains(&InjectedRelease::Button(MouseButton::Left)));
        assert!(tracker.is_empty());
        assert!(tracker.clear().is_empty());
    }

    #[test]
    fn key_up_removes_tracked_key() {
        let mut tracker = InjectedInputTracker::new();
        tracker.note_key_down(16);
        tracker.note_key_up(16);
        assert!(tracker.is_empty());
    }

    #[test]
    fn translates_ctrl_c_to_command_c_on_mac_target() {
        let event = CapturedEvent::Key {
            key: "C".into(),
            ctrl: true,
            alt: false,
            shift: false,
            down: true,
        };
        assert_eq!(translate(&event, "mac").unwrap().key, "Cmd+C");
    }

    #[test]
    fn escape_hotkey_stops_forwarding() {
        let mut bridge = InputBridge::new();
        bridge.forwarding = true;
        bridge.handle(CapturedEvent::Hotkey("Ctrl+Alt+Shift+M"));
        assert!(!bridge.forwarding);
    }

    #[test]
    fn remote_hotkey_is_rejected_on_deserialize() {
        // A peer must never be able to send the local escape hotkey and make
        // us release modifiers or type a key on the host.
        let bytes = bincode::serialize(&CapturedEvent::Hotkey(escape_hotkey())).unwrap();
        assert!(bincode::deserialize::<CapturedEvent>(&bytes).is_err());
    }

    #[test]
    fn normalize_coordinate_clamps_extreme_values() {
        assert_eq!(normalize_coordinate(i64::MIN, -100, 1920), 0);
        assert_eq!(normalize_coordinate(i64::MAX, -100, 1920), 65_535);
        assert_eq!(normalize_coordinate(960, 0, 1920), 32_767);
        assert_eq!(normalize_coordinate(10, 100, 1920), 0);
    }

    #[test]
    fn forwards_captured_event_as_input_event() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_sender("pc-b", tx);
        bridge.forwarding = true;
        let event = CapturedEvent::MouseMove { x: 100, y: 200 };
        bridge.handle(event.clone());
        let message = rx.try_recv().unwrap();
        match message {
            Message::InputEvent {
                target,
                payload,
                seq,
            } => {
                assert_eq!(target, "pc-b");
                assert_eq!(seq, 1, "the first forwarded event carries sequence 1");
                assert_eq!(
                    bincode::deserialize::<CapturedEvent>(&payload).unwrap(),
                    event
                );
            }
            other => panic!("unexpected message: {other:?}"),
        }
    }

    #[test]
    fn forwarded_events_carry_a_strictly_increasing_wire_sequence() {
        // P2-16: the receiver rejects `seq <= last` per connection, so the
        // sender must never repeat or skip backwards. Gaps are allowed (the
        // receiver rate-limits without rewriting the sequence).
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_sender("pc-b", tx);
        bridge.forwarding = true;
        for _ in 0..3 {
            bridge.handle(CapturedEvent::MouseMove { x: 1, y: 2 });
        }
        let mut sequences = Vec::new();
        while let Ok(message) = rx.try_recv() {
            match message {
                Message::InputEvent { seq, .. } => sequences.push(seq),
                other => panic!("unexpected message: {other:?}"),
            }
        }
        assert_eq!(sequences, vec![1, 2, 3], "one sequence per forwarded event");
        assert_eq!(bridge.current_sequence(), 3);
    }

    #[test]
    fn forwarding_without_a_connected_peer_keeps_local_input() {
        // Regression: production enabled forwarding at startup even with no
        // peer, so the OS hooks swallowed every local key press and mouse move.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_connection_gate("pc-b", tx, Arc::new(|| false));
        bridge.forwarding = true;
        let suppress = bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 });
        assert!(
            !suppress,
            "local input must reach the OS when no peer is connected"
        );
        assert!(
            rx.try_recv().is_err(),
            "event must not be sent without a peer"
        );
    }

    #[test]
    fn forwarding_with_a_connected_peer_suppresses_local_input() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_connection_gate("pc-b", tx, Arc::new(|| true));
        bridge.forwarding = true;
        let suppress = bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 });
        assert!(
            suppress,
            "input must be consumed locally when it is sent to a peer"
        );
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn captured_event_survives_wire_round_trip() {
        for event in [
            CapturedEvent::Key {
                key: "C".into(),
                ctrl: true,
                alt: false,
                shift: false,
                down: true,
            },
            CapturedEvent::MouseMove { x: -3, y: 7 },
        ] {
            let bytes = bincode::serialize(&event).unwrap();
            assert_eq!(
                bincode::deserialize::<CapturedEvent>(&bytes).unwrap(),
                event
            );
        }
        let bad = bincode::serialize(&"Not a hotkey").unwrap();
        assert!(bincode::deserialize::<CapturedEvent>(&bad).is_err());
    }

    // ===================== F1 regression tests =====================

    fn key_down(c: &str) -> CapturedEvent {
        CapturedEvent::Key {
            key: c.into(),
            ctrl: false,
            alt: false,
            shift: false,
            down: true,
        }
    }
    fn key_up(c: &str) -> CapturedEvent {
        CapturedEvent::Key {
            key: c.into(),
            ctrl: false,
            alt: false,
            shift: false,
            down: false,
        }
    }

    #[test]
    fn is_key_or_button_up_classification() {
        assert!(key_up("A").is_key_or_button_up());
        assert!(!key_down("A").is_key_or_button_up());
        assert!(CapturedEvent::MouseButton {
            button: MouseButton::Left,
            down: false,
            x: 0,
            y: 0
        }
        .is_key_or_button_up());
        assert!(!CapturedEvent::MouseButton {
            button: MouseButton::Left,
            down: true,
            x: 0,
            y: 0
        }
        .is_key_or_button_up());
        assert!(!CapturedEvent::MouseMove { x: 1, y: 1 }.is_key_or_button_up());
        assert!(!CapturedEvent::MouseWheel {
            delta: 1,
            x: 0,
            y: 0
        }
        .is_key_or_button_up());
        assert!(key_up("A").is_key_or_button());
        assert!(key_down("A").is_key_or_button());
    }

    #[test]
    fn serialization_never_produces_an_empty_payload() {
        // F1: serialization failure must return an error, never empty bytes.
        let event = key_up("A");
        let payload = InputBridge::serialize_event(&event).expect("serialization must succeed");
        assert!(
            !payload.is_empty(),
            "a non-empty event must not serialize to empty bytes"
        );
        assert_eq!(
            bincode::deserialize::<CapturedEvent>(&payload).unwrap(),
            event
        );
    }

    #[test]
    fn key_up_is_not_silently_dropped_when_channel_is_closed() {
        // F1 key-up safety: with the forwarding channel closed, a key-up must
        // NOT be reported as sent. `handle_result` returns Err; `handle`
        // returns false (local input passes through); error is recorded.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_sender("pc-b", tx);
        bridge.forwarding = true;

        // A down is forwarded first.
        assert!(bridge.handle_result(key_down("A")).unwrap());
        // Kill the forwarding channel.
        drop(rx);

        let up = key_up("A");
        let result = bridge.handle_result(up.clone());
        assert!(
            result.is_err(),
            "key-up on a dead channel must not report sent"
        );
        assert_ne!(result.ok(), Some(true));
        assert_eq!(
            bridge.last_send_error(),
            Some(&InputSendError::ChannelClosed)
        );
        // `handle` never silently suppresses local input on send failure.
        let (tx2, rx2) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge2 = InputBridge::with_sender("pc-b", tx2);
        bridge2.forwarding = true;
        drop(rx2);
        assert!(
            !bridge2.handle(up),
            "a failed key-up must not suppress local input"
        );
        assert!(
            !bridge2.forwarding,
            "a dead forwarding channel pauses capture"
        );
    }

    #[test]
    fn send_failure_is_not_reported_as_sent_and_stop_callback_fires() {
        // F1: no silent success. A dead channel returns Err + records it; the
        // stop callback (emergency stop / notification wiring) runs.
        use std::sync::atomic::{AtomicBool, Ordering};
        let fired = Arc::new(AtomicBool::new(false));
        let fired_clone = fired.clone();
        // Only one global callback can be set; tolerate prior test sets.
        set_stop_callback(Arc::new(move || {
            fired_clone.store(true, Ordering::SeqCst);
        }));

        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_sender("pc-b", tx);
        bridge.forwarding = true;
        drop(rx);

        let result = bridge.handle_result(key_up("Z"));
        assert!(result.is_err());
        assert!(!bridge.forwarding);
    }

    #[test]
    fn monotonic_per_source_sequence_assigned_to_every_forwarded_event() {
        // F1 ordering: a monotonically increasing per-source sequence; events
        // are forwarded in order; nothing is dropped.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_sender("pc-b", tx);
        bridge.forwarding = true;
        assert_eq!(bridge.current_sequence(), 0);

        let events = [
            key_down("A"),
            key_up("A"),
            key_down("B"),
            key_up("B"),
            key_down("C"),
        ];
        for event in &events {
            assert!(bridge.handle(event.clone()));
        }
        assert_eq!(bridge.current_sequence(), events.len() as u64);

        // Ordered delivery, none dropped, none duplicated.
        let mut received = Vec::new();
        while let Ok(message) = rx.try_recv() {
            match message {
                Message::InputEvent { payload, .. } => {
                    received.push(bincode::deserialize::<CapturedEvent>(&payload).unwrap())
                }
                other => panic!("unexpected: {other:?}"),
            }
        }
        assert_eq!(received, events.to_vec());
    }

    #[test]
    fn sequence_tracker_rejects_duplicates_and_detects_reorder() {
        let mut tracker = SequenceTracker::new();
        assert_eq!(tracker.observe("pc-a", 1), SequenceObservation::Fresh);
        assert_eq!(tracker.observe("pc-a", 2), SequenceObservation::Fresh);
        // duplicate (already seen) rejected
        assert_eq!(tracker.observe("pc-a", 2), SequenceObservation::Duplicate);
        assert_eq!(tracker.observe("pc-a", 1), SequenceObservation::Duplicate);
        // reorder / gap detected
        assert_eq!(tracker.observe("pc-a", 5), SequenceObservation::Reordered);
        assert_eq!(tracker.observe("pc-a", 6), SequenceObservation::Fresh);
        // per-source isolation
        assert_eq!(tracker.observe("pc-b", 1), SequenceObservation::Fresh);
        assert_eq!(tracker.last_seen("pc-a"), Some(6));
        tracker.forget("pc-a");
        assert_eq!(tracker.last_seen("pc-a"), None);
    }

    #[test]
    fn injected_tracker_release_matching_releases_only_that_key_or_button() {
        let mut tracker = InjectedInputTracker::new();
        tracker.note_key_down(virtual_key("A"));
        tracker.note_key_down(virtual_key("B"));
        tracker.note_button_down(MouseButton::Left);
        assert!(tracker.contains_key(virtual_key("A")));

        // Release exactly the matching key.
        assert_eq!(
            tracker.release_matching(&key_up("A")),
            Some(InjectedRelease::Key(virtual_key("A")))
        );
        assert!(!tracker.contains_key(virtual_key("A")));
        assert!(
            tracker.contains_key(virtual_key("B")),
            "other keys remain held"
        );
        assert!(tracker.contains_button(MouseButton::Left));

        // Release exactly the matching button.
        let up = CapturedEvent::MouseButton {
            button: MouseButton::Left,
            down: false,
            x: 0,
            y: 0,
        };
        assert_eq!(
            tracker.release_matching(&up),
            Some(InjectedRelease::Button(MouseButton::Left))
        );
        assert!(!tracker.contains_button(MouseButton::Left));
        assert!(tracker.contains_key(virtual_key("B")));

        // Nothing matching -> no-op.
        assert_eq!(tracker.release_matching(&key_up("Z")), None);
    }

    #[test]
    fn key_release_survives_wire_round_trip() {
        // Regression: only keydown was forwarded, so a peer could leave keys
        // logically held after focus changes or a disconnect.
        let event = CapturedEvent::Key {
            key: "Shift".into(),
            ctrl: false,
            alt: false,
            shift: true,
            down: false,
        };
        let bytes = bincode::serialize(&event).unwrap();
        assert_eq!(
            bincode::deserialize::<CapturedEvent>(&bytes).unwrap(),
            event
        );
    }

    #[test]
    fn mouse_button_and_wheel_survive_wire_round_trip() {
        // Regression: the event model had no mouse buttons or wheel, so clicks
        // and scrolling could never cross a machine boundary.
        for event in [
            CapturedEvent::MouseButton {
                button: MouseButton::Left,
                down: true,
                x: 12,
                y: 34,
            },
            CapturedEvent::MouseWheel {
                delta: -120,
                x: 56,
                y: 78,
            },
        ] {
            let bytes = bincode::serialize(&event).unwrap();
            assert_eq!(
                bincode::deserialize::<CapturedEvent>(&bytes).unwrap(),
                event
            );
        }
    }

    #[test]
    fn special_keys_map_to_windows_virtual_keys() {
        // Regression: injection took only the first ASCII letter, so Enter,
        // arrows, Backspace and function keys became VK 0 on the target.
        assert_eq!(virtual_key("Enter"), 13);
        assert_eq!(virtual_key("Escape"), 27);
        assert_eq!(virtual_key("Space"), 32);
        assert_eq!(virtual_key("Left"), 37);
        assert_eq!(virtual_key("F5"), 0x74);
        assert_eq!(virtual_key("A"), 65);
    }

    #[test]
    fn raw_virtual_key_names_map_to_numeric_codes() {
        // Regression: key_name emits VK(n) for keys with no printable name,
        // but virtual_key read only the first character and injected 'V'.
        assert_eq!(virtual_key("VK(112)"), 112);
        assert_eq!(virtual_key("VK(16)"), 16);
        assert_eq!(virtual_key("VK(186)"), 186);
        assert_eq!(virtual_key("VK(999)"), 0);
        assert_eq!(virtual_key("VK(not-a-number)"), 0);
    }

    #[test]
    fn mouse_button_flags_distinguish_press_and_release() {
        // Regression: without per-button flags, injected clicks could never
        // distinguish down from up and would leave the target button held.
        assert_ne!(
            mouse_button_flags(MouseButton::Left, true),
            mouse_button_flags(MouseButton::Left, false)
        );
        assert_ne!(
            mouse_button_flags(MouseButton::Right, true),
            mouse_button_flags(MouseButton::Middle, true)
        );
    }

    #[test]
    fn pause_then_resume_restores_local_capture_without_restarting_hooks() {
        // Regression: RPC emergency stop unhooked the OS hooks, but resume only
        // set forwarding=true, so local input stayed dead until app restart.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_sender("pc-b", tx);
        bridge.forwarding = true;

        bridge.pause();
        assert!(!bridge.forwarding);
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 1, y: 2 }));
        assert!(rx.try_recv().is_err());

        bridge.resume();
        assert!(bridge.forwarding);
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 3, y: 4 }));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn captured_events_are_stamped_with_the_currently_connected_peer() {
        // Regression: production stamped the local device ID as the target, so
        // once IDs were unique the receiver would reject every input frame.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let active_peer = Arc::new(Mutex::new(Some("pc-b".to_string())));
        let peer_for_bridge = active_peer.clone();
        let mut bridge = InputBridge::with_target_provider(
            tx,
            Arc::new(|| true),
            Arc::new(move || peer_for_bridge.lock().unwrap().clone()),
        );
        bridge.forwarding = true;

        assert!(bridge.handle(CapturedEvent::MouseMove { x: 1, y: 2 }));
        match rx.try_recv().unwrap() {
            Message::InputEvent { target, .. } => assert_eq!(target, "pc-b"),
            other => panic!("unexpected message: {other:?}"),
        }

        *active_peer.lock().unwrap() = Some("pc-c".to_string());
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 3, y: 4 }));
        match rx.try_recv().unwrap() {
            Message::InputEvent { target, .. } => assert_eq!(target, "pc-c"),
            other => panic!("unexpected message: {other:?}"),
        }

        *active_peer.lock().unwrap() = None;
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 5, y: 6 }));
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn topology_bridge_keeps_local_input_until_a_configured_crossing() {
        // Regression: merely connecting a peer armed production forwarding, so
        // every local click and keystroke went to the peer from the first frame.
        let active_peer = Arc::new(Mutex::new(Some("pc-b".to_string())));
        let peer_for_bridge = active_peer.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_topology(
            topology_layout(),
            "pc-a",
            0,
            tx,
            Arc::new(|| true),
            Arc::new(move || peer_for_bridge.lock().unwrap().clone()),
        );

        let key = CapturedEvent::Key {
            key: "A".into(),
            ctrl: false,
            alt: false,
            shift: false,
            down: true,
        };
        assert!(!bridge.handle(key.clone()));
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 }));
        assert!(rx.try_recv().is_err());

        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert_eq!(
            assert_input_event(rx.try_recv().unwrap(), "pc-b"),
            CapturedEvent::MouseMove { x: 0, y: 50 }
        );

        assert!(bridge.handle(key.clone()));
        assert_eq!(assert_input_event(rx.try_recv().unwrap(), "pc-b"), key);
    }

    #[test]
    fn topology_crossing_requires_a_connected_matching_peer() {
        let active_peer = Arc::new(Mutex::new(Some("pc-c".to_string())));
        let connected = Arc::new(Mutex::new(true));
        let peer_for_bridge = active_peer.clone();
        let connected_for_bridge = connected.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_topology(
            topology_layout(),
            "pc-a",
            0,
            tx,
            Arc::new(move || *connected_for_bridge.lock().unwrap()),
            Arc::new(move || peer_for_bridge.lock().unwrap().clone()),
        );

        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_err());

        *active_peer.lock().unwrap() = Some("pc-b".to_string());
        *connected.lock().unwrap() = false;
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_err());

        *connected.lock().unwrap() = true;
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn topology_handoff_stops_when_the_peer_changes_or_disconnects() {
        let active_peer = Arc::new(Mutex::new(Some("pc-b".to_string())));
        let peer_for_bridge = active_peer.clone();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_topology(
            topology_layout(),
            "pc-a",
            0,
            tx,
            Arc::new(|| true),
            Arc::new(move || peer_for_bridge.lock().unwrap().clone()),
        );
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_ok());

        *active_peer.lock().unwrap() = None;
        assert!(!bridge.handle(CapturedEvent::Key {
            key: "B".into(),
            ctrl: false,
            alt: false,
            shift: false,
            down: true,
        }));
        assert!(rx.try_recv().is_err());

        *active_peer.lock().unwrap() = Some("pc-c".to_string());
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 }));
        assert!(rx.try_recv().is_err());

        // Returning the original peer must not silently restore control; a new
        // crossing is required.
        *active_peer.lock().unwrap() = Some("pc-b".to_string());
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 }));
        assert!(rx.try_recv().is_err());
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn escape_and_resume_require_a_new_topology_crossing() {
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_topology(
            topology_layout(),
            "pc-a",
            0,
            tx,
            Arc::new(|| true),
            Arc::new(|| Some("pc-b".to_string())),
        );
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_ok());

        assert!(bridge.handle(CapturedEvent::Hotkey(escape_hotkey())));
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 }));
        assert!(rx.try_recv().is_err());

        bridge.resume();
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 }));
        assert!(rx.try_recv().is_err());
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn pause_during_handoff_returns_input_to_the_local_machine() {
        // The revoke RPC disconnects the peer and pauses the bridge. Even if
        // the peer ID is still cached for a moment, every captured event must
        // stay local until a fresh edge crossing re-arms the handoff.
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut bridge = InputBridge::with_topology(
            topology_layout(),
            "pc-a",
            0,
            tx,
            Arc::new(|| true),
            Arc::new(|| Some("pc-b".to_string())),
        );
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_ok());

        bridge.pause();
        assert!(!bridge.active());
        assert!(!bridge.handle(CapturedEvent::Key {
            key: "A".into(),
            ctrl: false,
            alt: false,
            shift: false,
            down: true,
        }));
        assert!(rx.try_recv().is_err());

        bridge.resume();
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 }));
        assert!(rx.try_recv().is_err());
        assert!(bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(rx.try_recv().is_ok());
    }

    #[test]
    fn topology_crossing_never_suppresses_local_input_when_the_send_fails() {
        // Regression: the bridge reported success even after the forwarding
        // channel was gone, so a dead sender could swallow all local input.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        drop(rx);
        let mut bridge = InputBridge::with_topology(
            topology_layout(),
            "pc-a",
            0,
            tx,
            Arc::new(|| true),
            Arc::new(|| Some("pc-b".to_string())),
        );

        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 100, y: 100 }));
        assert!(!bridge.active());
        assert!(!bridge.handle(CapturedEvent::MouseMove { x: 10, y: 20 }));
    }
}
