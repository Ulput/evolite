use super::*;

fn public(a: u8, b: u8, c: u8) -> SocketAddr {
    ([a, b, c, 2], Network::Testnet.default_p2p_port()).into()
}

#[test]
fn primary_service_ports_are_network_specific() {
    assert!(permitted_port(Network::Mainnet, 9999));
    assert!(!permitted_port(Network::Mainnet, 19999));
    assert!(!permitted_port(Network::Mainnet, 23042));
    assert!(permitted_port(Network::Testnet, 19999));
    assert!(permitted_port(Network::Testnet, 23042));
    assert!(!permitted_port(Network::Regtest, 19999));
    for port in [
        0, 1, 80, 443, 1023, 1719, 1720, 1723, 2049, 3659, 4045, 5060, 5061, 6000, 6566, 6665,
        6666, 6667, 6668, 6669, 6697, 8332, 8333, 10080, 18332, 18333, 9996, 9998, 9999, 19796,
        19798, 19799, 19896, 19898, 19899, 19996, 19998, 22000, 22001, 22100, 22101, 22200, 22201,
        26656,
    ] {
        assert!(!permitted_port(Network::Testnet, port));
    }
}

#[test]
fn excludes_local_special_own_and_spv_routes() {
    let own = public(12, 4, 9);
    let spv = public(11, 1, 2);
    let mut same_ip = spv;
    same_ip.set_port(23042);
    for addr in [own, spv, same_ip] {
        assert!(!eligible(Network::Testnet, addr, &[own, spv]));
    }
    for ip in [
        "0.1.1.1",
        "10.1.1.1",
        "127.0.0.1",
        "169.254.1.1",
        "172.20.1.1",
        "192.168.1.1",
        "100.64.1.1",
        "100.127.1.1",
        "192.0.0.1",
        "192.0.2.1",
        "198.18.1.1",
        "224.1.1.1",
        "255.255.255.255",
        "::",
        "::1",
        "::ffff:127.0.0.1",
        "::ffff:10.12.3.4",
        "fc00::1",
        "fe80::2",
        "ff00::1",
        "2001:db8::1",
        "2002::1",
        "3fff:123::1",
        "64:ff9b::1",
    ] {
        let addr = SocketAddr::new(ip.parse().unwrap(), 19999);
        assert!(!eligible(Network::Testnet, addr, &[]));
    }
}

#[test]
fn one_endpoint_per_group_prefers_fresh_candidates() {
    let a = public(12, 4, 9);
    let b = public(12, 4, 6);
    let c = public(11, 1, 2);
    let mapped = "[::ffff:11.1.2.2]:19999".parse().unwrap();
    assert!(eligible(Network::Testnet, mapped, &[]));
    assert!(!eligible(Network::Testnet, mapped, &[c]));
    assert!(group(c) == group(mapped));
    let d = "[2601:4:2::1]:19999".parse().unwrap();
    let e = "[2601:4:2:1::1]:19999".parse().unwrap();
    let candidates = candidates(Network::Testnet, &[a, a, b, c, d, e], &[], &[a, d]).unwrap();
    assert_eq!(candidates.len(), 3);
    assert!(candidates.contains(&b) && candidates.contains(&c) && candidates.contains(&e));
}

#[tokio::test(start_paused = true)]
async fn fulfilled_request_window_survives_reconnect_and_role_cannot_flip() {
    let peer = public(12, 4, 9);
    let mut moved = peer;
    moved.set_port(23042);
    let mut history = History::default();
    let ttl = Duration::from_secs(300);
    history.assign(peer, Role::Announce).unwrap();
    assert_eq!(
        history.assign(public(12, 4, 6), Role::Echo),
        Err(Error::Protocol)
    );
    history.reserve(peer, [0; 32], ttl).unwrap();
    history.reserve(peer, [1; 32], ttl).unwrap();
    tokio::time::advance(ttl - Duration::from_secs(1)).await;
    assert_eq!(history.reserve(moved, [1; 32], ttl), Err(Error::Cooldown));
    tokio::time::advance(Duration::from_secs(1)).await;
    history.reserve(moved, [1; 32], ttl).unwrap();
}
