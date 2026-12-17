use mymouse_protocol::{FileChunk, FileOffer, Message, TransferId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const DEFAULT_MAX_TRANSFER_BYTES: u64 = 100 * 1024 * 1024; // 100 MiB
pub const DEFAULT_CHUNK_BYTES: usize = 256 * 1024;
/// Upper bound on in-flight incoming transfers. Without it, a peer can open
/// unlimited offers and fill the save directory with `.part` files.
pub const MAX_INCOMING_TRANSFERS: usize = 16;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferDirection {
    Incoming,
    Outgoing,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransferState {
    Offered,
    Accepted,
    Rejected,
    InProgress,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TransferRecord {
    pub transfer_id: TransferId,
    pub direction: TransferDirection,
    pub peer_device_id: String,
    pub name: String,
    pub size: u64,
    pub sha256: String,
    pub state: TransferState,
    pub bytes_transferred: u64,
    pub path: Option<String>,
    pub message: Option<String>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileTransferSettings {
    pub auto_accept: bool,
    pub save_dir: String,
    pub max_transfer_bytes: u64,
}

impl Default for FileTransferSettings {
    fn default() -> Self {
        let save_dir = default_save_dir().to_string_lossy().to_string();
        Self {
            auto_accept: false,
            save_dir,
            max_transfer_bytes: DEFAULT_MAX_TRANSFER_BYTES,
        }
    }
}

pub fn default_save_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        let mut p = PathBuf::from(home);
        p.push("Downloads");
        p.push("myMouse");
        return p;
    }
    std::env::temp_dir().join("myMouse")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Transfer IDs become part of the on-disk part filename, so only a strict
/// opaque token is accepted. This rejects `..`, separators, UNC paths, and
/// other attacker-controlled path syntax before any filesystem call.
fn is_safe_transfer_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn sanitize_file_name(name: &str) -> String {
    let base = Path::new(name)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("transfer.bin");
    let sanitized: String = base
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    let trimmed = sanitized.trim().trim_matches('.').to_string();
    if trimmed.is_empty() {
        "transfer.bin".to_string()
    } else {
        trimmed
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

#[derive(Debug)]
struct IncomingTransfer {
    record: TransferRecord,
    part_path: PathBuf,
}

#[derive(Debug)]
struct OutgoingTransfer {
    record: TransferRecord,
    path: PathBuf,
    offset: u64,
}

pub struct FileTransferManager {
    device_id: String,
    settings: FileTransferSettings,
    incoming: HashMap<TransferId, IncomingTransfer>,
    outgoing: HashMap<TransferId, OutgoingTransfer>,
    history: Vec<TransferRecord>,
    /// D-18: on-disk history file (next to `settings.json`). `None` = memory
    /// only (tests that do not opt in).
    history_path: Option<PathBuf>,
}

/// Compare a replayed chunk with the bytes already persisted in the `.part`
/// file. The reader is a parameter so short-read behaviour is deterministic in
/// tests; the caller has already sought to `chunk.offset`.
fn replayed_chunk_matches<R: Read>(reader: &mut R, expected: &[u8]) -> std::io::Result<bool> {
    let mut existing = vec![0u8; expected.len()];
    match reader.read_exact(&mut existing) {
        Ok(()) => Ok(existing == expected),
        // A genuine EOF means fewer stored bytes than the replay claims; that
        // is a conflict, but a one-byte-at-a-time reader is not.
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(error) => Err(error),
    }
}

impl FileTransferManager {
    pub fn new(device_id: impl Into<String>, settings: FileTransferSettings) -> Self {
        Self {
            device_id: device_id.into(),
            settings,
            incoming: HashMap::new(),
            outgoing: HashMap::new(),
            history: Vec::new(),
            history_path: None,
        }
    }

    /// D-18: attach the on-disk history file and load records from a previous
    /// run. A record that was still in flight when the last process exited is
    /// marked `Failed` ("interrupted by restart") — after a restart its bytes
    /// and peer connection are gone, so presenting it as still `Accepted`
    /// would lie. A corrupt or unreadable file is logged by name and starts
    /// fresh rather than blocking startup ([SILENT]-gap fix: never swallowed).
    pub fn set_history_path(&mut self, path: PathBuf) {
        match std::fs::read_to_string(&path) {
            Ok(raw) => match serde_json::from_str::<Vec<TransferRecord>>(&raw) {
                Ok(mut loaded) => {
                    for record in &mut loaded {
                        if matches!(
                            record.state,
                            TransferState::Offered
                                | TransferState::Accepted
                                | TransferState::InProgress
                        ) {
                            record.state = TransferState::Failed;
                            record.message = Some("interrupted by restart".to_string());
                        }
                    }
                    if loaded.len() > 200 {
                        let drain = loaded.len() - 200;
                        loaded.drain(0..drain);
                    }
                    self.history = loaded;
                }
                Err(error) => {
                    eprintln!("mymouse: transfer history file ignored (parse error): {error}");
                }
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => eprintln!("mymouse: transfer history file unreadable: {error}"),
        }
        self.history_path = Some(path);
    }

    /// Write the history out (state transitions only — see `push_history`).
    /// Failures are logged, never silently dropped (D-14 policy): the transfer
    /// itself must keep working even if the disk does not.
    fn persist_history(&self) {
        let Some(path) = &self.history_path else {
            return;
        };
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                eprintln!("mymouse: transfer history not persisted (mkdir): {error}");
                return;
            }
        }
        match serde_json::to_string(&self.history) {
            Ok(json) => {
                if let Err(error) = std::fs::write(path, json) {
                    eprintln!("mymouse: transfer history not persisted: {error}");
                }
            }
            Err(error) => eprintln!("mymouse: transfer history not serialized: {error}"),
        }
    }

    pub fn settings(&self) -> &FileTransferSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: FileTransferSettings) {
        self.settings = settings;
    }

    pub fn history(&self) -> &[TransferRecord] {
        &self.history
    }

    pub fn owns_outgoing(&self, transfer_id: &str, peer_device_id: &str) -> bool {
        self.outgoing
            .get(transfer_id)
            .is_some_and(|transfer| transfer.record.peer_device_id == peer_device_id)
    }

    pub fn owns_incoming(&self, transfer_id: &str, peer_device_id: &str) -> bool {
        self.incoming
            .get(transfer_id)
            .is_some_and(|transfer| transfer.record.peer_device_id == peer_device_id)
    }

    fn push_history(&mut self, record: TransferRecord) {
        // Persist only when the transfer's *state* changed (or it is new):
        // per-chunk progress updates would otherwise rewrite the file for
        // every frame of a large transfer, and progress is irrelevant after a
        // restart anyway (in-flight records load as Failed).
        let mut state_changed = true;
        if let Some(existing) = self
            .history
            .iter_mut()
            .find(|r| r.transfer_id == record.transfer_id)
        {
            state_changed = existing.state != record.state;
            *existing = record;
        } else {
            self.history.push(record);
        }
        if self.history.len() > 200 {
            let drain = self.history.len() - 200;
            self.history.drain(0..drain);
        }
        if state_changed {
            self.persist_history();
        }
    }

    pub fn create_offer(
        &mut self,
        path: &Path,
        peer_device_id: &str,
    ) -> std::io::Result<(FileOffer, Vec<Message>)> {
        let metadata = fs::metadata(path)?;
        if !metadata.is_file() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "not a file",
            ));
        }
        let size = metadata.len();
        if size > self.settings.max_transfer_bytes {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file exceeds configured size limit",
            ));
        }
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("transfer.bin")
            .to_string();
        let sha256 = sha256_file(path)?;
        let transfer_id = uuid::Uuid::new_v4().to_string();
        let offer = FileOffer {
            transfer_id: transfer_id.clone(),
            from_device_id: self.device_id.clone(),
            name: name.clone(),
            size,
            sha256: sha256.clone(),
            mime: None,
        };
        let record = TransferRecord {
            transfer_id: transfer_id.clone(),
            direction: TransferDirection::Outgoing,
            peer_device_id: peer_device_id.to_string(),
            name,
            size,
            sha256,
            state: TransferState::Offered,
            bytes_transferred: 0,
            path: Some(path.to_string_lossy().to_string()),
            message: None,
            updated_at_ms: now_ms(),
        };
        self.outgoing.insert(
            transfer_id.clone(),
            OutgoingTransfer {
                record: record.clone(),
                path: path.to_path_buf(),
                offset: 0,
            },
        );
        self.push_history(record);
        Ok((offer.clone(), vec![Message::FileTransferOffer(offer)]))
    }

    /// Handle an incoming offer. Returns protocol messages to send (accept/reject).
    pub fn handle_offer(&mut self, offer: FileOffer, peer_device_id: &str) -> Vec<Message> {
        if !is_safe_transfer_id(&offer.transfer_id) {
            let record = TransferRecord {
                transfer_id: offer.transfer_id.clone(),
                direction: TransferDirection::Incoming,
                peer_device_id: peer_device_id.to_string(),
                name: offer.name,
                size: offer.size,
                sha256: offer.sha256,
                state: TransferState::Rejected,
                bytes_transferred: 0,
                path: None,
                message: Some("invalid transfer id".into()),
                updated_at_ms: now_ms(),
            };
            self.push_history(record);
            return vec![Message::FileTransferReject {
                transfer_id: offer.transfer_id,
                reason: Some("invalid transfer id".into()),
            }];
        }
        // A transfer id identifies one record. Reusing an active id must not
        // let another peer overwrite the original direction or history entry.
        if self.incoming.contains_key(&offer.transfer_id)
            || self.outgoing.contains_key(&offer.transfer_id)
        {
            return vec![Message::FileTransferReject {
                transfer_id: offer.transfer_id,
                reason: Some("duplicate transfer id".into()),
            }];
        }
        if offer.size > self.settings.max_transfer_bytes {
            let record = TransferRecord {
                transfer_id: offer.transfer_id.clone(),
                direction: TransferDirection::Incoming,
                peer_device_id: peer_device_id.to_string(),
                name: offer.name,
                size: offer.size,
                sha256: offer.sha256,
                state: TransferState::Rejected,
                bytes_transferred: 0,
                path: None,
                message: Some("size limit exceeded".into()),
                updated_at_ms: now_ms(),
            };
            self.push_history(record);
            return vec![Message::FileTransferReject {
                transfer_id: offer.transfer_id,
                reason: Some("size limit exceeded".into()),
            }];
        }

        if self.incoming.len() >= MAX_INCOMING_TRANSFERS {
            let record = TransferRecord {
                transfer_id: offer.transfer_id.clone(),
                direction: TransferDirection::Incoming,
                peer_device_id: peer_device_id.to_string(),
                name: offer.name,
                size: offer.size,
                sha256: offer.sha256,
                state: TransferState::Rejected,
                bytes_transferred: 0,
                path: None,
                message: Some("too many active transfers".into()),
                updated_at_ms: now_ms(),
            };
            self.push_history(record);
            return vec![Message::FileTransferReject {
                transfer_id: offer.transfer_id,
                reason: Some("too many active transfers".into()),
            }];
        }

        let save_dir = PathBuf::from(&self.settings.save_dir);
        let safe_name = sanitize_file_name(&offer.name);
        let final_path = save_dir.join(&safe_name);
        let part_path = save_dir.join(format!("{safe_name}.{}.part", offer.transfer_id));

        let record = TransferRecord {
            transfer_id: offer.transfer_id.clone(),
            direction: TransferDirection::Incoming,
            peer_device_id: peer_device_id.to_string(),
            name: safe_name,
            size: offer.size,
            sha256: offer.sha256,
            state: if self.settings.auto_accept {
                TransferState::Accepted
            } else {
                TransferState::Offered
            },
            bytes_transferred: 0,
            path: Some(final_path.to_string_lossy().to_string()),
            message: None,
            updated_at_ms: now_ms(),
        };

        self.incoming.insert(
            offer.transfer_id.clone(),
            IncomingTransfer {
                record: record.clone(),
                part_path,
            },
        );
        self.push_history(record);

        if self.settings.auto_accept {
            match self.accept(&offer.transfer_id) {
                Ok(messages) => messages,
                Err(error) => {
                    // Roll back the inserted incoming transfer so a failed
                    // auto-accept does not leak a slot, and remove any partial
                    // `.part` file that was created for it.
                    let transfer_id = offer.transfer_id.clone();
                    if let Some(incoming) = self.incoming.remove(&transfer_id) {
                        let _ = fs::remove_file(&incoming.part_path);
                        let mut record = incoming.record;
                        record.state = TransferState::Failed;
                        record.message = Some(format!("cannot prepare transfer: {error}"));
                        record.updated_at_ms = now_ms();
                        self.push_history(record);
                    }
                    vec![Message::FileTransferReject {
                        transfer_id: offer.transfer_id,
                        reason: Some(format!("cannot prepare transfer: {error}")),
                    }]
                }
            }
        } else {
            Vec::new()
        }
    }

    pub fn accept(&mut self, transfer_id: &str) -> std::io::Result<Vec<Message>> {
        let record = {
            let incoming = self.incoming.get_mut(transfer_id).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "unknown transfer")
            })?;
            if let Some(parent) = incoming.part_path.parent() {
                fs::create_dir_all(parent)?;
            }
            // create_new refuses to follow a pre-planted file/junction at the
            // predictable part path.
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&incoming.part_path)?;
            incoming.record.state = TransferState::Accepted;
            incoming.record.updated_at_ms = now_ms();
            incoming.record.clone()
        };
        self.push_history(record);
        Ok(vec![Message::FileTransferAccept {
            transfer_id: transfer_id.to_string(),
        }])
    }

    pub fn reject(&mut self, transfer_id: &str, reason: Option<String>) -> Vec<Message> {
        // Only emit FileTransferReject when an incoming transfer was actually
        // removed, and never leave its partial `.part` file on disk.
        let Some(mut incoming) = self.incoming.remove(transfer_id) else {
            return Vec::new();
        };
        let _ = fs::remove_file(&incoming.part_path);
        incoming.record.state = TransferState::Rejected;
        incoming.record.message = reason.clone();
        incoming.record.updated_at_ms = now_ms();
        self.push_history(incoming.record);
        vec![Message::FileTransferReject {
            transfer_id: transfer_id.to_string(),
            reason,
        }]
    }

    pub fn handle_accept(&mut self, transfer_id: &str) -> std::io::Result<Vec<Message>> {
        let record = {
            let outgoing = self.outgoing.get_mut(transfer_id).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "unknown transfer")
            })?;
            // Only a fresh offer may start the chunk pump. A duplicate
            // FileTransferAccept must not spawn a second pump and
            // duplicate/out-of-order chunks.
            if outgoing.record.state != TransferState::Offered {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "transfer is not offered",
                ));
            }
            outgoing.record.state = TransferState::InProgress;
            outgoing.record.updated_at_ms = now_ms();
            outgoing.record.clone()
        };
        self.push_history(record);
        self.next_chunks(transfer_id, DEFAULT_CHUNK_BYTES)
    }

    pub fn next_chunks(
        &mut self,
        transfer_id: &str,
        chunk_size: usize,
    ) -> std::io::Result<Vec<Message>> {
        let (record, chunk, last) = {
            let outgoing = self.outgoing.get_mut(transfer_id).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "unknown transfer")
            })?;
            let total = outgoing.record.size;
            // Send one chunk per call to keep IPC simple; caller can loop.
            if outgoing.offset >= total {
                return Ok(vec![Message::FileTransferComplete {
                    transfer_id: transfer_id.to_string(),
                }]);
            }
            let mut file = File::open(&outgoing.path)?;
            file.seek(SeekFrom::Start(outgoing.offset))?;
            let mut buf = vec![0u8; chunk_size.min((total - outgoing.offset) as usize)];
            let n = file.read(&mut buf)?;
            if n == 0 && outgoing.offset < total {
                // A shrinking or replaced file must fail the transfer. Returning
                // an empty non-final chunk would leave the offset unchanged and
                // let the sender's pump loop spin forever with no progress.
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "file ended before the advertised size",
                ));
            }
            buf.truncate(n);
            let offset = outgoing.offset;
            outgoing.offset += n as u64;
            outgoing.record.bytes_transferred = outgoing.offset;
            outgoing.record.updated_at_ms = now_ms();
            let last = outgoing.offset >= total;
            if last {
                outgoing.record.state = TransferState::InProgress;
            }
            (
                outgoing.record.clone(),
                FileChunk {
                    transfer_id: transfer_id.to_string(),
                    offset,
                    data: buf,
                    last,
                },
                last,
            )
        };
        self.push_history(record);
        let mut messages = vec![Message::FileTransferChunk(chunk)];
        if last {
            messages.push(Message::FileTransferComplete {
                transfer_id: transfer_id.to_string(),
            });
        }
        Ok(messages)
    }

    pub fn handle_chunk(&mut self, chunk: FileChunk) -> std::io::Result<Option<TransferRecord>> {
        let incoming = self
            .incoming
            .get_mut(&chunk.transfer_id)
            .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "unknown transfer"))?;
        if !matches!(
            incoming.record.state,
            TransferState::Accepted | TransferState::InProgress
        ) {
            return Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "transfer is not approved",
            ));
        }
        let end = chunk
            .offset
            .checked_add(chunk.data.len() as u64)
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, "chunk offset overflow")
            })?;
        if end > incoming.record.size {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "chunk exceeds declared size",
            ));
        }
        let part_path = incoming.part_path.clone();
        if chunk.offset < incoming.record.bytes_transferred {
            // A retransmitted chunk is safe only when the bytes already on disk
            // match exactly; conflicting bytes indicate a corrupted or hostile
            // sender and must fail the transfer instead of being silently kept.
            let mut existing_file = File::open(&part_path)?;
            existing_file.seek(SeekFrom::Start(chunk.offset))?;
            if !replayed_chunk_matches(&mut existing_file, &chunk.data)? {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "chunk conflicts with already written bytes",
                ));
            }
            let record = incoming.record.clone();
            self.push_history(record.clone());
            return Ok(Some(record));
        }
        if chunk.offset > incoming.record.bytes_transferred {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "chunk is out of sequence",
            ));
        }
        let mut file = OpenOptions::new().write(true).open(&part_path)?;
        file.seek(SeekFrom::Start(chunk.offset))?;
        file.write_all(&chunk.data)?;
        incoming.record.bytes_transferred = end;
        incoming.record.state = TransferState::InProgress;
        incoming.record.updated_at_ms = now_ms();
        let record = incoming.record.clone();
        self.push_history(record.clone());
        if chunk.last {
            return Ok(Some(record));
        }
        Ok(None)
    }

    pub fn handle_complete(&mut self, transfer_id: &str) -> std::io::Result<TransferRecord> {
        {
            let incoming = self.incoming.get(transfer_id).ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::NotFound, "unknown transfer")
            })?;
            if !matches!(
                incoming.record.state,
                TransferState::Accepted | TransferState::InProgress
            ) {
                // Not a fallible-I/O path on the `.part` file itself, but it is
                // still a terminal error for this completion attempt.
                return Err(self.fail_incoming_error(
                    transfer_id,
                    std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "transfer is not approved",
                    ),
                ));
            }
        }

        // Every fallible step runs while `incoming` stays in the map; the entry
        // is only removed after the transfer has fully succeeded. Any error
        // path removes the `.part` file, pushes a Failed record, then removes
        // the entry, leaving `mark_failed` safe to call afterwards.
        let (part_path, size, bytes_transferred, expected_sha256, name, stored_path) = {
            let incoming = self.incoming.get(transfer_id).expect("checked above");
            (
                incoming.part_path.clone(),
                incoming.record.size,
                incoming.record.bytes_transferred,
                incoming.record.sha256.clone(),
                incoming.record.name.clone(),
                incoming.record.path.clone(),
            )
        };

        let on_disk = match fs::metadata(&part_path) {
            Ok(metadata) => metadata.len(),
            Err(error) => return Err(self.fail_incoming_error(transfer_id, error)),
        };
        if on_disk != size || bytes_transferred != size {
            return Ok(self.finish_incoming_failed(transfer_id, "size mismatch"));
        }
        let actual = match sha256_file(&part_path) {
            Ok(hash) => hash,
            Err(error) => return Err(self.fail_incoming_error(transfer_id, error)),
        };
        if actual != expected_sha256 {
            return Ok(self.finish_incoming_failed(transfer_id, "sha256 mismatch"));
        }
        let final_path = PathBuf::from(
            stored_path
                .unwrap_or_else(|| default_save_dir().join(&name).to_string_lossy().to_string()),
        );
        if let Some(parent) = final_path.parent() {
            if let Err(error) = fs::create_dir_all(parent) {
                return Err(self.fail_incoming_error(transfer_id, error));
            }
        }
        // Avoid overwriting by adding suffix.
        let mut dest = final_path.clone();
        if dest.exists() {
            let stem = dest
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("file")
                .to_string();
            let ext = dest
                .extension()
                .and_then(|s| s.to_str())
                .map(|s| format!(".{s}"))
                .unwrap_or_default();
            let mut found = false;
            for i in 1..1000 {
                let candidate = dest.with_file_name(format!("{stem} ({i}){ext}"));
                if !candidate.exists() {
                    dest = candidate;
                    found = true;
                    break;
                }
            }
            if !found {
                return Ok(self.finish_incoming_failed(transfer_id, "destination name exhausted"));
            }
        }
        if let Err(error) = fs::rename(&part_path, &dest) {
            return Err(self.fail_incoming_error(transfer_id, error));
        }

        // Success: only now remove the entry.
        let mut incoming = self.incoming.remove(transfer_id).expect("checked above");
        incoming.record.state = TransferState::Completed;
        incoming.record.path = Some(dest.to_string_lossy().to_string());
        incoming.record.bytes_transferred = incoming.record.size;
        incoming.record.updated_at_ms = now_ms();
        self.push_history(incoming.record.clone());
        Ok(incoming.record)
    }

    /// Terminal failure for a completion attempt: remove `.part`, push a Failed
    /// record, remove the entry, and return the original io error.
    fn fail_incoming_error(&mut self, transfer_id: &str, error: std::io::Error) -> std::io::Error {
        self.finish_incoming_failed(transfer_id, &error.to_string());
        error
    }

    /// Remove `.part`, push a Failed record, then remove the entry.
    fn finish_incoming_failed(&mut self, transfer_id: &str, message: &str) -> TransferRecord {
        // 1. remove the partial `.part` file (if any)
        if let Some(incoming) = self.incoming.get(transfer_id) {
            let _ = fs::remove_file(&incoming.part_path);
        }
        // 2. mark Failed + push history while the record is still available
        let record = {
            let incoming = self.incoming.get_mut(transfer_id).expect("checked above");
            incoming.record.state = TransferState::Failed;
            incoming.record.message = Some(message.to_string());
            incoming.record.updated_at_ms = now_ms();
            incoming.record.clone()
        };
        self.push_history(record.clone());
        // 3. remove the entry last
        self.incoming.remove(transfer_id);
        record
    }

    /// Apply a rejection received from the peer.
    pub fn handle_reject(
        &mut self,
        transfer_id: &str,
        reason: Option<String>,
    ) -> Option<TransferRecord> {
        if let Some(mut outgoing) = self.outgoing.remove(transfer_id) {
            outgoing.record.state = TransferState::Rejected;
            outgoing.record.message = reason;
            outgoing.record.updated_at_ms = now_ms();
            self.push_history(outgoing.record.clone());
            return Some(outgoing.record);
        }
        if let Some(mut incoming) = self.incoming.remove(transfer_id) {
            let _ = fs::remove_file(&incoming.part_path);
            incoming.record.state = TransferState::Rejected;
            incoming.record.message = reason;
            incoming.record.updated_at_ms = now_ms();
            self.push_history(incoming.record.clone());
            return Some(incoming.record);
        }
        None
    }

    /// D-18: cancel an active transfer (either direction) and build the wire
    /// message that tells the peer. Returns `None` when the id is unknown or
    /// the transfer already reached a terminal state — never re-cancels.
    /// The peer-received path (`handle_cancel`) reuses the same state
    /// transition and drops the outbound message: the peer that sent the
    /// cancel already knows.
    pub fn cancel(
        &mut self,
        transfer_id: &str,
        reason: Option<String>,
    ) -> Option<(TransferRecord, Vec<Message>)> {
        let message = Message::FileTransferCancel {
            transfer_id: transfer_id.to_string(),
            reason: reason.clone(),
        };
        let record = if let Some(mut incoming) = self.incoming.remove(transfer_id) {
            // An accepted incoming transfer owns a `.part` file — remove it so
            // a cancelled receive leaves nothing behind.
            let _ = fs::remove_file(&incoming.part_path);
            incoming.record.state = TransferState::Cancelled;
            incoming.record.message = reason;
            incoming.record.updated_at_ms = now_ms();
            incoming.record
        } else {
            let mut outgoing = self.outgoing.remove(transfer_id)?;
            outgoing.record.state = TransferState::Cancelled;
            outgoing.record.message = reason;
            outgoing.record.updated_at_ms = now_ms();
            outgoing.record
        };
        self.push_history(record.clone());
        Some((record, vec![message]))
    }

    pub fn handle_cancel(
        &mut self,
        transfer_id: &str,
        reason: Option<String>,
    ) -> Option<TransferRecord> {
        self.cancel(transfer_id, reason)
            .map(|(record, _messages)| record)
    }

    /// Record a terminal failure in history. Active transfers are removed so a
    /// stale pump cannot restart them; already-terminal history is preserved.
    pub fn mark_failed(&mut self, transfer_id: &str, message: &str) -> Option<TransferRecord> {
        if let Some(mut outgoing) = self.outgoing.remove(transfer_id) {
            outgoing.record.state = TransferState::Failed;
            outgoing.record.message = Some(message.to_string());
            outgoing.record.updated_at_ms = now_ms();
            self.push_history(outgoing.record.clone());
            return Some(outgoing.record);
        }
        if let Some(mut incoming) = self.incoming.remove(transfer_id) {
            let _ = fs::remove_file(&incoming.part_path);
            incoming.record.state = TransferState::Failed;
            incoming.record.message = Some(message.to_string());
            incoming.record.updated_at_ms = now_ms();
            self.push_history(incoming.record.clone());
            return Some(incoming.record);
        }
        let mut record = self
            .history
            .iter()
            .rev()
            .find(|entry| entry.transfer_id == transfer_id)?
            .clone();
        if matches!(
            record.state,
            TransferState::Completed
                | TransferState::Rejected
                | TransferState::Cancelled
                | TransferState::Failed
        ) {
            return Some(record);
        }
        record.state = TransferState::Failed;
        record.message = Some(message.to_string());
        record.updated_at_ms = now_ms();
        self.push_history(record.clone());
        Some(record)
    }

    pub fn mark_outgoing_complete(&mut self, transfer_id: &str) -> Option<TransferRecord> {
        if let Some(mut outgoing) = self.outgoing.remove(transfer_id) {
            outgoing.record.state = TransferState::Completed;
            outgoing.record.bytes_transferred = outgoing.record.size;
            outgoing.record.updated_at_ms = now_ms();
            self.push_history(outgoing.record.clone());
            return Some(outgoing.record);
        }
        None
    }

    /// Remove every partial file left by a disconnected peer. History is kept
    /// so the user can still see that a transfer was interrupted.
    /// Terminalize only the named peer's active transfers. Other peers remain
    /// usable, and history keeps a record of every interrupted transfer.
    pub fn fail_peer_transfers(&mut self, peer_device_id: &str) -> Vec<TransferRecord> {
        let mut failed = Vec::new();
        let incoming_ids: Vec<TransferId> = self
            .incoming
            .iter()
            .filter(|(_, transfer)| transfer.record.peer_device_id == peer_device_id)
            .map(|(id, _)| id.clone())
            .collect();
        for transfer_id in incoming_ids {
            if let Some(mut transfer) = self.incoming.remove(&transfer_id) {
                let _ = fs::remove_file(&transfer.part_path);
                transfer.record.state = TransferState::Cancelled;
                transfer.record.message = Some("peer disconnected".into());
                transfer.record.updated_at_ms = now_ms();
                self.push_history(transfer.record.clone());
                failed.push(transfer.record);
            }
        }

        let outgoing_ids: Vec<TransferId> = self
            .outgoing
            .iter()
            .filter(|(_, transfer)| transfer.record.peer_device_id == peer_device_id)
            .map(|(id, _)| id.clone())
            .collect();
        for transfer_id in outgoing_ids {
            if let Some(mut transfer) = self.outgoing.remove(&transfer_id) {
                transfer.record.state = TransferState::Cancelled;
                transfer.record.message = Some("peer disconnected".into());
                transfer.record.updated_at_ms = now_ms();
                self.push_history(transfer.record.clone());
                failed.push(transfer.record);
            }
        }
        failed
    }

    pub fn cleanup_disconnected_peer(&mut self) {
        let interrupted: Vec<IncomingTransfer> =
            self.incoming.drain().map(|(_, entry)| entry).collect();
        for mut incoming in interrupted {
            let _ = fs::remove_file(&incoming.part_path);
            incoming.record.state = TransferState::Cancelled;
            incoming.record.message = Some("peer disconnected".into());
            incoming.record.updated_at_ms = now_ms();
            self.push_history(incoming.record);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn offer_rejected_when_too_large() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 4,
            },
        );
        let offer = FileOffer {
            transfer_id: "t1".into(),
            from_device_id: "pc-b".into(),
            name: "big.bin".into(),
            size: 10,
            sha256: "x".into(),
            mime: None,
        };
        let msgs = mgr.handle_offer(offer, "pc-b");
        assert!(matches!(msgs[0], Message::FileTransferReject { .. }));
    }

    #[test]
    fn manual_accept_updates_state_and_history() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        let offer = FileOffer {
            transfer_id: "manual-1".into(),
            from_device_id: "pc-b".into(),
            name: "note.txt".into(),
            size: 4,
            sha256: "x".into(),
            mime: None,
        };
        assert!(mgr.handle_offer(offer, "pc-b").is_empty());

        let messages = mgr.accept("manual-1").unwrap();
        assert!(matches!(messages[0], Message::FileTransferAccept { .. }));

        let record = mgr
            .history()
            .first()
            .expect("history should contain the transfer");
        assert_eq!(record.state, TransferState::Accepted);
        assert!(dir.path().join("note.txt.manual-1.part").exists());
    }

    #[test]
    fn truncated_offer_fails_instead_of_emitting_an_empty_chunk() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("changing.bin");
        fs::write(&src, vec![7u8; 64]).unwrap();

        let mut sender = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        let (offer, _) = sender.create_offer(&src, "pc-b").unwrap();

        // The file shrinks after the offer advertised 64 bytes. The next read
        // after the surviving 8 bytes must fail, not return a zero-length
        // chunk that leaves the offset unchanged forever.
        fs::write(&src, vec![7u8; 8]).unwrap();
        let first = sender.handle_accept(&offer.transfer_id).unwrap();
        assert!(!first
            .iter()
            .any(|m| matches!(m, Message::FileTransferComplete { .. })));

        let second = sender.next_chunks(&offer.transfer_id, 64);
        assert!(
            matches!(second, Err(ref error) if error.kind() == std::io::ErrorKind::UnexpectedEof),
            "expected UnexpectedEof, got {second:?}"
        );
    }

    #[test]
    fn chunked_transfer_round_trip_with_hash() {
        let dir = tempdir().unwrap();
        let src_dir = tempdir().unwrap();
        let src = src_dir.path().join("hello.txt");
        fs::write(&src, b"hello world").unwrap();

        let mut sender = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024 * 1024,
            },
        );
        let mut receiver = FileTransferManager::new(
            "pc-b",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024 * 1024,
            },
        );

        let (offer, msgs) = sender.create_offer(&src, "pc-b").unwrap();
        assert!(matches!(msgs[0], Message::FileTransferOffer(_)));

        let recv_msgs = receiver.handle_offer(offer, "pc-a");
        assert!(matches!(recv_msgs[0], Message::FileTransferAccept { .. }));

        let mut all_done = false;
        let mut transfer_id = "t1".to_string();
        // simulate accept on sender
        if let Message::FileTransferAccept { transfer_id: id } = &recv_msgs[0] {
            transfer_id = id.clone();
            let mut chunks = sender.handle_accept(&id).unwrap();
            while !chunks.is_empty() {
                let mut next = Vec::new();
                for msg in chunks {
                    match msg {
                        Message::FileTransferChunk(chunk) => {
                            let last = chunk.last;
                            let _ = receiver.handle_chunk(chunk).unwrap();
                            if last {
                                // wait for complete message
                            }
                        }
                        Message::FileTransferComplete { transfer_id: id2 } => {
                            let rec = receiver.handle_complete(&id2).unwrap();
                            assert_eq!(rec.state, TransferState::Completed);
                            let saved = fs::read(rec.path.unwrap()).unwrap();
                            assert_eq!(saved, b"hello world");
                            sender.mark_outgoing_complete(&id2);
                            all_done = true;
                        }
                        _ => {}
                    }
                }
                if all_done {
                    break;
                }
                next.extend(sender.next_chunks(&transfer_id, 4).unwrap());
                chunks = next;
                if chunks.is_empty() {
                    break;
                }
            }
        }
        assert!(all_done, "transfer should complete");
    }

    fn offer_with_id(transfer_id: &str, size: u64, sha256: &str) -> FileOffer {
        FileOffer {
            transfer_id: transfer_id.to_string(),
            from_device_id: "pc-b".into(),
            name: "note.txt".into(),
            size,
            sha256: sha256.to_string(),
            mime: None,
        }
    }

    #[test]
    fn transfer_id_with_path_traversal_is_rejected() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        let hostile_id = format!("{}{}", outside.path().display(), "/../escape");
        let replies = mgr.handle_offer(offer_with_id(&hostile_id, 4, "x"), "pc-b");
        assert!(matches!(
            replies.first(),
            Some(Message::FileTransferReject { .. })
        ));
        assert!(!outside.path().join("escape.part").exists());
        assert!(mgr
            .history()
            .iter()
            .all(|r| r.state != TransferState::Accepted));
    }

    #[test]
    fn chunks_are_rejected_before_manual_accept() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("manual-2", 4, "x"), "pc-b");
        let result = mgr.handle_chunk(FileChunk {
            transfer_id: "manual-2".into(),
            offset: 0,
            data: b"test".to_vec(),
            last: true,
        });
        assert!(
            result.is_err(),
            "chunks must not be written before approval"
        );
        assert!(!dir.path().join("note.txt.manual-2.part").exists());
    }

    #[test]
    fn completion_is_rejected_before_manual_accept() {
        let dir = tempdir().unwrap();
        let digest = sha256_hex(b"test");
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("manual-3", 4, &digest), "pc-b");
        fs::write(dir.path().join("note.txt.manual-3.part"), b"test").unwrap();
        assert!(mgr.handle_complete("manual-3").is_err());
        assert!(!dir.path().join("note.txt").exists());
    }

    #[test]
    fn chunk_beyond_declared_size_is_rejected() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("size-1", 4, "x"), "pc-b");
        let result = mgr.handle_chunk(FileChunk {
            transfer_id: "size-1".into(),
            offset: 8,
            data: b"test".to_vec(),
            last: true,
        });
        assert!(result.is_err(), "chunks must stay inside the declared size");
    }

    #[test]
    fn completion_requires_actual_file_size_to_match_declared_size() {
        let dir = tempdir().unwrap();
        let digest = sha256_hex(b"ab");
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("size-2", 4, &digest), "pc-b");
        mgr.handle_chunk(FileChunk {
            transfer_id: "size-2".into(),
            offset: 0,
            data: b"ab".to_vec(),
            last: true,
        })
        .unwrap();
        let record = mgr.handle_complete("size-2").unwrap();
        assert_eq!(record.state, TransferState::Failed);
        assert!(!dir.path().join("note.txt").exists());
    }

    #[test]
    fn active_incoming_transfers_are_capped() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        for index in 0..MAX_INCOMING_TRANSFERS {
            let replies = mgr.handle_offer(offer_with_id(&format!("cap-{index}"), 4, "x"), "pc-b");
            assert!(
                replies.is_empty(),
                "offer {index} should be accepted for review"
            );
        }
        let replies = mgr.handle_offer(offer_with_id("cap-overflow", 4, "x"), "pc-b");
        assert!(
            matches!(
                replies.first(),
                Some(Message::FileTransferReject { reason: Some(reason), .. })
                    if reason.contains("too many")
            ),
            "extra offers must be rejected: {replies:?}"
        );
        assert!(!dir.path().join("note.txt.cap-overflow.part").exists());
    }

    #[test]
    fn disconnect_cleans_up_partial_files() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("disconnect-1", 8, "x"), "pc-b");
        mgr.handle_chunk(FileChunk {
            transfer_id: "disconnect-1".into(),
            offset: 0,
            data: b"part".to_vec(),
            last: false,
        })
        .unwrap();
        assert!(dir.path().join("note.txt.disconnect-1.part").exists());

        mgr.cleanup_disconnected_peer();

        assert!(!dir.path().join("note.txt.disconnect-1.part").exists());
        let record = mgr
            .history()
            .iter()
            .find(|r| r.transfer_id == "disconnect-1")
            .expect("history keeps the interrupted transfer");
        assert_eq!(record.state, TransferState::Cancelled);
    }

    #[test]
    fn ownership_queries_match_record_direction_and_peer() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("owned.txt");
        std::fs::write(&source, b"hello").unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );

        let (offer, _) = mgr.create_offer(&source, "pc-b").unwrap();
        assert!(mgr.owns_outgoing(&offer.transfer_id, "pc-b"));
        assert!(!mgr.owns_outgoing(&offer.transfer_id, "pc-c"));
        assert!(!mgr.owns_incoming(&offer.transfer_id, "pc-b"));

        mgr.handle_offer(offer_with_id("incoming-1", 4, "x"), "pc-c");
        assert!(mgr.owns_incoming("incoming-1", "pc-c"));
        assert!(!mgr.owns_incoming("incoming-1", "pc-b"));
        assert!(!mgr.owns_outgoing("incoming-1", "pc-c"));
    }

    #[test]
    fn duplicate_offer_id_is_rejected() {
        let dir = tempdir().unwrap();
        let source = dir.path().join("source.txt");
        std::fs::write(&source, b"hello").unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        let (offer, _) = mgr.create_offer(&source, "pc-b").unwrap();
        let duplicate = FileOffer {
            transfer_id: offer.transfer_id.clone(),
            from_device_id: "pc-c".into(),
            name: "hostile.txt".into(),
            size: 4,
            sha256: "x".into(),
            mime: None,
        };

        let replies = mgr.handle_offer(duplicate, "pc-c");

        assert!(
            matches!(replies.first(), Some(Message::FileTransferReject { .. })),
            "a reused active transfer id must be rejected: {replies:?}"
        );
        let record = mgr
            .history()
            .iter()
            .rev()
            .find(|entry| entry.transfer_id == offer.transfer_id)
            .expect("the original transfer must stay in history");
        assert_eq!(record.direction, TransferDirection::Outgoing);
        assert_eq!(record.peer_device_id, "pc-b");
        assert_eq!(record.state, TransferState::Offered);
    }

    #[test]
    fn fail_peer_transfers_is_scoped_to_that_peer() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("from-b", 4, "x"), "pc-b");
        mgr.handle_offer(offer_with_id("from-c", 4, "x"), "pc-c");
        mgr.accept("from-b").unwrap();
        mgr.accept("from-c").unwrap();

        let failed = mgr.fail_peer_transfers("pc-b");

        assert_eq!(failed.len(), 1);
        assert_eq!(failed[0].transfer_id, "from-b");
        assert_eq!(failed[0].state, TransferState::Cancelled);
        assert!(!dir.path().join("note.txt.from-b.part").exists());
        assert!(mgr.owns_incoming("from-c", "pc-c"));
        assert!(dir.path().join("note.txt.from-c.part").exists());
    }

    #[test]
    fn duplicate_identical_chunk_is_idempotent() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("dup-chunk", 8, "x"), "pc-b");
        mgr.accept("dup-chunk").unwrap();
        let chunk = mymouse_protocol::FileChunk {
            transfer_id: "dup-chunk".into(),
            offset: 0,
            data: vec![1, 2, 3, 4],
            last: false,
        };
        mgr.handle_chunk(chunk.clone()).unwrap();

        let duplicate = mgr
            .handle_chunk(chunk)
            .expect("an identical resend must not fail the transfer")
            .expect("an idempotent resend must still emit a record");
        assert_eq!(duplicate.bytes_transferred, 4);
        assert_eq!(duplicate.state, TransferState::InProgress);

        let conflicting = mymouse_protocol::FileChunk {
            transfer_id: "dup-chunk".into(),
            offset: 0,
            data: vec![9, 9, 9, 9],
            last: false,
        };
        assert!(mgr.handle_chunk(conflicting).is_err());
    }

    /// A `Read` implementation that legally returns one byte per call, like a
    /// pipe or a partially available network-backed reader.
    struct OneByteReader {
        bytes: Vec<u8>,
        pos: usize,
    }

    impl Read for OneByteReader {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            if buf.is_empty() || self.pos >= self.bytes.len() {
                return Ok(0);
            }
            buf[0] = self.bytes[self.pos];
            self.pos += 1;
            Ok(1)
        }
    }

    #[test]
    fn duplicate_chunk_replay_tolerates_short_reads() {
        let mut identical = OneByteReader {
            bytes: vec![1, 2, 3, 4],
            pos: 0,
        };
        assert!(
            replayed_chunk_matches(&mut identical, &[1, 2, 3, 4]).unwrap(),
            "a legal short read of matching bytes must not be treated as a conflict"
        );

        let mut conflicting = OneByteReader {
            bytes: vec![1, 2, 9, 4],
            pos: 0,
        };
        assert!(!replayed_chunk_matches(&mut conflicting, &[1, 2, 3, 4]).unwrap());

        let mut truncated = OneByteReader {
            bytes: vec![1, 2],
            pos: 0,
        };
        assert!(
            !replayed_chunk_matches(&mut truncated, &[1, 2, 3, 4]).unwrap(),
            "genuinely truncated stored bytes must still be a conflict"
        );
    }

    // ---- Regression: defect 1 — handle_complete removes the entry before
    // fallible I/O. On any io error the `.part` file must not leak, a Failed
    // record must be pushed, the entry removed only after success, and
    // mark_failed must still be safe to call afterwards.
    #[test]
    fn handle_complete_on_io_error_removes_part_pushes_failed_and_removes_entry() {
        let dir = tempdir().unwrap();
        let digest = sha256_hex(b"ab");
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("io-1", 2, &digest), "pc-b");
        mgr.handle_chunk(FileChunk {
            transfer_id: "io-1".into(),
            offset: 0,
            data: b"ab".to_vec(),
            last: true,
        })
        .unwrap();
        let part = dir.path().join("note.txt.io-1.part");
        assert!(part.exists(), "accepted transfer must have a .part file");

        // Remove the .part out from under the transfer so fs::metadata inside
        // handle_complete hits an io error after any entry handling.
        fs::remove_file(&part).unwrap();

        let result = mgr.handle_complete("io-1");
        assert!(result.is_err(), "io error must propagate, got {result:?}");
        assert!(!part.exists(), "no .part file may leak on an error path");
        assert!(
            !mgr.owns_incoming("io-1", "pc-b"),
            "the incoming entry must not remain active after a failed completion"
        );
        let failed = mgr
            .history()
            .iter()
            .find(|r| r.transfer_id == "io-1" && r.state == TransferState::Failed)
            .expect("a Failed record must be pushed on every error path");
        assert!(
            failed.message.is_some(),
            "Failed record should carry the error"
        );
        assert!(
            !dir.path().join("note.txt").exists(),
            "no final output may appear on a failed completion"
        );
        // Cleanup must leave mark_failed able to operate safely on the record.
        let recovered = mgr
            .mark_failed("io-1", "late")
            .expect("history fallback must find the record");
        assert_eq!(recovered.state, TransferState::Failed);
    }

    // ---- Regression: defect 2 — reject() removes incoming but never deletes
    // the `.part` file, and always emits FileTransferReject even when nothing
    // was removed.
    #[test]
    fn reject_deletes_part_file_and_only_replies_when_something_was_removed() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        mgr.handle_offer(offer_with_id("reject-1", 8, "x"), "pc-b");
        mgr.handle_chunk(FileChunk {
            transfer_id: "reject-1".into(),
            offset: 0,
            data: b"part".to_vec(),
            last: false,
        })
        .unwrap();
        let part = dir.path().join("note.txt.reject-1.part");
        assert!(part.exists(), "partial file should exist before reject");

        let replies = mgr.reject("reject-1", Some("no".into()));
        assert!(
            matches!(replies.first(), Some(Message::FileTransferReject { .. })),
            "rejecting an active incoming transfer must send FileTransferReject"
        );
        assert!(!part.exists(), "reject must delete the partial .part file");
        assert!(!mgr.owns_incoming("reject-1", "pc-b"));

        let again = mgr.reject("reject-1", Some("no".into()));
        assert!(
            again.is_empty(),
            "FileTransferReject must only be sent when something was actually removed, got {again:?}"
        );
    }

    // ---- Regression: defect 3 — auto-accept error path leaves `incoming`
    // inserted (leaks a slot) and any partial `.part` on disk.
    #[test]
    fn auto_accept_failure_removes_incoming_and_partial_part() {
        let dir = tempdir().unwrap();
        let mut mgr = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024,
            },
        );
        // Pre-plant the predictable part path so accept()'s create_new fails.
        let part = dir.path().join("note.txt.pre-1.part");
        fs::write(&part, b"").unwrap();

        let replies = mgr.handle_offer(offer_with_id("pre-1", 4, "x"), "pc-b");

        assert!(
            matches!(replies.first(), Some(Message::FileTransferReject { .. })),
            "failed auto-accept must send FileTransferReject, got {replies:?}"
        );
        assert!(
            !mgr.owns_incoming("pre-1", "pc-b"),
            "a failed auto-accept must not leak an incoming slot"
        );
        assert!(
            !part.exists(),
            "a failed auto-accept must remove any partial .part file"
        );
    }

    // ---- Regression: defect 4 — handle_accept has no state==Offered guard,
    // so a duplicate FileTransferAccept starts a second next_chunks pump and
    // duplicates/out-of-orders chunks.
    #[test]
    fn duplicate_accept_is_rejected_unless_state_is_offered() {
        let dir = tempdir().unwrap();
        let src = dir.path().join("accept.bin");
        fs::write(&src, b"hello world").unwrap();

        let mut sender = FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: true,
                save_dir: dir.path().to_string_lossy().to_string(),
                max_transfer_bytes: 1024 * 1024,
            },
        );
        let (offer, _) = sender.create_offer(&src, "pc-b").unwrap();
        let transfer_id = offer.transfer_id.clone();

        let first = sender.handle_accept(&transfer_id).unwrap();
        assert!(
            first
                .iter()
                .any(|m| matches!(m, Message::FileTransferChunk(_))),
            "first accept must start the chunk pump"
        );

        let second = sender.handle_accept(&transfer_id);
        assert!(
            second.is_err(),
            "a duplicate FileTransferAccept must be rejected unless state is Offered, got {second:?}"
        );

        // No second pump: the next chunk must continue from the first pump's
        // offset, not restart or duplicate earlier output.
        let next = sender.next_chunks(&transfer_id, 4).unwrap_or_default();
        let offsets: Vec<u64> = next
            .iter()
            .filter_map(|m| match m {
                Message::FileTransferChunk(c) => Some(c.offset),
                _ => None,
            })
            .collect();
        for offset in &offsets {
            assert!(
                *offset >= 4,
                "duplicate accept must not re-emit earlier chunks, saw offset {offset}"
            );
        }
    }

    // ===================== D-18: outgoing cancel + history persist =====================

    fn manager_with_save_dir(dir: &Path) -> FileTransferManager {
        FileTransferManager::new(
            "pc-a",
            FileTransferSettings {
                auto_accept: false,
                save_dir: dir.to_string_lossy().to_string(),
                max_transfer_bytes: 1024 * 1024,
            },
        )
    }

    fn source_file(dir: &Path) -> PathBuf {
        let src = dir.join("src.bin");
        std::fs::write(&src, b"hello d18").unwrap();
        src
    }

    #[test]
    fn cancel_outgoing_marks_history_and_returns_the_peer_message() {
        let dir = tempdir().unwrap();
        let mut mgr = manager_with_save_dir(dir.path());
        let (offer, _) = mgr.create_offer(&source_file(dir.path()), "pc-b").unwrap();

        let (record, messages) = mgr
            .cancel(&offer.transfer_id, Some("cancelled by user".into()))
            .expect("an active outgoing transfer must be cancellable");

        assert_eq!(record.state, TransferState::Cancelled);
        assert_eq!(record.direction, TransferDirection::Outgoing);
        assert_eq!(record.message.as_deref(), Some("cancelled by user"));
        assert_eq!(messages.len(), 1);
        assert!(
            matches!(
                &messages[0],
                Message::FileTransferCancel { transfer_id, reason }
                    if transfer_id == &offer.transfer_id && reason.as_deref() == Some("cancelled by user")
            ),
            "the peer must be told with the same id and reason, got {:?}",
            messages[0]
        );
        let stored = mgr
            .history()
            .iter()
            .find(|r| r.transfer_id == offer.transfer_id)
            .expect("cancelled transfer stays in history");
        assert_eq!(stored.state, TransferState::Cancelled);

        // Terminal: a second cancel must be a no-op, never double-report.
        assert!(
            mgr.cancel(&offer.transfer_id, None).is_none(),
            "an already-cancelled transfer must not be cancellable again"
        );
    }

    #[test]
    fn history_survives_restart_and_in_flight_records_load_as_failed() {
        let dir = tempdir().unwrap();
        let history_path = dir.path().join("transfer_history.json");

        // Run 1: one cancelled (terminal) transfer and one still offered.
        let mut mgr1 = manager_with_save_dir(dir.path());
        mgr1.set_history_path(history_path.clone());
        let (terminal, _) = mgr1.create_offer(&source_file(dir.path()), "pc-b").unwrap();
        mgr1.cancel(&terminal.transfer_id, None).unwrap();
        let src2 = dir.path().join("src2.bin");
        std::fs::write(&src2, b"second").unwrap();
        let (in_flight, _) = mgr1.create_offer(&src2, "pc-b").unwrap();
        drop(mgr1);
        assert!(
            history_path.is_file(),
            "the state transition must have been persisted to disk"
        );

        // Run 2: a fresh manager (same as a process restart) reloads both.
        let mut mgr2 = manager_with_save_dir(dir.path());
        mgr2.set_history_path(history_path);

        let terminal_record = mgr2
            .history()
            .iter()
            .find(|r| r.transfer_id == terminal.transfer_id)
            .expect("terminal record must survive the restart");
        assert_eq!(
            terminal_record.state,
            TransferState::Cancelled,
            "terminal states load unchanged"
        );

        let stale = mgr2
            .history()
            .iter()
            .find(|r| r.transfer_id == in_flight.transfer_id)
            .expect("in-flight record must survive the restart");
        assert_eq!(
            stale.state,
            TransferState::Failed,
            "an offer whose pump died with the process must not load as still active"
        );
        assert_eq!(stale.message.as_deref(), Some("interrupted by restart"));
    }

    #[test]
    fn corrupt_history_file_starts_empty_without_panicking() {
        let dir = tempdir().unwrap();
        let history_path = dir.path().join("transfer_history.json");
        std::fs::write(&history_path, b"{not json at all").unwrap();

        let mut mgr = manager_with_save_dir(dir.path());
        mgr.set_history_path(history_path.clone());

        assert!(
            mgr.history().is_empty(),
            "a corrupt file must not poison memory with partial records"
        );
        // The path stays attached, so the next transition rewrites it cleanly.
        let (offer, _) = mgr.create_offer(&source_file(dir.path()), "pc-b").unwrap();
        mgr.cancel(&offer.transfer_id, None).unwrap();
        let rewritten = std::fs::read_to_string(&history_path).unwrap();
        assert!(
            rewritten.contains(&offer.transfer_id),
            "the corrupt file must be replaced by valid content, got: {rewritten}"
        );
    }
}
