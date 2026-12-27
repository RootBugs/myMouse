use mymouse_protocol::{
    decode as proto_decode, encode as proto_encode, ClipboardPayload, FileChunk, FileOffer,
    Message, ProtocolError,
};

/// FFI-friendly protocol error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeProtocolError {
    TooShort,
    VersionMismatch,
    TooLarge,
    InvalidPayload,
}

impl From<ProtocolError> for BridgeProtocolError {
    fn from(value: ProtocolError) -> Self {
        match value {
            ProtocolError::TooShort => Self::TooShort,
            ProtocolError::VersionMismatch => Self::VersionMismatch,
            ProtocolError::TooLarge => Self::TooLarge,
            ProtocolError::InvalidPayload => Self::InvalidPayload,
        }
    }
}

/// FFI-friendly message envelope. The Android UI uses this instead of
/// binding directly to the Rust enum's serde/bincode representation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BridgeMessage {
    Hello {
        version: u16,
        device_id: String,
        name: String,
    },
    PairCode {
        code: String,
    },
    PairApprove,
    PairReject,
    InputEvent {
        target: String,
        payload: Vec<u8>,
        /// P2-16: mirror of `Message::InputEvent.seq` (per-connection
        /// anti-replay sequence, protocol v3).
        seq: u64,
    },
    Status {
        connected: bool,
        devices: Vec<String>,
    },
    Error {
        message: String,
    },

    // Phase 2 messages, exposed to the Android app through the same bridge.
    ClipboardUpdate(ClipboardPayload),
    FileTransferOffer(FileOffer),
    FileTransferAccept {
        transfer_id: String,
    },
    FileTransferReject {
        transfer_id: String,
        reason: Option<String>,
    },
    FileTransferChunk(FileChunk),
    FileTransferComplete {
        transfer_id: String,
    },
    FileTransferCancel {
        transfer_id: String,
        reason: Option<String>,
    },
}

impl From<Message> for BridgeMessage {
    fn from(value: Message) -> Self {
        match value {
            Message::Hello {
                version,
                device_id,
                name,
            } => Self::Hello {
                version,
                device_id,
                name,
            },
            Message::PairCode { code } => Self::PairCode { code },
            Message::PairApprove => Self::PairApprove,
            Message::PairReject => Self::PairReject,
            Message::InputEvent {
                target,
                payload,
                seq,
            } => Self::InputEvent {
                target,
                payload,
                seq,
            },
            Message::Status { connected, devices } => Self::Status { connected, devices },
            Message::Error { message } => Self::Error { message },
            Message::ClipboardUpdate(payload) => Self::ClipboardUpdate(payload),
            Message::FileTransferOffer(offer) => Self::FileTransferOffer(offer),
            Message::FileTransferAccept { transfer_id } => Self::FileTransferAccept { transfer_id },
            Message::FileTransferReject {
                transfer_id,
                reason,
            } => Self::FileTransferReject {
                transfer_id,
                reason,
            },
            Message::FileTransferChunk(chunk) => Self::FileTransferChunk(chunk),
            Message::FileTransferComplete { transfer_id } => {
                Self::FileTransferComplete { transfer_id }
            }
            Message::FileTransferCancel {
                transfer_id,
                reason,
            } => Self::FileTransferCancel {
                transfer_id,
                reason,
            },
        }
    }
}

impl From<BridgeMessage> for Message {
    fn from(value: BridgeMessage) -> Self {
        match value {
            BridgeMessage::Hello {
                version,
                device_id,
                name,
            } => Self::Hello {
                version,
                device_id,
                name,
            },
            BridgeMessage::PairCode { code } => Self::PairCode { code },
            BridgeMessage::PairApprove => Self::PairApprove,
            BridgeMessage::PairReject => Self::PairReject,
            BridgeMessage::InputEvent {
                target,
                payload,
                seq,
            } => Self::InputEvent {
                target,
                payload,
                seq,
            },
            BridgeMessage::Status { connected, devices } => Self::Status { connected, devices },
            BridgeMessage::Error { message } => Self::Error { message },
            BridgeMessage::ClipboardUpdate(payload) => Self::ClipboardUpdate(payload),
            BridgeMessage::FileTransferOffer(offer) => Self::FileTransferOffer(offer),
            BridgeMessage::FileTransferAccept { transfer_id } => {
                Self::FileTransferAccept { transfer_id }
            }
            BridgeMessage::FileTransferReject {
                transfer_id,
                reason,
            } => Self::FileTransferReject {
                transfer_id,
                reason,
            },
            BridgeMessage::FileTransferChunk(chunk) => Self::FileTransferChunk(chunk),
            BridgeMessage::FileTransferComplete { transfer_id } => {
                Self::FileTransferComplete { transfer_id }
            }
            BridgeMessage::FileTransferCancel {
                transfer_id,
                reason,
            } => Self::FileTransferCancel {
                transfer_id,
                reason,
            },
        }
    }
}

pub fn encode_message(message: BridgeMessage) -> Vec<u8> {
    proto_encode(&Message::from(message))
}

pub fn decode_message(bytes: Vec<u8>) -> Result<BridgeMessage, BridgeProtocolError> {
    proto_decode(&bytes)
        .map(BridgeMessage::from)
        .map_err(BridgeProtocolError::from)
}

pub fn protocol_version() -> u16 {
    mymouse_protocol::PROTOCOL_VERSION
}

// ----------------------------------------------------------------------
// C3: Android input wire contract = backend `CapturedEvent`, byte-exact.
//
// Source of truth (read, not changed): backend/src/input.rs `CapturedEvent`
// and `MouseButton`, consumed by backend/src/network.rs `decode_captured_event`
// (bincode 1.3 `with_fixint_encoding`, little-endian, byte-budgeted) and gated
// by `can_inject` (`target == local_device_id`, `caps.input`, no `Hotkey`).
//
// Encoding (bincode 1.3 fixint LE, matching mymouse_protocol's `encode` body):
//   enum variant -> u32 LE; `String` -> u64 LE length + UTF-8; `bool` -> u8;
//   struct fields in declaration order; unit-variant `MouseButton` -> u32 LE.
//   `Message::InputEvent { target, payload, seq }` carries this payload
//   verbatim; `target` MUST equal the receiving backend's local device id;
//   `seq` (protocol v3) is the per-connection anti-replay sequence.
// `CapturedEvent::Hotkey` (variant 1) is intentionally absent: backend rejects
// inbound hotkeys, so Android must never emit or accept it.
// ----------------------------------------------------------------------

/// u32 LE variant index of `CapturedEvent::Key`.
pub const CAPTURED_EVENT_KEY_VARIANT: u32 = 0;
/// u32 LE variant index of `CapturedEvent::MouseMove`.
pub const CAPTURED_EVENT_MOUSE_MOVE_VARIANT: u32 = 2;
/// u32 LE variant index of `CapturedEvent::MouseButton`.
pub const CAPTURED_EVENT_MOUSE_BUTTON_VARIANT: u32 = 3;
/// u32 LE variant index of `CapturedEvent::MouseWheel`.
pub const CAPTURED_EVENT_MOUSE_WHEEL_VARIANT: u32 = 4;

/// Mirror of backend `MouseButton` (unit variants; bincode u32 LE discriminant).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    X1,
    X2,
}

impl MouseButton {
    /// Bincode discriminant, in backend declaration order.
    pub fn code(self) -> u32 {
        match self {
            MouseButton::Left => 0,
            MouseButton::Right => 1,
            MouseButton::Middle => 2,
            MouseButton::X1 => 3,
            MouseButton::X2 => 4,
        }
    }
}

/// Mirror of backend `CapturedEvent` restricted to peer-injectable variants.
/// `Hotkey` is omitted on purpose (backend rejects it from a peer).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CapturedEvent {
    Key {
        key: String,
        ctrl: bool,
        alt: bool,
        shift: bool,
        down: bool,
    },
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

/// Encode `event` to the exact bytes backend `decode_captured_event` accepts.
pub fn encode_captured_event(event: &CapturedEvent) -> Vec<u8> {
    let mut out = Vec::new();
    match event {
        CapturedEvent::Key {
            key,
            ctrl,
            alt,
            shift,
            down,
        } => {
            push_u32(&mut out, CAPTURED_EVENT_KEY_VARIANT);
            push_string(&mut out, key);
            push_bool(&mut out, *ctrl);
            push_bool(&mut out, *alt);
            push_bool(&mut out, *shift);
            push_bool(&mut out, *down);
        }
        CapturedEvent::MouseMove { x, y } => {
            push_u32(&mut out, CAPTURED_EVENT_MOUSE_MOVE_VARIANT);
            push_i32(&mut out, *x);
            push_i32(&mut out, *y);
        }
        CapturedEvent::MouseButton { button, down, x, y } => {
            push_u32(&mut out, CAPTURED_EVENT_MOUSE_BUTTON_VARIANT);
            push_u32(&mut out, button.code());
            push_bool(&mut out, *down);
            push_i32(&mut out, *x);
            push_i32(&mut out, *y);
        }
        CapturedEvent::MouseWheel { delta, x, y } => {
            push_u32(&mut out, CAPTURED_EVENT_MOUSE_WHEEL_VARIANT);
            push_i32(&mut out, *delta);
            push_i32(&mut out, *x);
            push_i32(&mut out, *y);
        }
    }
    out
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_i32(out: &mut Vec<u8>, value: i32) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_bool(out: &mut Vec<u8>, value: bool) {
    out.push(if value { 1 } else { 0 });
}

fn push_string(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u64).to_le_bytes());
    out.extend_from_slice(value.as_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use mymouse_protocol::ClipboardKind;

    #[test]
    fn phase_two_messages_round_trip_through_bridge() {
        let clipboard = BridgeMessage::ClipboardUpdate(ClipboardPayload {
            device_id: "pc-a".into(),
            kind: ClipboardKind::Text,
            text: Some("hello".into()),
            data_base64: None,
            mime: None,
            timestamp_ms: 1,
            seq: 2,
        });
        let decoded = decode_message(encode_message(clipboard.clone())).unwrap();
        assert_eq!(decoded, clipboard);

        let chunk = BridgeMessage::FileTransferChunk(FileChunk {
            transfer_id: "t1".into(),
            offset: 0,
            data: vec![1, 2, 3],
            last: true,
        });
        let decoded = decode_message(encode_message(chunk.clone())).unwrap();
        assert_eq!(decoded, chunk);
    }

    // ------------------------------------------------------------------
    // C3: Android input wire contract is backend-exact bincode CapturedEvent.
    //
    // Source of truth (read, not changed): backend/src/input.rs
    //   pub enum CapturedEvent {
    //       Key { key: String, ctrl: bool, alt: bool, shift: bool, down: bool }, // variant 0
    //       Hotkey(&'static str),                                               // variant 1 (inbound rejected)
    //       MouseMove { x: i32, y: i32 },                                       // variant 2
    //       MouseButton { button: MouseButton, down: bool, x: i32, y: i32 },    // variant 3
    //       MouseWheel { delta: i32, x: i32, y: i32 },                          // variant 4
    //   }
    //   pub enum MouseButton { Left, Right, Middle, X1, X2 }                    // unit variants 0..=4
    // backend/src/network.rs decodes `Message::InputEvent { payload }` with
    //   bincode 1.3 fixint LE + with_limit and only injects when `target == local_device_id`.
    // Android previously emitted a 20-byte "MINP/1" payload; it must instead emit
    // exactly these bytes. The golden vectors below are byte-for-byte contract.
    // ------------------------------------------------------------------

    #[test]
    fn captured_event_mouse_move_golden_vector() {
        let event = CapturedEvent::MouseMove { x: 100, y: -50 };
        let expected = vec![
            0x02, 0x00, 0x00, 0x00, // u32 LE variant MouseMove = 2
            0x64, 0x00, 0x00, 0x00, // x i32 LE = 100
            0xce, 0xff, 0xff, 0xff, // y i32 LE = -50
        ];
        assert_eq!(encode_captured_event(&event), expected);
    }

    #[test]
    fn captured_event_mouse_button_golden_vector() {
        let event = CapturedEvent::MouseButton {
            button: MouseButton::Left,
            down: true,
            x: 1,
            y: 2,
        };
        let expected = vec![
            0x03, 0x00, 0x00, 0x00, // u32 LE variant MouseButton = 3
            0x00, 0x00, 0x00, 0x00, // u32 LE MouseButton::Left = 0
            0x01, // bool down = true
            0x01, 0x00, 0x00, 0x00, // x i32 LE = 1
            0x02, 0x00, 0x00, 0x00, // y i32 LE = 2
        ];
        assert_eq!(encode_captured_event(&event), expected);
    }

    #[test]
    fn captured_event_mouse_button_right_release_golden_vector() {
        let event = CapturedEvent::MouseButton {
            button: MouseButton::Right,
            down: false,
            x: -1,
            y: 0,
        };
        let expected = vec![
            0x03, 0x00, 0x00, 0x00, // u32 LE variant MouseButton = 3
            0x01, 0x00, 0x00, 0x00, // u32 LE MouseButton::Right = 1
            0x00, // bool down = false
            0xff, 0xff, 0xff, 0xff, // x i32 LE = -1
            0x00, 0x00, 0x00, 0x00, // y i32 LE = 0
        ];
        assert_eq!(encode_captured_event(&event), expected);
    }

    #[test]
    fn captured_event_mouse_wheel_golden_vector() {
        let event = CapturedEvent::MouseWheel {
            delta: -1,
            x: 10,
            y: 20,
        };
        let expected = vec![
            0x04, 0x00, 0x00, 0x00, // u32 LE variant MouseWheel = 4
            0xff, 0xff, 0xff, 0xff, // delta i32 LE = -1
            0x0a, 0x00, 0x00, 0x00, // x i32 LE = 10
            0x14, 0x00, 0x00, 0x00, // y i32 LE = 20
        ];
        assert_eq!(encode_captured_event(&event), expected);
    }

    #[test]
    fn captured_event_key_golden_vector() {
        let event = CapturedEvent::Key {
            key: "a".into(),
            ctrl: false,
            alt: false,
            shift: true,
            down: true,
        };
        let expected = vec![
            0x00, 0x00, 0x00, 0x00, // u32 LE variant Key = 0
            0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, // String length u64 LE = 1
            0x61, // UTF-8 'a'
            0x00, // bool ctrl = false
            0x00, // bool alt = false
            0x01, // bool shift = true
            0x01, // bool down = true
        ];
        assert_eq!(encode_captured_event(&event), expected);
    }

    #[test]
    fn android_input_event_frame_is_byte_exact_and_targeted_at_local_id() {
        use mymouse_protocol::{decode, encode, Message, PROTOCOL_HEADER_LEN};

        // Exactly what Android (Kotlin WireProtocol mirror) emits: u16 LE version 3,
        // u32 LE Message::InputEvent (4), String target (local backend device id),
        // u64 LE payload length, the backend-exact CapturedEvent payload, then the
        // u64 LE anti-replay sequence (P2-16).
        let local_id = "local-pc";
        let payload = encode_captured_event(&CapturedEvent::MouseMove { x: 100, y: -50 });
        let message = Message::InputEvent {
            target: local_id.into(),
            payload: payload.clone(),
            seq: 7,
        };
        let frame = encode(&message);

        // The payload embedded in the frame is the backend CapturedEvent bytes...
        let payload_len_at = PROTOCOL_HEADER_LEN + 4 + 8 + local_id.len();
        assert_eq!(
            u64::from_le_bytes(
                frame[payload_len_at..payload_len_at + 8]
                    .try_into()
                    .unwrap()
            ),
            payload.len() as u64
        );
        assert_eq!(
            &frame[payload_len_at + 8..payload_len_at + 8 + payload.len()],
            &payload[..]
        );

        // ...followed by the u64 LE anti-replay sequence.
        let seq_at = payload_len_at + 8 + payload.len();
        assert_eq!(
            u64::from_le_bytes(frame[seq_at..seq_at + 8].try_into().unwrap()),
            7,
            "the wire sequence must follow the payload verbatim"
        );

        // ...and `target` is the local device id, which backend `can_inject` requires.
        let mut cursor = std::io::Cursor::new(&frame[PROTOCOL_HEADER_LEN + 4..]);
        let mut target_len = [0u8; 8];
        std::io::Read::read_exact(&mut cursor, &mut target_len).unwrap();
        let mut target = vec![0u8; u64::from_le_bytes(target_len) as usize];
        std::io::Read::read_exact(&mut cursor, &mut target).unwrap();
        assert_eq!(String::from_utf8(target).unwrap(), local_id);

        // And the whole frame decodes back to the identical message (no trailing bytes).
        assert_eq!(decode(&frame).unwrap(), message);
    }
}
