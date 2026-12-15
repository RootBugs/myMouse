use base64::Engine;
use mymouse_protocol::{ClipboardKind, ClipboardPayload, Message};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_CLIPBOARD_BYTES: usize = 512 * 1024;
/// Raw image bytes are capped well below the transport frame so base64 plus
/// device and MIME fields cannot overflow a single encoded frame.
const MAX_CLIPBOARD_IMAGE_BYTES: usize = 640 * 1024;
const MAX_PROTOCOL_FRAME_BYTES: usize = mymouse_protocol::MAX_ENCODED_FRAME_LEN;

/// Number of UTF-16 code units before the first NUL in `bytes`.
///
/// `None` means the buffer cannot be read safely: a partial code unit, no
/// terminator inside the allocated bytes, or text longer than `max_chars`.
pub(crate) fn utf16_prefix_len(bytes: &[u8], max_chars: usize) -> Option<usize> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let mut units = 0usize;
    for pair in bytes.chunks_exact(2) {
        let unit = u16::from_ne_bytes([pair[0], pair[1]]);
        if unit == 0 {
            return Some(units);
        }
        units += 1;
        if units > max_chars {
            return None;
        }
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ClipboardMode {
    Global,
    CursorScoped,
}

impl Default for ClipboardMode {
    fn default() -> Self {
        Self::Global
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ClipboardSettings {
    pub enabled: bool,
    pub mode: ClipboardMode,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            mode: ClipboardMode::Global,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardSnapshot {
    pub kind: ClipboardKind,
    pub text: Option<String>,
    pub data_base64: Option<String>,
    pub mime: Option<String>,
}

pub struct ClipboardManager {
    device_id: String,
    settings: ClipboardSettings,
    last_timestamp_ms: AtomicU64,
    last_seq: AtomicU64,
    local_seq: AtomicU64,
    last_fingerprint: std::sync::Mutex<Option<String>>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn fingerprint(snapshot: &ClipboardSnapshot) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(format!("{:?}|", snapshot.kind).as_bytes());
    if let Some(text) = &snapshot.text {
        hasher.update(text.as_bytes());
    }
    if let Some(data) = &snapshot.data_base64 {
        hasher.update(data.as_bytes());
    }
    if let Some(mime) = &snapshot.mime {
        hasher.update(mime.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn clipboard_payload_allowed(payload: &ClipboardPayload) -> bool {
    if payload
        .text
        .as_ref()
        .is_some_and(|text| text.len() > MAX_CLIPBOARD_BYTES)
    {
        return false;
    }
    if let Some(data) = &payload.data_base64 {
        if data.len() > MAX_CLIPBOARD_BYTES * 2 {
            return false;
        }
        let Some(bytes) = ClipboardManager::decode_image(data) else {
            return false;
        };
        if bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
            return false;
        }
    }
    let frame = Message::ClipboardUpdate(payload.clone());
    mymouse_protocol::encode(&frame).len() <= MAX_PROTOCOL_FRAME_BYTES
}

impl ClipboardManager {
    pub fn new(device_id: impl Into<String>, settings: ClipboardSettings) -> Self {
        Self {
            device_id: device_id.into(),
            settings,
            last_timestamp_ms: AtomicU64::new(0),
            last_seq: AtomicU64::new(0),
            local_seq: AtomicU64::new(0),
            last_fingerprint: std::sync::Mutex::new(None),
        }
    }

    pub fn settings(&self) -> &ClipboardSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: ClipboardSettings) {
        self.settings = settings;
    }

    pub fn build_update(&self, snapshot: ClipboardSnapshot) -> Option<Message> {
        if !self.settings.enabled {
            return None;
        }
        let fp = fingerprint(&snapshot);
        let ClipboardSnapshot {
            kind,
            text,
            data_base64,
            mime,
        } = snapshot;
        let seq = self.local_seq.fetch_add(1, Ordering::SeqCst) + 1;
        let timestamp_ms = now_ms();
        let payload = ClipboardPayload {
            device_id: self.device_id.clone(),
            kind,
            text,
            data_base64,
            mime,
            timestamp_ms,
            seq,
        };
        // Validate before recording the fingerprint, so an oversized update
        // cannot poison deduplication for a later valid update.
        if !clipboard_payload_allowed(&payload) {
            return None;
        }
        {
            let mut last = self.last_fingerprint.lock().unwrap();
            if last.as_deref() == Some(&fp) {
                return None;
            }
            *last = Some(fp);
        }
        self.last_timestamp_ms.store(timestamp_ms, Ordering::SeqCst);
        self.last_seq.store(seq, Ordering::SeqCst);

        Some(Message::ClipboardUpdate(payload))
    }

    /// Apply a remote clipboard update if it wins last-write-wins arbitration.
    /// Returns a snapshot to write to the OS clipboard when accepted.
    pub fn accept_remote(
        &self,
        payload: &ClipboardPayload,
        source_device_id: &str,
    ) -> Option<ClipboardSnapshot> {
        if !self.settings.enabled {
            return None;
        }
        // The frame authenticated `source_device_id`; the payload's own ID is
        // untrusted and must agree before any clipboard state is changed.
        if source_device_id == self.device_id || payload.device_id != source_device_id {
            return None;
        }
        // Inbound data must obey the same policy as outbound data. A peer
        // also must not pin arbitration forever with a far-future timestamp.
        if !clipboard_payload_allowed(payload) {
            return None;
        }
        if payload.timestamp_ms > now_ms().saturating_add(300_000) {
            return None;
        }

        let incoming_ts = payload.timestamp_ms;
        let incoming_seq = payload.seq;
        let current_ts = self.last_timestamp_ms.load(Ordering::SeqCst);
        let current_seq = self.last_seq.load(Ordering::SeqCst);
        let wins = incoming_ts > current_ts
            || (incoming_ts == current_ts && incoming_seq > current_seq)
            || (incoming_ts == current_ts
                && incoming_seq == current_seq
                && source_device_id > self.device_id.as_str());
        if !wins {
            return None;
        }

        let snapshot = ClipboardSnapshot {
            kind: payload.kind.clone(),
            text: payload.text.clone(),
            data_base64: payload.data_base64.clone(),
            mime: payload.mime.clone(),
        };
        let fp = fingerprint(&snapshot);
        {
            let mut last = self.last_fingerprint.lock().unwrap();
            *last = Some(fp);
        }
        self.last_timestamp_ms.store(incoming_ts, Ordering::SeqCst);
        self.last_seq.store(incoming_seq, Ordering::SeqCst);
        Some(snapshot)
    }

    /// Encode image bytes for protocol transport.
    pub fn encode_image(bytes: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    pub fn decode_image(data_base64: &str) -> Option<Vec<u8>> {
        base64::engine::general_purpose::STANDARD
            .decode(data_base64)
            .ok()
    }
}

#[cfg(windows)]
pub mod os {
    use super::ClipboardSnapshot;
    use base64::Engine;
    use mymouse_protocol::ClipboardKind;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::Foundation::{HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable,
        OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
    };

    const CF_UNICODETEXT: u32 = 13;
    const CF_DIB: u32 = 8;

    fn wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    /// Read one CF_UNICODETEXT buffer. The scan is bounded by `GlobalSize` and
    /// the shared clipboard byte policy, so a clipboard owner that omits the
    /// terminator cannot make us read beyond its allocation.
    fn read_unicode_text(hglobal: HGLOBAL) -> Option<ClipboardSnapshot> {
        // SAFETY: `hglobal` comes from a successful `GetClipboardData` while
        // the clipboard is open (caller holds it open). `GlobalLock` is
        // null-checked before use; the slice length is `GlobalSize(hglobal)`
        // (the allocation size, not attacker-declared content length) and is
        // additionally capped by `MAX_CLIPBOARD_BYTES`, so a clipboard owner
        // that omits the NUL terminator cannot make us read past the
        // allocation. `GlobalUnlock` runs on every path that locked.
        unsafe {
            let ptr = GlobalLock(hglobal) as *const u8;
            if ptr.is_null() {
                return None;
            }
            let size = GlobalSize(hglobal);
            if size == 0 || size % 2 != 0 || size > super::MAX_CLIPBOARD_BYTES {
                let _ = GlobalUnlock(hglobal);
                return None;
            }
            let bytes = std::slice::from_raw_parts(ptr, size);
            let Some(units) = super::utf16_prefix_len(bytes, super::MAX_CLIPBOARD_BYTES / 2) else {
                let _ = GlobalUnlock(hglobal);
                return None;
            };
            let text =
                String::from_utf16_lossy(std::slice::from_raw_parts(ptr as *const u16, units));
            let _ = GlobalUnlock(hglobal);
            Some(ClipboardSnapshot {
                kind: ClipboardKind::Text,
                text: Some(text),
                data_base64: None,
                mime: Some("text/plain".into()),
            })
        }
    }

    pub fn read() -> Option<ClipboardSnapshot> {
        // SAFETY: Win32 clipboard protocol — `OpenClipboard` must be paired
        // with `CloseClipboard`, which runs on every path below (early returns
        // happen only before the open or through the closure's tail). Handles
        // from `GetClipboardData` stay valid while we hold the clipboard open.
        // The PNG path null-checks `GlobalLock` and bounds the slice by
        // `GlobalSize` before `from_raw_parts`, copies to an owned `Vec`, and
        // unlocks before encoding.
        unsafe {
            if OpenClipboard(None).is_err() {
                return None;
            }
            let result = (|| {
                if IsClipboardFormatAvailable(CF_UNICODETEXT).is_ok() {
                    if let Ok(handle) = GetClipboardData(CF_UNICODETEXT) {
                        if let Some(snapshot) = read_unicode_text(HGLOBAL(handle.0)) {
                            return Some(snapshot);
                        }
                    }
                }
                // PNG format fallback
                let png_fmt = RegisterClipboardFormatW(windows::core::PCWSTR(wide("PNG").as_ptr()));
                if png_fmt != 0 && IsClipboardFormatAvailable(png_fmt).is_ok() {
                    if let Ok(handle) = GetClipboardData(png_fmt) {
                        let hglobal = HGLOBAL(handle.0);
                        let ptr = GlobalLock(hglobal) as *const u8;
                        let size = GlobalSize(hglobal);
                        if !ptr.is_null() && size > 0 && size < 1024 * 1024 {
                            let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                            let _ = GlobalUnlock(hglobal);
                            let data_base64 =
                                base64::engine::general_purpose::STANDARD.encode(bytes);
                            return Some(ClipboardSnapshot {
                                kind: ClipboardKind::Image,
                                text: None,
                                data_base64: Some(data_base64),
                                mime: Some("image/png".into()),
                            });
                        }
                    }
                }
                let _ = CF_DIB;
                None
            })();
            let _ = CloseClipboard();
            result
        }
    }

    pub fn write(snapshot: &ClipboardSnapshot) -> bool {
        // SAFETY: `OpenClipboard`/`EmptyClipboard`/`CloseClipboard` are paired
        // on all paths. Each branch `GlobalAlloc`s its own buffer, null-checks
        // `GlobalLock`, copies exactly `len` elements into space sized for
        // them (`wide.len()*2` bytes / `bytes.len()` bytes), and unlocks
        // before `SetClipboardData` — per Win32 the system takes ownership of
        // the handle only on success, and no pointer outlives the lock.
        unsafe {
            if OpenClipboard(None).is_err() {
                return false;
            }
            let ok = (|| {
                if EmptyClipboard().is_err() {
                    return false;
                }
                match snapshot.kind {
                    ClipboardKind::Text => {
                        let text = snapshot.text.as_deref().unwrap_or("");
                        let wide: Vec<u16> = OsStr::new(text)
                            .encode_wide()
                            .chain(std::iter::once(0))
                            .collect();
                        let bytes = wide.len() * 2;
                        let hmem = match GlobalAlloc(GMEM_MOVEABLE, bytes) {
                            Ok(h) => h,
                            Err(_) => return false,
                        };
                        let ptr = GlobalLock(hmem) as *mut u16;
                        if ptr.is_null() {
                            return false;
                        }
                        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
                        let _ = GlobalUnlock(hmem);
                        let handle = HANDLE(hmem.0);
                        SetClipboardData(CF_UNICODETEXT, Some(handle)).is_ok()
                    }
                    ClipboardKind::Image => {
                        let Some(data_b64) = &snapshot.data_base64 else {
                            return false;
                        };
                        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(data_b64)
                        else {
                            return false;
                        };
                        let png_fmt =
                            RegisterClipboardFormatW(windows::core::PCWSTR(wide("PNG").as_ptr()));
                        if png_fmt == 0 {
                            return false;
                        }
                        let hmem = match GlobalAlloc(GMEM_MOVEABLE, bytes.len()) {
                            Ok(h) => h,
                            Err(_) => return false,
                        };
                        let ptr = GlobalLock(hmem) as *mut u8;
                        if ptr.is_null() {
                            return false;
                        }
                        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
                        let _ = GlobalUnlock(hmem);
                        let handle = HANDLE(hmem.0);
                        SetClipboardData(png_fmt, Some(handle)).is_ok()
                    }
                }
            })();
            let _ = CloseClipboard();
            ok
        }
    }
}

#[cfg(not(windows))]
pub mod os {
    use super::ClipboardSnapshot;

    pub fn read() -> Option<ClipboardSnapshot> {
        None
    }

    pub fn write(_snapshot: &ClipboardSnapshot) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text_snapshot(text: &str) -> ClipboardSnapshot {
        ClipboardSnapshot {
            kind: ClipboardKind::Text,
            text: Some(text.to_string()),
            data_base64: None,
            mime: Some("text/plain".into()),
        }
    }

    #[test]
    fn build_update_emits_message_and_dedups() {
        let mgr = ClipboardManager::new("pc-a", ClipboardSettings::default());
        let msg = mgr
            .build_update(text_snapshot("hello"))
            .expect("first update");
        match msg {
            Message::ClipboardUpdate(payload) => {
                assert_eq!(payload.device_id, "pc-a");
                assert_eq!(payload.text.as_deref(), Some("hello"));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(
            mgr.build_update(text_snapshot("hello")).is_none(),
            "duplicate should be suppressed"
        );
    }

    #[test]
    fn last_write_wins_accepts_newer_remote() {
        let mgr = ClipboardManager::new("pc-a", ClipboardSettings::default());
        let _ = mgr.build_update(text_snapshot("old"));
        let remote = ClipboardPayload {
            device_id: "pc-b".into(),
            kind: ClipboardKind::Text,
            text: Some("new".into()),
            data_base64: None,
            mime: Some("text/plain".into()),
            timestamp_ms: now_ms() + 10_000,
            seq: 1,
        };
        let accepted = mgr
            .accept_remote(&remote, "pc-b")
            .expect("newer remote should win");
        assert_eq!(accepted.text.as_deref(), Some("new"));
    }

    #[test]
    fn ignores_older_remote() {
        let mgr = ClipboardManager::new("pc-a", ClipboardSettings::default());
        mgr.last_timestamp_ms
            .store(now_ms() + 10_000, Ordering::SeqCst);
        let remote = ClipboardPayload {
            device_id: "pc-b".into(),
            kind: ClipboardKind::Text,
            text: Some("old".into()),
            data_base64: None,
            mime: Some("text/plain".into()),
            timestamp_ms: 1,
            seq: 1,
        };
        assert!(mgr.accept_remote(&remote, "pc-b").is_none());
    }

    #[test]
    fn disabled_settings_block_updates() {
        let mgr = ClipboardManager::new(
            "pc-a",
            ClipboardSettings {
                enabled: false,
                mode: ClipboardMode::Global,
            },
        );
        assert!(mgr.build_update(text_snapshot("x")).is_none());
    }

    #[test]
    fn remote_clipboard_respects_size_limit() {
        let mgr = ClipboardManager::new("pc-a", ClipboardSettings::default());
        let remote = ClipboardPayload {
            device_id: "pc-b".into(),
            kind: ClipboardKind::Text,
            text: Some("x".repeat(MAX_CLIPBOARD_BYTES + 1)),
            data_base64: None,
            mime: None,
            timestamp_ms: u64::MAX,
            seq: 1,
        };
        assert!(mgr.accept_remote(&remote, "pc-b").is_none());
    }

    #[test]
    fn remote_clipboard_rejects_implausible_future_timestamp() {
        let mgr = ClipboardManager::new("pc-a", ClipboardSettings::default());
        let remote = ClipboardPayload {
            device_id: "pc-b".into(),
            kind: ClipboardKind::Text,
            text: Some("x".into()),
            data_base64: None,
            mime: None,
            timestamp_ms: now_ms() + 86_400_000,
            seq: 1,
        };
        assert!(mgr.accept_remote(&remote, "pc-b").is_none());
    }

    #[test]
    fn remote_clipboard_requires_authenticated_device_id() {
        let mgr = ClipboardManager::new("pc-a", ClipboardSettings::default());
        let remote = ClipboardPayload {
            device_id: "pc-c".into(),
            kind: ClipboardKind::Text,
            text: Some("spoofed".into()),
            data_base64: None,
            mime: Some("text/plain".into()),
            timestamp_ms: now_ms() + 10_000,
            seq: 1,
        };
        assert!(
            mgr.accept_remote(&remote, "pc-b").is_none(),
            "a self-asserted device ID must not override the authenticated peer"
        );
        assert!(
            mgr.accept_remote(&remote, "pc-c").is_some(),
            "the authenticated peer's own payload must still be accepted"
        );
    }

    #[test]
    fn image_payload_fits_transport_frame() {
        let mgr = ClipboardManager::new("pc-a", ClipboardSettings::default());
        let max_image = vec![0xA5u8; MAX_CLIPBOARD_IMAGE_BYTES];
        let snapshot = ClipboardSnapshot {
            kind: ClipboardKind::Image,
            text: None,
            data_base64: Some(ClipboardManager::encode_image(&max_image)),
            mime: Some("image/png".into()),
        };
        let message = mgr
            .build_update(snapshot)
            .expect("the maximum allowed image must be accepted");
        let frame_len = mymouse_protocol::encode(&message).len();
        assert!(
            frame_len <= MAX_PROTOCOL_FRAME_BYTES,
            "encoded clipboard frame {frame_len} exceeds {MAX_PROTOCOL_FRAME_BYTES}"
        );

        let over_image = vec![0x5Au8; MAX_CLIPBOARD_IMAGE_BYTES + 1];
        let over_snapshot = ClipboardSnapshot {
            kind: ClipboardKind::Image,
            text: None,
            data_base64: Some(ClipboardManager::encode_image(&over_image)),
            mime: Some("image/png".into()),
        };
        assert!(
            mgr.build_update(over_snapshot).is_none(),
            "an image above the bound must be rejected before it can break the frame cap"
        );
    }

    fn wide_bytes(units: &[u16]) -> Vec<u8> {
        units.iter().flat_map(|unit| unit.to_ne_bytes()).collect()
    }

    #[test]
    fn utf16_prefix_len_uses_the_terminator_within_the_buffer() {
        let bytes = wide_bytes(&['h' as u16, 'i' as u16, 0, 0xFFFF]);
        assert_eq!(utf16_prefix_len(&bytes, 8), Some(2));
    }

    #[test]
    fn utf16_prefix_len_rejects_odd_allocation() {
        let bytes = wide_bytes(&['h' as u16, 'i' as u16]);
        assert_eq!(
            utf16_prefix_len(&bytes[..bytes.len() - 1], 8),
            None,
            "a partial UTF-16 code unit must not be read from a hostile clipboard buffer"
        );
    }

    #[test]
    fn utf16_prefix_len_rejects_unterminated_buffer() {
        let bytes = wide_bytes(&['h' as u16, 'i' as u16]);
        assert_eq!(
            utf16_prefix_len(&bytes, 8),
            None,
            "scanning past GlobalSize would read memory the clipboard owner never allocated"
        );
    }

    #[test]
    fn utf16_prefix_len_rejects_text_past_char_limit() {
        let bytes = wide_bytes(&['a' as u16, 'b' as u16, 'c' as u16, 0]);
        assert_eq!(utf16_prefix_len(&bytes, 3), Some(3));
        assert_eq!(
            utf16_prefix_len(&bytes, 2),
            None,
            "a long clipboard string must be bounded before it reaches the protocol frame cap"
        );
    }
}
