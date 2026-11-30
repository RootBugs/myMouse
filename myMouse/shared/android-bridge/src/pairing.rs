use crate::transport::{constant_time_eq, is_hex_fingerprint, is_valid_id};
use rand::Rng;
use std::time::{Duration, Instant};

/// One-time pairing-code lifetime. Mirrors backend `PairSession` `CODE_TTL`.
pub const CODE_TTL: Duration = Duration::from_secs(300);

/// Generate a 6-digit pairing code.
pub fn generate_pairing_code() -> String {
    let value: u32 = rand::rng().random_range(0..1_000_000);
    format!("{value:06}")
}

/// Build the QR/deep-link URI for a pairing session.
pub fn pairing_uri(code: &str, peer_id: &str) -> String {
    format!("mymouse://pair?code={code}&id={peer_id}")
}

/// Parse a pairing URI of the form `mymouse://pair?code=XXXXXX&id=...`.
pub fn parse_pairing_uri(uri: &str) -> Option<ParsedPairingUri> {
    let rest = uri.strip_prefix("mymouse://pair?")?;
    let mut code = None;
    let mut id = None;
    for part in rest.split('&') {
        let (k, v) = part.split_once('=')?;
        match k {
            "code" => code = Some(v.to_string()),
            "id" => id = Some(v.to_string()),
            _ => {}
        }
    }
    Some(ParsedPairingUri {
        code: code?,
        peer_id: id?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPairingUri {
    pub code: String,
    pub peer_id: String,
}

/// In-memory pairing session state, aligned with backend `PairSession`.
///
/// C2 contract (mirrors `backend/src/pairing.rs::PairSession`, read-only):
/// * A pairing code is bound to ONE joining device before it can be approved.
/// * `matches` uses a constant-time comparison and stops matching once the
///   one-time session is consumed or expires (TTL `CODE_TTL` = 300s).
/// * `bind_peer` binds the joining peer id AND its TLS client-certificate
///   SHA-256 fingerprint; rebinding to a different identity is refused and
///   rebinding to the same identity is idempotent. Peer ids are validated
///   (`is_valid_id`) and fingerprints must be 64-hex; stored fingerprints are
///   lowercased; an approved/consumed/expired session cannot be (re)bound.
/// * `approve` (host `approvePairing`) requires a bound peer + fingerprint and
///   rejects approval of an already-approved/consumed/expired session. The
///   code remains matchable after approval so the bound peer can present it
///   once for `PairApprove`.
/// * `consume` is the one-time acknowledgement: requires `approved`, rejects
///   re-consumption, and stops `matches`.
/// * No self-grant: nothing here grants trust by itself; persistence of trust
///   is handled separately by the host.
///
/// The Android app keeps one active session while displaying/scanning a code.
#[derive(Debug)]
pub struct PairingSession {
    code: String,
    peer_id: String,
    peer_name: String,
    expected_peer_id: Option<String>,
    expected_fingerprint: Option<String>,
    expires_at: Instant,
    approved: bool,
    consumed: bool,
}

impl PairingSession {
    pub fn new(peer_id: String, peer_name: String) -> Self {
        Self {
            code: generate_pairing_code(),
            peer_id,
            peer_name,
            expected_peer_id: None,
            expected_fingerprint: None,
            expires_at: Instant::now() + CODE_TTL,
            approved: false,
            consumed: false,
        }
    }

    pub fn code(&self) -> String {
        self.code.clone()
    }

    pub fn peer_id(&self) -> String {
        self.peer_id.clone()
    }

    pub fn peer_name(&self) -> String {
        self.peer_name.clone()
    }

    /// `mymouse://pair?code=...&id=...` — the host `pairingUri` output.
    pub fn pairing_uri(&self) -> String {
        pairing_uri(&self.code, &self.peer_id)
    }

    /// Backwards-compatible alias for `pairing_uri`.
    pub fn uri(&self) -> String {
        self.pairing_uri()
    }

    pub fn is_expired(&self) -> bool {
        Instant::now() >= self.expires_at
    }

    /// The code remains matchable after approval so the approved peer can
    /// present it and receive `PairApprove`. It stops matching only when the
    /// one-time session is consumed or expires. Comparison is constant-time.
    pub fn matches(&self, code: &str) -> bool {
        !self.consumed && !self.is_expired() && constant_time_eq(code, &self.code)
    }

    /// Bind the session to the one joining device that may use its code, bound
    /// to that device's TLS client-certificate SHA-256 fingerprint. Rebinding
    /// to a different identity is refused so a UI race cannot redirect
    /// approval. `peer_device_id` must be a valid id and `fingerprint` must be
    /// 64 hex characters; the stored fingerprint is lowercased. Backend parity:
    /// `PairSession::bind_peer`.
    pub fn bind_peer(&mut self, peer_device_id: &str, fingerprint: &str) -> bool {
        if self.consumed || self.approved || self.is_expired() {
            return false;
        }
        if !is_valid_id(peer_device_id) || !is_hex_fingerprint(fingerprint) {
            return false;
        }
        let fingerprint = fingerprint.to_ascii_lowercase();
        if self
            .expected_peer_id
            .as_deref()
            .is_some_and(|bound| bound != peer_device_id)
        {
            return false;
        }
        if self
            .expected_fingerprint
            .as_deref()
            .is_some_and(|bound| !constant_time_eq(bound, &fingerprint))
        {
            return false;
        }
        self.expected_peer_id = Some(peer_device_id.to_string());
        self.expected_fingerprint = Some(fingerprint);
        true
    }

    pub fn bound_peer_id(&self) -> Option<&str> {
        self.expected_peer_id.as_deref()
    }

    pub fn bound_fingerprint(&self) -> Option<&str> {
        self.expected_fingerprint.as_deref()
    }

    /// True only when BOTH the joining peer id AND its client-certificate
    /// fingerprint match what was bound. Fingerprint comparison is
    /// constant-time (bound value is stored lowercase; input is lowercased).
    pub fn is_bound_to(&self, peer_device_id: &str, fingerprint: &str) -> bool {
        let peer_matches = self
            .expected_peer_id
            .as_deref()
            .is_some_and(|bound| constant_time_eq(bound, peer_device_id));
        let fp_matches = self
            .expected_fingerprint
            .as_deref()
            .is_some_and(|bound| constant_time_eq(&fingerprint.to_ascii_lowercase(), bound));
        peer_matches && fp_matches
    }

    /// Approve (host `approvePairing`). Requires a bound peer + client-cert
    /// fingerprint, rejects an already-approved/consumed/expired session.
    /// Does NOT grant trust by itself; the host grants trust separately.
    pub fn approve(&mut self) -> bool {
        if self.consumed
            || self.approved
            || self.is_expired()
            || self.expected_peer_id.is_none()
            || self.expected_fingerprint.is_none()
        {
            return false;
        }
        self.approved = true;
        true
    }

    /// Convenience mirroring code-then-approve: approve only when `code`
    /// matches (constant-time, unexpired, unconsumed) AND a peer+fingerprint
    /// is bound. C2: no approval on code match alone (no self-grant).
    pub fn approve_with_code(&mut self, code: &str) -> bool {
        if self.matches(code) {
            self.approve()
        } else {
            false
        }
    }

    pub fn approved(&self) -> bool {
        self.approved
    }

    /// One-time acknowledgement after `approve`. Requires `approved`, rejects
    /// re-consumption and expired sessions; stops `matches` once consumed.
    pub fn consume(&mut self) -> bool {
        if self.consumed || !self.approved || self.is_expired() {
            return false;
        }
        self.consumed = true;
        true
    }

    pub fn consumed(&self) -> bool {
        self.consumed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint() -> String {
        "a".repeat(64)
    }

    #[test]
    fn code_is_six_digits() {
        let code = generate_pairing_code();
        assert_eq!(code.len(), 6);
        assert!(code.chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn uri_round_trip() {
        let uri = pairing_uri("123456", "dev-1");
        let parsed = parse_pairing_uri(&uri).unwrap();
        assert_eq!(parsed.code, "123456");
        assert_eq!(parsed.peer_id, "dev-1");
    }

    #[test]
    fn session_approves_matching_code() {
        let mut session = PairingSession::new("dev-1".into(), "Phone".into());
        let code = session.code();
        assert!(session.bind_peer("dev-1", &fingerprint()));
        assert!(session.approve_with_code(&code));
        assert!(session.approved());
    }

    /// C2: align with backend `PairSession`. A pairing session must NOT be
    /// approvable on code match alone; the joining peer AND its TLS
    /// client-certificate fingerprint must be bound first (peer+fp bind).
    #[test]
    fn approval_requires_bound_peer_and_client_cert_fingerprint() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        let code = session.code();
        assert!(
            !session.approve_with_code(&code),
            "C2: an unbound session must not be approvable on code match alone (no self-grant)"
        );
    }

    #[test]
    fn session_binds_peer_and_client_cert_fingerprint() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        let fp = fingerprint();
        assert!(session.bind_peer("dev-1", &fp));
        assert_eq!(session.bound_peer_id(), Some("dev-1"));
        assert_eq!(session.bound_fingerprint(), Some(fp.as_str()));
        // Fingerprint matching is case-insensitive on input, constant-time.
        assert!(session.is_bound_to("dev-1", &fp.to_ascii_uppercase()));
        assert!(!session.is_bound_to("dev-1", &"b".repeat(64)));
        assert!(!session.is_bound_to("dev-2", &fp));
        assert!(!session.is_bound_to("dev-1", "not-hex"));
        // Rebinding to a different identity is refused; same identity idempotent.
        assert!(
            !session.bind_peer("dev-2", &fp),
            "a session must not be redirected to another peer"
        );
        assert!(
            !session.bind_peer("dev-1", &"b".repeat(64)),
            "a session must not be redirected to another certificate"
        );
        assert!(
            session.bind_peer("dev-1", &fp.to_ascii_uppercase()),
            "rebinding to the same peer is idempotent"
        );
    }

    #[test]
    fn bind_peer_validates_id_and_fingerprint_and_rejects_invalid() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        let fp = fingerprint();
        assert!(!session.bind_peer("", &fp));
        assert!(!session.bind_peer("bad id with spaces", &fp));
        assert!(
            !session.bind_peer("dev-1", "zz"),
            "fingerprint must be 64 hex chars"
        );
        assert!(!session.bind_peer("dev-1", &"a".repeat(63)));
        assert!(!session.bind_peer("dev-1", &"g".repeat(64)));
        assert!(session.bind_peer("dev-1", &fp.to_ascii_uppercase()));
        assert_eq!(
            session.bound_fingerprint(),
            Some(fp.as_str()),
            "stored fingerprint is lowercased"
        );
    }

    #[test]
    fn approval_requires_a_bound_peer() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        assert!(
            !session.approve(),
            "an unbound session must not be approvable"
        );
        assert!(session.bind_peer("dev-1", &fingerprint()));
        assert!(session.approve());
        assert!(session.approved());
    }

    #[test]
    fn wrong_code_is_rejected() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        let code = session.code();
        let wrong = format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
        assert!(session.bind_peer("dev-1", &fingerprint()));
        assert!(session.matches(&code));
        assert!(!session.matches(&wrong), "unrelated code must be rejected");
        assert!(!session.matches(""), "empty code must be rejected");
        assert!(
            !session.approve_with_code(&wrong),
            "wrong code must not approve"
        );
        assert!(!session.approved());
    }

    #[test]
    fn consumed_session_is_single_use_and_stops_matching() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        let code = session.code();
        assert!(session.bind_peer("dev-1", &fingerprint()));
        assert!(session.matches(&code));
        assert!(session.approve());
        assert!(session.approved());
        // An approved session still accepts its code once for acknowledgement.
        assert!(
            session.matches(&code),
            "an approved session still accepts its code once for acknowledgement"
        );
        assert!(
            session.consume(),
            "bound approved session can be consumed once"
        );
        assert!(
            !session.matches(&code),
            "a consumed session must not match again"
        );
        assert!(
            !session.consume(),
            "a pairing session cannot be acknowledged twice"
        );
        assert!(
            !session.approve(),
            "a consumed session cannot be approved again"
        );
        assert!(
            !session.bind_peer("dev-1", &fingerprint()),
            "a consumed session cannot be (re)bound"
        );
    }

    #[test]
    fn consume_requires_approval() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        assert!(session.bind_peer("dev-1", &fingerprint()));
        assert!(
            !session.consume(),
            "an unapproved session cannot be consumed"
        );
    }

    #[test]
    fn pairing_session_expires_after_ttl() {
        let mut session = PairingSession::new("host".into(), "Host".into());
        let code = session.code();
        assert!(session.bind_peer("dev-1", &fingerprint()));
        // Force expiry (TTL is `CODE_TTL`, 300s).
        session.expires_at = Instant::now() - Duration::from_secs(1);
        assert!(session.is_expired());
        assert!(!session.matches(&code), "an expired session must not match");
        assert!(
            !session.bind_peer("dev-1", &fingerprint()),
            "an expired session cannot be bound"
        );
        assert!(!session.approve(), "an expired session cannot be approved");
        assert!(!session.consume(), "an expired session cannot be consumed");
    }

    #[test]
    fn code_matching_is_constant_time() {
        // Same-length wrong codes are rejected just like short/long ones;
        // the comparison never short-circuits on first differing byte.
        let mut session = PairingSession::new("host".into(), "Host".into());
        let code = session.code();
        assert!(session.bind_peer("dev-1", &fingerprint()));
        let mut wrong_same_len = code.clone();
        let last = wrong_same_len.pop().unwrap();
        wrong_same_len.push(if last == '0' { '1' } else { '0' });
        assert_eq!(wrong_same_len.len(), code.len());
        assert!(!session.matches(&wrong_same_len));
        assert!(
            !session.matches(&format!("{code}0")),
            "length mismatch rejected"
        );
        assert!(session.matches(&code));
    }
}
