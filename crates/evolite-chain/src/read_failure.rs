//! BUG-345 r1 (Should): one reading of a Platform failure for every screen and the journal.
//! Every failure reaches the core as text: the error's `{:?}` form (App Connect's reads) or its
//! `Display` (the token search, writes). Before, the token search and App Connect each looked
//! for their own words in it, and one error could be «not read» on one screen and «newer» on
//! another. Now both take [`ReadFailure::of`].

/// What a Platform failure was, by its text (either form). Nothing of the text is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    /// The network runs a protocol newer than this build knows (the SDK says so only once a
    /// proved answer showed it): update evolite.
    NewerProtocol { network: u32, known: u32 },
    /// Platform answered and evolite could not take the answer: a protocol, decoding, version
    /// or proof error — perhaps a format newer than this build.
    NotRead,
    /// Not asked: the masternode lists are not in yet ([`crate::chain::NOT_READY`]).
    NotReady,
    /// No node left to ask.
    NoNodes,
    /// No answer in time.
    TimedOut,
    /// Anything else: a node that did not answer, a refusal.
    Other,
}

impl ReadFailure {
    /// The failure in `text`, the error's `{:?}` form or its `Display`.
    pub fn of(text: &str) -> Self {
        if let Some((network, known)) = newer(text) {
            return ReadFailure::NewerProtocol { network, known };
        }
        if text == crate::chain::NOT_READY {
            return ReadFailure::NotReady;
        }
        if text == "no nodes" {
            return ReadFailure::NoNodes;
        }
        // The type names first (BUG-323 r1): a decoding error is not a timeout whatever its
        // words.
        let names = evolite_common::diag::error_kind_of_debug(text);
        let lower = text.to_lowercase();
        if names.split('/').any(|name| {
            ["Protocol", "Decod", "Version", "Proof"]
                .iter()
                .any(|w| name.contains(w))
        }) || ["proof", "decod", "deserializ"]
            .iter()
            .any(|w| lower.contains(w))
        {
            return ReadFailure::NotRead;
        }
        if ["timed out", "timeout", "deadline"]
            .iter()
            .any(|w| lower.contains(w))
        {
            return ReadFailure::TimedOut;
        }
        ReadFailure::Other
    }

    /// Platform answered and the answer was not taken: «perhaps newer than this evolite».
    pub fn answered(self) -> bool {
        matches!(
            self,
            ReadFailure::NewerProtocol { .. } | ReadFailure::NotRead
        )
    }

    /// Its name in the journal.
    pub fn kind(self) -> &'static str {
        match self {
            ReadFailure::NewerProtocol { .. } => "newer_protocol",
            ReadFailure::NotRead => "unreadable",
            ReadFailure::NotReady => "not_ready",
            ReadFailure::NoNodes => "no_nodes",
            ReadFailure::TimedOut => "timed_out",
            ReadFailure::Other => "other",
        }
    }
}

/// The SDK's newer-protocol error in either form: its `Display` ([`crate::chain::newer_protocol`])
/// or its `{:?}` (`NewerProtocolVersion { supported_protocol_version: M, network_protocol_version:
/// N, .. }`).
fn newer(text: &str) -> Option<(u32, u32)> {
    if let Some(found) = crate::chain::newer_protocol(text) {
        return Some(found);
    }
    if !text.contains("NewerProtocolVersion") {
        return None;
    }
    let number_after = |marker: &str| -> Option<u32> {
        let rest = &text[text.find(marker)? + marker.len()..];
        rest.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .ok()
    };
    Some((
        number_after("network_protocol_version: ")?,
        number_after("supported_protocol_version: ")?,
    ))
}

/// The SDK's own errors, in both forms, for the class tests of every caller.
#[cfg(any(test, feature = "test-support"))]
pub fn samples() -> Vec<(String, ReadFailure)> {
    let stale = || {
        dash_sdk::Error::StaleNode(dash_sdk::error::StaleNodeError::NewerProtocolVersion {
            supported_protocol_version: 15,
            network_protocol_version: 16,
            error: Box::new(drive_proof_verifier::Error::ResponseDecodeError {
                error: "unknown element type".into(),
            }),
        })
    };
    let newer = ReadFailure::NewerProtocol {
        network: 16,
        known: 15,
    };
    vec![
        (crate::chain::newer_protocol_error_text(16, 15), newer),
        (format!("{:?}", stale()), newer),
        ("Protocol(DecodingError(..))".into(), ReadFailure::NotRead),
        ("Proof(InvalidProof(..))".into(), ReadFailure::NotRead),
        (
            "Protocol(UnknownVersionMismatch { .. })".into(),
            ReadFailure::NotRead,
        ),
        (
            "proof error: could not decode the contract".into(),
            ReadFailure::NotRead,
        ),
        ("DapiClientError(Transport(..))".into(), ReadFailure::Other),
        ("TimeoutReached(30s, ..)".into(), ReadFailure::TimedOut),
        ("deadline".into(), ReadFailure::TimedOut),
        ("no nodes".into(), ReadFailure::NoNodes),
        (crate::chain::NOT_READY.into(), ReadFailure::NotReady),
        ("connection refused".into(), ReadFailure::Other),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-345 r1: the SDK's errors read as one kind each, in both of their forms. Mutant: the
    /// type names no longer read (`Protocol`, `Proof` …) → red.
    #[test]
    fn each_error_reads_as_one_kind() {
        for (text, kind) in samples() {
            assert_eq!(ReadFailure::of(&text), kind, "{text}");
        }
    }
}
