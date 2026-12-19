use dashcore::base58::Base58CkString;
use evolite_gov::{
    COIN, Error, MAX_MONEY, Network, ProposalDraft, ProposalFields, ProposalWindow, format_money,
    parse_payment_amount, proposal_json, validate_core_proposal, validate_proposal,
};

const NOW: i64 = 1_700_000_000;
const NET: Network = Network::Testnet;

fn address(version: u8) -> String {
    let mut payload = [7; 21];
    payload[0] = version;
    Base58CkString::encode_unbounded(&payload)
        .as_str()
        .to_owned()
}

fn draft() -> ProposalDraft {
    ProposalDraft {
        name: "Example_1".into(),
        payment_address: address(140),
        url: "https://example.invalid".into(),
        payment_amount: COIN,
        payment_count: 2,
        first_superblock_height: 4_224,
    }
}

fn payload(amount: &str) -> String {
    let object = draft().preview(NET, 4_201, NOW).unwrap();
    String::from_utf8(object.data)
        .unwrap()
        .replace("1.00,", &format!("{amount},"))
}

fn validate(data: &str) -> Result<ProposalFields, Error> {
    validate_proposal(data.as_bytes(), NET, NOW, true, true)
}

#[test]
fn preview_commits_to_compact_json_and_a_null_input() {
    let draft = draft();
    let mut object = draft.preview(NET, 4_201, NOW).unwrap();
    let expected = format!(
        concat!(
            r#"{{"name":"Example_1","payment_address":"{}","payment_amount":1.00,"#,
            r#""url":"https://example.invalid","start_epoch":1700001729,"#,
            r#""end_epoch":1700009274,"type":1}}"#
        ),
        draft.payment_address
    );
    assert!(object.data == expected.as_bytes());
    assert!(object.outpoint.is_null());
    assert_eq!(object.revision, 1);
    assert_eq!(object.time, NOW);
    assert!(object.signature.is_empty());
    assert_eq!(object.data_hex().len(), 372);
    let hash = object.hash();
    // Independently computed from the Core Qt field order, including the
    // CompactSize prefix of the 372-byte hex string in Object::GetHash.
    assert_eq!(
        hex::encode(hash),
        "6ed500fc2be315e537f43880ec5634f9cd8ba60d0eb8a9d1eee95dd2b3e54c84"
    );
    object.collateral_hash[0] = 1;
    assert_eq!(object.hash(), hash);
    object.time += 1;
    assert_ne!(object.hash(), hash);
    assert_eq!(draft.total_amount(), Ok(2 * COIN));
}

#[test]
fn format_money_keeps_at_least_two_fractional_digits() {
    for (duffs, expected) in [
        (0, "0.00"),
        (1, "0.00000001"),
        (10, "0.0000001"),
        (1_000_000, "0.01"),
        (10_000_000, "0.10"),
        (COIN, "1.00"),
        (COIN + 23_456_789, "1.23456789"),
        (MAX_MONEY, "21000000.00"),
    ] {
        assert_eq!(format_money(duffs), expected);
        assert_eq!(parse_payment_amount(expected), Ok(duffs));
    }
}

#[test]
fn core_accepts_positive_numbers_before_exact_duff_conversion() {
    // Core governance/object.cpp ValidatePaymentAmount uses get_real. The
    // wallet additionally requires a lossless conversion for its typed view.
    for token in ["1e-9", "0.000000009", "1e100"] {
        let json = payload(token);
        let accepted = validate_core_proposal(json.as_bytes(), NET, NOW, true, true).unwrap();
        assert_eq!(accepted.payment_token, token);
        assert_eq!(validate(&json), Err(Error::InexactAmount));
    }
    for (token, amount) in [
        ("1e-8", 1),
        ("100e-10", 1),
        ("0.00000001000", 1),
        ("1.400000000", 140_000_000),
        ("0.1E+1", COIN),
        ("21000000.00000001", MAX_MONEY + 1),
        ("184467440737.09551615", u64::MAX),
    ] {
        assert_eq!(validate(&payload(token)).unwrap().payment_amount, amount);
    }
    for token in ["0", "-1", "-0", "1e999", "true", "null", r#""1""#] {
        assert_eq!(validate(&payload(token)), Err(Error::PaymentAmount));
    }
    // Superblock payment selection separately applies ParsePaymentAmount.
    for token in [
        "1e-8",
        "21000000.00000001",
        ".1",
        "1.",
        "001",
        "0.000000001",
    ] {
        assert_eq!(parse_payment_amount(token), Err(Error::PaymentAmount));
    }
}

#[test]
fn form_and_reference_total_have_separate_money_limits() {
    let mut form = draft();
    form.payment_amount = MAX_MONEY;
    assert_eq!(form.total_amount(), Err(Error::TotalAmount));
    form.payment_count = 1;
    assert_eq!(form.total_amount(), Ok(MAX_MONEY));
    assert!(form.preview(NET, 4_201, NOW).is_ok());
    form.payment_amount += 1;
    assert_eq!(form.preview(NET, 4_201, NOW), Err(Error::PaymentAmount));
    form.payment_amount = u64::MAX;
    assert_eq!(form.total_amount(), Err(Error::PaymentAmount));
    form.payment_amount = MAX_MONEY / 12;
    form.payment_count = 12;
    assert_eq!(form.total_amount(), Ok(MAX_MONEY));
    for count in [0, 13, u32::MAX] {
        form.payment_count = count;
        assert_eq!(form.total_amount(), Err(Error::PaymentCount));
    }
}

#[test]
fn field_order_first_duplicate_and_legacy_arrays() {
    let json = payload("1");
    assert_eq!(validate("{}"), Err(Error::Type));
    assert_eq!(validate(r#"{"type":1}"#), Err(Error::Name));
    assert_eq!(
        validate(r#"{"type":1,"name":"x"}"#),
        Err(Error::StartEndEpoch)
    );
    assert_eq!(
        validate(&format!(r#"[["proposal",{json}]]"#)),
        Err(Error::Json)
    );
    assert_eq!(validate(&format!("{json}x")), Err(Error::Json));
    assert_eq!(
        validate(&json.replace(r#""type":1"#, r#""type":1.0"#)),
        Err(Error::Type)
    );
    let first = json.replacen('{', r#"{"type":2,"#, 1);
    assert_eq!(validate(&first), Err(Error::Type));
    let first = json.replacen('{', r#"{"na\u006de":"first","#, 1);
    assert_eq!(validate(&first).unwrap().name, "first");
    let last = json.replacen('}', r#","type":0,"payment_amount":"x"}"#, 1);
    assert_eq!(validate(&last).unwrap().payment_amount, COIN);
    for bad in ["", "not ok", "abc.", "è", &"a".repeat(41)] {
        assert_eq!(validate(&json.replace("Example_1", bad)), Err(Error::Name));
    }
    assert!(validate(&json.replace("Example_1", &"A".repeat(40))).is_ok());
}

#[test]
fn expiration_uses_full_width_seconds() {
    let json = payload("1");
    assert_eq!(
        validate_proposal(json.as_bytes(), NET, 1_700_009_274, true, true),
        Err(Error::Expired)
    );
    assert!(validate_proposal(json.as_bytes(), NET, i64::MAX, false, true).is_ok());
    let json = json.replace("1700009274", &i64::MAX.to_string());
    assert!(validate(&json).is_ok());
    let bad = json.replace(&i64::MAX.to_string(), "9223372036854775808");
    assert_eq!(validate(&bad), Err(Error::StartEndEpoch));
}

#[test]
fn address_versions_script_policy_and_url_authority() {
    let json = payload("1");
    for (version, network, script) in [
        (76, Network::Mainnet, false),
        (16, Network::Mainnet, true),
        (140, NET, false),
        (19, NET, true),
    ] {
        let data = json.replace(&address(140), &address(version));
        assert!(validate_proposal(data.as_bytes(), network, NOW, true, true).is_ok());
        assert_eq!(
            validate_proposal(data.as_bytes(), network, NOW, true, false).is_err(),
            script
        );
        let other = if network == NET {
            Network::Mainnet
        } else {
            NET
        };
        assert_eq!(
            validate_proposal(data.as_bytes(), other, NOW, true, true),
            Err(Error::PaymentAddress)
        );
    }
    let url = "https://example.invalid";
    assert_eq!(
        validate(&json.replace(url, r#"https://invalid\u000bhost"#)),
        Err(Error::Url)
    );
    for bad in ["a", "has space", "https://[a/path]", "https://a]?["] {
        assert_eq!(validate(&json.replace(url, bad)), Err(Error::Url));
    }
    for good in ["https://[::1]/a", "https://ok/path[", "abcd"] {
        assert!(validate(&json.replace(url, good)).is_ok());
    }
}

#[test]
fn payload_bound_and_deep_untrusted_unknown_fields() {
    let json = payload("1");
    let extra = 512 - json.len();
    let at_limit = format!("{json}{}", " ".repeat(extra));
    assert!(validate(&at_limit).is_ok());
    assert_eq!(validate(&(at_limit + " ")), Err(Error::Payload));
    let deep = format!(r#"{{"unknown":{}0{},"#, "[".repeat(145), "]".repeat(145));
    assert!(validate(&json.replacen('{', &deep, 1)).is_ok());
    let mut form = draft();
    form.url = "u".repeat(512);
    assert_eq!(form.preview(NET, 4_201, NOW), Err(Error::Payload));
    form.url = "https://example.invalid/é".to_owned();
    let window = ProposalWindow {
        start_epoch: 1,
        end_epoch: 2,
    };
    let encoded = proposal_json(&form, window).unwrap();
    assert!(encoded.contains('é'));
    assert!(!format!("{form:?}").contains(&form.url));
    assert!(!format!("{form:?}").contains(&form.payment_address));
}

#[test]
fn malformed_payloads_and_exact_amount_round_trips() {
    let json = payload("1.23456789");
    let mut raw = json.into_bytes();
    for end in 0..raw.len() {
        assert!(validate_core_proposal(&raw[..end], NET, NOW, true, true).is_err());
    }
    let mut state = 0x71a1_aced_u64;
    for _ in 0..4_096 {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        let at = (state as usize) % raw.len();
        let old = raw[at];
        raw[at] = (state >> 32) as u8;
        if let Ok(fields) = validate_proposal(&raw, NET, NOW, true, true) {
            assert!(fields.payment_amount > 0);
            assert!(fields.end_epoch > fields.start_epoch);
            assert!(fields.end_epoch > NOW);
        }
        raw[at] = old;
        let amount = state % MAX_MONEY + 1;
        let formatted = format_money(amount);
        assert_eq!(parse_payment_amount(&formatted), Ok(amount));
    }
}
