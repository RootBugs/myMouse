use crate::trust::is_valid_id;
use rand::Rng;
use std::time::{Duration, Instant};

const CODE_TTL: Duration = Duration::from_secs(300);

/// Constant-time equality for equal-length byte strings; a length mismatch
/// returns `false`. Never short-circuits on the first differing byte, so a
/// pairing-code or certificate-fingerprint comparison does not leak a
/// prefix-match timing signal. Mirrors shared `transport::constant_time_eq`
/// (`shared/android-bridge`, backend C2 parity).
pub(crate) fn constant_time_eq(a: &str, b: &str) -> bool {
    let a = a.as_bytes();
    let b = b.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn generate_code() -> String {
    let value: u32 = rand::rng().random_range(0..1_000_000);
    format!("{value:06}")
}

/// A pairing code is bound to one joining device before it can be approved.
/// Approval records explicit user consent; consuming the session records that
/// the bound peer actually presented the code and received its acknowledgement.
pub struct PairSession {
    code: String,
    /// Local device ID advertised in the pairing URI.
    peer_id: String,
    expected_peer_id: Option<String>,
    expected_fingerprint: Option<String>,
    expires_at: Instant,
    approved: bool,
    consumed: bool,
}

impl PairSession {
    pub fn new(peer_id: &str) -> Self {
        Self {
            code: generate_code(),
            peer_id: peer_id.to_string(),
            expected_peer_id: None,
            expected_fingerprint: None,
            expires_at: Instant::now() + CODE_TTL,
            approved: false,
            consumed: false,
        }
    }

    pub fn pairing_uri(&self) -> String {
        format!("mymouse://pair?code={}&id={}", self.code, self.peer_id)
    }

    /// The code remains matchable after approval so the approved peer can
    /// present it and receive `PairApprove`. It stops matching only when the
    /// one-time session is consumed or expires. The secret code is compared in
    /// constant time; the comparison is never short-circuited. (Parity with
    /// shared `PairingSession::matches`.)
    pub fn matches(&self, code: &str) -> bool {
        let code_matches = constant_time_eq(&self.code, code);
        let not_consumed = !self.consumed;
        let not_expired = self.expires_at > Instant::now();
        not_consumed && not_expired && code_matches
    }

    /// Bind the session to the one device that may use its code. Rebinding to
    /// a different identity is refused so a UI race cannot redirect approval.
    pub fn bind_peer(&mut self, peer_device_id: &str, fingerprint: &str) -> bool {
        if self.consumed || self.approved || self.expires_at <= Instant::now() {
            return false;
        }
        if !is_valid_id(peer_device_id) || !crate::is_hex_fingerprint(fingerprint) {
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
            .is_some_and(|bound| !bound.eq_ignore_ascii_case(&fingerprint))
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

    /// True only when BOTH the exact bound peer id AND the bound
    /// client-certificate fingerprint match. Peer id and fingerprint are
    /// compared in constant time; the bound fingerprint is stored lowercase and
    /// input hex case is normalized without `eq_ignore_ascii_case`. No partial
    /// match and no early exit. (Parity with shared `PairingSession::is_bound_to`.)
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

    pub fn approve(&mut self) -> bool {
        if self.consumed
            || self.approved
            || self.expires_at <= Instant::now()
            || self.expected_peer_id.is_none()
            || self.expected_fingerprint.is_none()
        {
            return false;
        }
        self.approved = true;
        true
    }

    pub fn consume(&mut self) -> bool {
        if self.consumed || !self.approved || self.expires_at <= Instant::now() {
            return false;
        }
        self.consumed = true;
        true
    }

    pub fn approved(&self) -> bool {
        self.approved
    }

    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn peer_id(&self) -> &str {
        &self.peer_id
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
        let code = generate_code();
        assert_eq!(code.len(), 6);
        assert!(code.chars().all(|c| c.is_ascii_digit()));
    }

    #[test]
    fn bind_peer_accepts_only_one_identity() {
        let mut session = PairSession::new("pc-a");
        let fp = fingerprint();
        assert!(session.bind_peer("pc-b", &fp));
        assert_eq!(session.bound_peer_id(), Some("pc-b"));
        assert_eq!(session.bound_fingerprint(), Some(fp.as_str()));
        assert!(session.is_bound_to("pc-b", &fp.to_ascii_uppercase()));
        assert!(
            !session.bind_peer("pc-c", &fp),
            "a session must not be redirected to another peer"
        );
        assert!(
            !session.bind_peer("pc-b", &"b".repeat(64)),
            "a session must not be redirected to another certificate"
        );
        assert!(
            session.bind_peer("pc-b", &fp),
            "rebinding to the same peer is idempotent"
        );
    }

    #[test]
    fn session_requires_exact_code_and_is_single_use() {
        let mut session = PairSession::new("pc-b");
        assert!(session.bind_peer("pc-c", &fingerprint()));
        let code = session.code.clone();
        let wrong = format!("{:06}", (code.parse::<u32>().unwrap() + 1) % 1_000_000);
        assert!(session.matches(&code));
        assert!(!session.matches(&wrong), "unrelated code must be rejected");
        assert!(session.approve());
        assert!(session.approved());
        assert!(
            session.matches(&code),
            "an approved session still accepts its code once for acknowledgement"
        );
        assert!(session.consume());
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
    }

    #[test]
    fn approval_requires_a_bound_peer() {
        let mut session = PairSession::new("pc-a");
        assert!(
            !session.approve(),
            "an unbound session must not be approvable"
        );
        assert!(session.bind_peer("pc-b", &fingerprint()));
        assert!(session.approve());
    }

    // ---- C2 constant-time hardening (parity with shared/android-bridge) ----

    /// Known-answer vectors for the constant-time comparison helper. Mirrors
    /// shared `transport::constant_time_eq`. Equal length never short-circuits
    /// on the first differing byte; a length mismatch returns `false`.
    #[test]
    fn constant_time_eq_matches_known_vectors() {
        assert!(constant_time_eq("123456", "123456"));
        assert!(!constant_time_eq("123456", "123457"));
        assert!(!constant_time_eq("123456", "12345")); // short length mismatch
        assert!(!constant_time_eq("123456", "1234560")); // long length mismatch
        assert!(!constant_time_eq("", "0"));
        assert!(constant_time_eq("", ""));
        let hex = "a".repeat(64);
        assert!(constant_time_eq(&hex, &hex));
        assert!(!constant_time_eq(&hex, &"b".repeat(64)));
    }

    /// A wrong pairing code is rejected no matter WHERE it differs, not only
    /// at the first differing byte; length mismatches are rejected. `matches`
    /// never short-circuits its code comparison.
    #[test]
    fn matches_rejects_wrong_code_in_any_position_constant_time() {
        let session = PairSession::new("pc-a");
        let code = session.code.clone();

        let mut first_byte = code.clone();
        first_byte.replace_range(0..1, if code.starts_with('0') { "1" } else { "0" });
        let mut last_byte = code.clone();
        last_byte.replace_range(
            code.len() - 1..code.len(),
            if code.ends_with('0') { "1" } else { "0" },
        );

        assert!(
            !session.matches(&first_byte),
            "differing first byte rejected"
        );
        assert!(!session.matches(&last_byte), "differing last byte rejected");
        assert!(
            !session.matches(&format!("{code}0")),
            "trailing byte rejected"
        );
        assert!(!session.matches(&code[1..]), "short length rejected");
        assert!(!session.matches(""), "empty code rejected");
        assert!(session.matches(&code), "exact code accepted");
    }

    /// `is_bound_to` matches BOTH the exact bound peer id AND the bound
    /// client-certificate fingerprint in constant time; ASCII case on hex is
    /// normalized without `eq_ignore_ascii_case`, and no partial match passes.
    #[test]
    fn is_bound_to_requires_exact_identity_constant_time() {
        let mut session = PairSession::new("pc-a");
        let fp = fingerprint();
        assert!(session.bind_peer("pc-b", &fp));

        assert!(
            session.is_bound_to("pc-b", &fp),
            "exact bound identity accepted"
        );
        assert!(
            session.is_bound_to("pc-b", &fp.to_ascii_uppercase()),
            "hex fingerprint input is case-normalized, constant-time"
        );

        // Differing first / last fingerprint byte rejected.
        let mut first = fp.clone();
        first.replace_range(0..1, "b");
        let mut last = fp.clone();
        last.replace_range(fp.len() - 1..fp.len(), "b");
        assert!(
            !session.is_bound_to("pc-b", &first),
            "differing first byte rejected"
        );
        assert!(
            !session.is_bound_to("pc-b", &last),
            "differing last byte rejected"
        );

        // Fingerprint length mismatch rejected.
        assert!(!session.is_bound_to("pc-b", &"a".repeat(63)));
        assert!(!session.is_bound_to("pc-b", &"a".repeat(65)));

        // Peer id must match exactly, constant-time, no partial match.
        assert!(!session.is_bound_to("pc-c", &fp));
        assert!(
            !session.is_bound_to("PC-B", &fp),
            "peer id match is case-sensitive"
        );
        assert!(!session.is_bound_to("pc-", &fp));
        assert!(!session.is_bound_to("pc-bb", &fp));
        assert!(!session.is_bound_to("pc-b", "not-a-fingerprint"));

        // Unbound session never matches.
        let unbound = PairSession::new("pc-a");
        assert!(!unbound.is_bound_to("pc-b", &fp));
    }

    /// Structural guarantee: `matches` and `is_bound_to` compare secrets with
    /// `constant_time_eq` and never use early-exit `==` or
    /// `eq_ignore_ascii_case`. (Constant-time timing cannot be observed from
    /// safe behavioral tests; this pins the implementation.)
    #[test]
    fn matches_and_is_bound_to_use_constant_time_comparison() {
        let source = include_str!("pairing.rs");

        let matches_src = source
            .split("pub fn matches")
            .nth(1)
            .and_then(|rest| rest.split("pub fn bind_peer").next())
            .expect("matches body");
        assert!(
            matches_src.contains("constant_time_eq"),
            "matches must compare the pairing code in constant time"
        );
        assert!(
            !matches_src.contains("eq_ignore_ascii_case"),
            "matches must not use eq_ignore_ascii_case on the secret code"
        );
        assert!(
            !matches_src.contains("self.code == code"),
            "matches must not use early-exit == on the secret code"
        );

        let bound_src = source
            .split("pub fn is_bound_to")
            .nth(1)
            .and_then(|rest| rest.split("pub fn approve").next())
            .expect("is_bound_to body");
        assert!(
            bound_src.contains("constant_time_eq"),
            "is_bound_to must compare peer id and fingerprint in constant time"
        );
        assert!(
            !bound_src.contains("eq_ignore_ascii_case"),
            "is_bound_to must not use eq_ignore_ascii_case on secrets"
        );
        assert!(
            !bound_src.contains("== Some("),
            "is_bound_to must not use early-exit == on the bound peer id"
        );
    }
}
