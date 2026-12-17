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

/// Read a little-endian `u32` at `at`, or `None` when out of bounds.
fn read_u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    bytes
        .get(at..at + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn read_i32_at(bytes: &[u8], at: usize) -> Option<i32> {
    read_u32_at(bytes, at).map(|v| v as i32)
}

fn read_u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    bytes
        .get(at..at + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

/// Extract one channel through `mask` (a little-endian bitfield over the pixel
/// word) and scale it to the full `0..=255` range with rounding.
fn masked_channel(raw: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let shift = mask.trailing_zeros();
    let max = mask >> shift;
    let value = (raw & mask) >> shift;
    ((u64::from(value) * 255 + u64::from(max) / 2) / u64::from(max)) as u8
}

/// Convert a Windows `CF_DIB` buffer into PNG bytes (D-13).
///
/// Handles the cases that matter for clipboard images: `BITMAPINFOHEADER` (40),
/// `BITMAPV4HEADER` (108) and `BITMAPV5HEADER` (124); 16/24/32 bits per pixel;
/// `BI_RGB` and `BI_BITFIELDS` (masks taken from the V4/V5 header or from the
/// 12 bytes that follow a 40-byte header); top-down (negative height) and
/// bottom-up row order; 32-bit alpha when a mask is present.
///
/// Every unsupported variant is rejected with a reason that names it, so the
/// caller logs a named gap instead of dropping the image silently. Paletted
/// (1/4/8 bpp), OS/2 core headers and compressed (BI_JPEG/BI_PNG) DIBs are
/// deliberately out of scope and say so. Input and output are both capped at
/// `MAX_CLIPBOARD_IMAGE_BYTES` — the same bound `clipboard_payload_allowed`
/// enforces on the wire, so a converted image can actually be sent.
pub(crate) fn dib_to_png(bytes: &[u8]) -> Result<Vec<u8>, String> {
    const BI_RGB: u32 = 0;
    const BI_BITFIELDS: u32 = 3;

    if bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(format!(
            "DIB is {} bytes, over the {} byte image limit",
            bytes.len(),
            MAX_CLIPBOARD_IMAGE_BYTES
        ));
    }
    if bytes.len() < 40 {
        return Err(format!(
            "DIB is {} bytes, too small for a BITMAPINFOHEADER (40)",
            bytes.len()
        ));
    }
    let header_size = read_u32_at(bytes, 0).unwrap_or(0);
    match header_size {
        40 | 108 | 124 => {}
        other => {
            return Err(format!(
                "unsupported DIB header size {other} (need BITMAPINFOHEADER/V4/V5)"
            ))
        }
    }
    let width = read_i32_at(bytes, 4).unwrap_or(0);
    let height = read_i32_at(bytes, 8).unwrap_or(0);
    let planes = read_u16_at(bytes, 12).unwrap_or(0);
    let bpp = read_u16_at(bytes, 14).unwrap_or(0);
    let compression = read_u32_at(bytes, 16).unwrap_or(u32::MAX);

    if width <= 0 || height == 0 {
        return Err(format!("invalid DIB dimensions {width}x{height}"));
    }
    if planes != 1 {
        return Err(format!("DIB planes = {planes}, expected 1"));
    }
    if !matches!(bpp, 16 | 24 | 32) {
        return Err(format!(
            "unsupported bit count {bpp} (supported: 16, 24, 32; paletted DIBs are a known gap)"
        ));
    }
    if !matches!(compression, BI_RGB | BI_BITFIELDS) {
        return Err(format!(
            "unsupported DIB compression {compression} (only BI_RGB and BI_BITFIELDS)"
        ));
    }

    // A 40-byte header with BI_BITFIELDS stores its three masks in the 12
    // bytes after the header, so pixels start at 52; V4/V5 keep the masks
    // inside the header, so pixels start at `header_size`. BI_RGB has no
    // masks after the header.
    let data_offset = if header_size == 40 && compression == BI_BITFIELDS {
        40 + 12
    } else {
        header_size as usize
    };

    let (mut r_mask, mut g_mask, mut b_mask, a_mask) = match compression {
        // V4/V5 carry an alpha mask at header offset 52; a 40-byte header has
        // only the three colour masks, so alpha stays "not present".
        BI_BITFIELDS => (
            read_u32_at(bytes, 40).unwrap_or(0),
            read_u32_at(bytes, 44).unwrap_or(0),
            read_u32_at(bytes, 48).unwrap_or(0),
            if header_size == 40 {
                0
            } else {
                read_u32_at(bytes, 52).unwrap_or(0)
            },
        ),
        // BI_RGB ignores any header masks (they must be zero per spec) and
        // uses the Windows defaults: BGRA 8:8:8:8 (32), BGR 8:8:8 (24),
        // 5:5:5 (16). The 32-bit alpha is undefined in BI_RGB, so it is 255.
        _ => (0, 0, 0, 0),
    };
    if compression == BI_RGB {
        match bpp {
            32 => {
                r_mask = 0x00FF_0000;
                g_mask = 0x0000_FF00;
                b_mask = 0x0000_00FF;
            }
            16 => {
                r_mask = 0x7C00;
                g_mask = 0x03E0;
                b_mask = 0x001F;
            }
            _ => {}
        }
    } else if r_mask == 0 && g_mask == 0 && b_mask == 0 {
        return Err("BI_BITFIELDS DIB declares no colour masks".into());
    }

    let rows = height.unsigned_abs() as usize;
    let width_usize = width as usize;
    let stride = (width_usize * bpp as usize + 31) / 32 * 4;
    let row_bytes = width_usize * bpp as usize / 8;
    // Checked arithmetic: a hostile header must not overflow the offsets
    // below. The `end > len` check right after bounds every later allocation
    // by the real buffer size (<= MAX_CLIPBOARD_IMAGE_BYTES).
    let pixel_bytes = stride
        .checked_mul(rows)
        .ok_or_else(|| "DIB row stride overflows".to_string())?;
    let end = data_offset
        .checked_add(pixel_bytes)
        .ok_or_else(|| "DIB pixel offset overflows".to_string())?;
    if end > bytes.len() {
        return Err(format!(
            "DIB pixel data truncated (need {end} bytes, have {})",
            bytes.len()
        ));
    }
    let pixels = &bytes[data_offset..end];

    let mut rgba = vec![0u8; width_usize * rows * 4];
    for y in 0..rows {
        // A positive height stores the bottom image row first.
        let src_y = if height > 0 { rows - 1 - y } else { y };
        let src = &pixels[src_y * stride..src_y * stride + row_bytes];
        let dst = &mut rgba[y * width_usize * 4..(y + 1) * width_usize * 4];
        for x in 0..width_usize {
            let (r, g, b, a) = match bpp {
                24 => (src[x * 3 + 2], src[x * 3 + 1], src[x * 3], 255),
                32 => {
                    let raw = u32::from_le_bytes([
                        src[x * 4],
                        src[x * 4 + 1],
                        src[x * 4 + 2],
                        src[x * 4 + 3],
                    ]);
                    (
                        masked_channel(raw, r_mask),
                        masked_channel(raw, g_mask),
                        masked_channel(raw, b_mask),
                        if a_mask == 0 {
                            255
                        } else {
                            masked_channel(raw, a_mask)
                        },
                    )
                }
                _ => {
                    let raw = u32::from(u16::from_le_bytes([src[x * 2], src[x * 2 + 1]]));
                    (
                        masked_channel(raw, r_mask),
                        masked_channel(raw, g_mask),
                        masked_channel(raw, b_mask),
                        255,
                    )
                }
            };
            let o = x * 4;
            dst[o] = r;
            dst[o + 1] = g;
            dst[o + 2] = b;
            dst[o + 3] = a;
        }
    }

    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width as u32, rows as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|error| format!("PNG header encode failed: {error}"))?;
        writer
            .write_image_data(&rgba)
            .map_err(|error| format!("PNG data encode failed: {error}"))?;
    }
    if out.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(format!(
            "encoded PNG is {} bytes, over the {} byte image limit",
            out.len(),
            MAX_CLIPBOARD_IMAGE_BYTES
        ));
    }
    Ok(out)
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
        // The PNG and CF_DIB paths null-check `GlobalLock` and bound the slice
        // by `GlobalSize` (additionally capped by the image byte policy) before
        // `from_raw_parts`, copy to an owned `Vec`, and unlock before encoding.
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
                // D-13: most applications (Paint, Photos, browsers) put CF_DIB
                // on the clipboard instead of the PNG format. Convert the DIB
                // to PNG so the rest of the pipeline is unchanged; a DIB
                // variant we cannot handle is logged by name, never dropped
                // silently.
                if IsClipboardFormatAvailable(CF_DIB).is_ok() {
                    if let Ok(handle) = GetClipboardData(CF_DIB) {
                        let hglobal = HGLOBAL(handle.0);
                        let ptr = GlobalLock(hglobal) as *const u8;
                        let size = GlobalSize(hglobal);
                        if ptr.is_null() || size == 0 {
                            if !ptr.is_null() {
                                let _ = GlobalUnlock(hglobal);
                            }
                            eprintln!(
                                "mymouse: CF_DIB image not synced: GlobalLock failed or empty buffer"
                            );
                            return None;
                        }
                        if size > super::MAX_CLIPBOARD_IMAGE_BYTES {
                            let _ = GlobalUnlock(hglobal);
                            eprintln!(
                                "mymouse: CF_DIB image not synced: {size} bytes, over the {} byte image limit",
                                super::MAX_CLIPBOARD_IMAGE_BYTES
                            );
                            return None;
                        }
                        let bytes = std::slice::from_raw_parts(ptr, size).to_vec();
                        let _ = GlobalUnlock(hglobal);
                        return match super::dib_to_png(&bytes) {
                            Ok(png_bytes) => {
                                let data_base64 =
                                    base64::engine::general_purpose::STANDARD.encode(&png_bytes);
                                Some(ClipboardSnapshot {
                                    kind: ClipboardKind::Image,
                                    text: None,
                                    data_base64: Some(data_base64),
                                    mime: Some("image/png".into()),
                                })
                            }
                            Err(reason) => {
                                eprintln!("mymouse: CF_DIB image not synced: {reason}");
                                None
                            }
                        };
                    }
                }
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

    // ===================== D-13 CF_DIB → PNG =====================
    //
    // Synthetic byte buffers only — no real clipboard or GUI session is
    // involved. The builder emits exactly what Windows puts in CF_DIB: a
    // little-endian BITMAPINFOHEADER (or V4/V5), optional BI_BITFIELDS masks,
    // and DWORD-aligned pixel rows in file order (bottom row first when the
    // height is positive).

    fn build_dib(
        width: i32,
        height: i32,
        bpp: u16,
        compression: u32,
        header_size: u32,
        masks: Option<[u32; 4]>,
        rows: &[Vec<u8>],
    ) -> Vec<u8> {
        let mut out = vec![0u8; header_size as usize];
        out[0..4].copy_from_slice(&header_size.to_le_bytes());
        out[4..8].copy_from_slice(&width.to_le_bytes());
        out[8..12].copy_from_slice(&height.to_le_bytes());
        out[12..14].copy_from_slice(&1u16.to_le_bytes()); // planes
        out[14..16].copy_from_slice(&bpp.to_le_bytes());
        out[16..20].copy_from_slice(&compression.to_le_bytes());
        if header_size == 40 && compression == 3 {
            // BI_BITFIELDS after a 40-byte header: three masks, 12 bytes.
            let m = masks.unwrap_or([0; 4]);
            for mask in &m[..3] {
                out.extend_from_slice(&mask.to_le_bytes());
            }
        } else if header_size >= 108 {
            // V4/V5 keep the masks inside the header at offsets 40..56.
            if let Some(m) = masks {
                for (at, mask) in [40usize, 44, 48, 52].into_iter().zip(m) {
                    out[at..at + 4].copy_from_slice(&mask.to_le_bytes());
                }
            }
        }
        let stride = (width as usize * bpp as usize + 31) / 32 * 4;
        for row in rows {
            assert_eq!(
                row.len(),
                width as usize * bpp as usize / 8,
                "test row must match the declared width and bit count"
            );
            out.extend_from_slice(row);
            out.resize(out.len() + (stride - row.len()), 0);
        }
        out
    }

    fn decode_png_rgba(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder
            .read_info()
            .expect("encoded output must be a valid PNG");
        // The encoder always writes RGBA8, so the frame is exactly w*h*4 bytes
        // (png 0.18's `output_buffer_size()` is an Option and may be unknown
        // before the first frame).
        let (width, height) = {
            let info = reader.info();
            (info.width, info.height)
        };
        let mut buf = vec![0u8; width as usize * height as usize * 4];
        let frame = reader.next_frame(&mut buf).expect("PNG frame must decode");
        buf.truncate(frame.buffer_size());
        (width, height, buf)
    }

    #[test]
    fn dib_24bit_bottom_up_converts_to_png_with_correct_pixels() {
        // File order for a positive height: bottom row first. Bytes are BGR.
        let bottom = vec![0u8, 0, 255, 0, 255, 0]; // red, green
        let top = vec![255u8, 0, 0, 255, 255, 255]; // blue, white
        let dib = build_dib(2, 2, 24, 0, 40, None, &[bottom, top]);

        let png = dib_to_png(&dib).expect("24-bit BI_RGB is the common Paint case");
        assert_eq!(
            &png[..8],
            &[137, 80, 78, 71, 13, 10, 26, 10],
            "output must carry the PNG signature (mime says image/png)"
        );
        let (w, h, rgba) = decode_png_rgba(&png);
        assert_eq!((w, h), (2, 2));
        assert_eq!(
            rgba,
            vec![
                0, 0, 255, 255, 255, 255, 255, 255, // top row: blue, white
                255, 0, 0, 255, 0, 255, 0, 255, // bottom row: red, green
            ],
            "bottom-up rows must be flipped into top-down PNG order"
        );
    }

    #[test]
    fn dib_32bit_top_down_decodes_bgra_and_forces_undefined_alpha_opaque() {
        // Negative height = top-down: the first stored row is the top row.
        let row = vec![10u8, 20, 30, 40, 1, 2, 3, 4]; // two BGRA pixels
        let dib = build_dib(2, -1, 32, 0, 40, None, &[row]);

        let png = dib_to_png(&dib).expect("32-bit top-down BI_RGB must convert");
        let (w, h, rgba) = decode_png_rgba(&png);
        assert_eq!((w, h), (2, 1));
        // BI_RGB leaves alpha undefined (spec); trusting stray high bits could
        // render the image fully transparent, so it is forced to 255.
        assert_eq!(rgba, vec![30, 20, 10, 255, 3, 2, 1, 255]);
    }

    #[test]
    fn dib_v4_header_keeps_real_alpha_through_bitfields_masks() {
        let row = vec![50u8, 60, 70, 128]; // BGRA with A=128
        let dib = build_dib(
            1,
            1,
            32,
            3,   // BI_BITFIELDS
            108, // BITMAPV4HEADER: masks live inside the header
            Some([0x00FF_0000, 0x0000_FF00, 0x0000_00FF, 0xFF00_0000]),
            &[row],
        );

        let png = dib_to_png(&dib).expect("V4 bitfields DIB must convert");
        let (w, h, rgba) = decode_png_rgba(&png);
        assert_eq!((w, h), (1, 1));
        assert_eq!(rgba, vec![70, 60, 50, 128], "declared alpha mask must win");
    }

    #[test]
    fn dib_16bit_uses_default_555_or_declared_bitfields_masks() {
        // 0x7C00 = red in the default 5:5:5 BI_RGB layout.
        let rgb555 = build_dib(1, 1, 16, 0, 40, None, &[vec![0x00, 0x7C]]);
        let (_, _, rgba) = decode_png_rgba(&dib_to_png(&rgb555).unwrap());
        assert_eq!(rgba, vec![255, 0, 0, 255]);

        // 0xF800 = red in a declared 5:6:5 BI_BITFIELDS layout.
        let rgb565_red = build_dib(
            1,
            1,
            16,
            3,
            40,
            Some([0xF800, 0x07E0, 0x001F, 0]),
            &[vec![0x00, 0xF8]],
        );
        let (_, _, rgba) = decode_png_rgba(&dib_to_png(&rgb565_red).unwrap());
        assert_eq!(rgba, vec![255, 0, 0, 255]);

        // 0x03E0 = 31 of 63 green in 5:6:5 → scales to 125, not 255.
        let rgb565_green = build_dib(
            1,
            1,
            16,
            3,
            40,
            Some([0xF800, 0x07E0, 0x001F, 0]),
            &[vec![0xE0, 0x03]],
        );
        let (_, _, rgba) = decode_png_rgba(&dib_to_png(&rgb565_green).unwrap());
        assert_eq!(rgba, vec![0, 125, 0, 255]);
    }

    #[test]
    fn dib_rejections_name_the_unsupported_variant() {
        // Smaller than any supported header.
        let err = dib_to_png(&[0u8; 39]).unwrap_err();
        assert!(err.contains("too small"), "{err}");

        // OS/2 BITMAPCOREHEADER (12) is not supported and must say so.
        let mut core = vec![0u8; 40];
        core[0..4].copy_from_slice(&12u32.to_le_bytes());
        let err = dib_to_png(&core).unwrap_err();
        assert!(err.contains("unsupported DIB header size 12"), "{err}");

        // Paletted 8bpp: a named, documented gap — never a silent drop.
        let paletted = build_dib(2, 2, 8, 0, 40, None, &[vec![0, 1], vec![2, 3]]);
        let err = dib_to_png(&paletted).unwrap_err();
        assert!(err.contains("unsupported bit count 8"), "{err}");

        // Compressed DIBs (BI_JPEG = 4) are rejected by name.
        let jpeg = build_dib(1, 1, 24, 4, 40, None, &[vec![0, 0, 0]]);
        let err = dib_to_png(&jpeg).unwrap_err();
        assert!(err.contains("unsupported DIB compression 4"), "{err}");

        // Wrong plane count.
        let mut planes = build_dib(1, 1, 24, 0, 40, None, &[vec![0, 0, 0]]);
        planes[12..14].copy_from_slice(&2u16.to_le_bytes());
        let err = dib_to_png(&planes).unwrap_err();
        assert!(err.contains("planes = 2"), "{err}");

        // Zero width.
        let zero = build_dib(0, 1, 24, 0, 40, None, &[]);
        let err = dib_to_png(&zero).unwrap_err();
        assert!(err.contains("invalid DIB dimensions"), "{err}");

        // The header promises pixels the buffer does not contain — a hostile
        // clipboard owner must not be able to read past its allocation.
        let truncated = build_dib(2, 2, 32, 0, 40, None, &[]);
        let err = dib_to_png(&truncated).unwrap_err();
        assert!(err.contains("truncated"), "{err}");

        // BI_BITFIELDS that declares no masks has nothing to extract.
        let no_masks = build_dib(1, 1, 32, 3, 40, None, &[vec![0, 0, 0, 0]]);
        let err = dib_to_png(&no_masks).unwrap_err();
        assert!(err.contains("no colour masks"), "{err}");

        // Input over the image byte policy (same bound the wire enforces).
        let big = vec![0u8; MAX_CLIPBOARD_IMAGE_BYTES + 1];
        let err = dib_to_png(&big).unwrap_err();
        assert!(err.contains("over the"), "{err}");
    }
}
