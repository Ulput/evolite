use super::*;
use tokio::net::TcpListener;

// Each loopback mock owns both ends. Ordinary tests run independently of
// the process-wide outbound limit and never connect to a real endpoint.
static MOCK_SOCKETS: Semaphore = Semaphore::const_new(1024);

pub(in crate::governance) async fn pair(role: Role) -> (Peer, Peer) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (a, b) = tokio::join!(TcpStream::connect(addr), listener.accept());
    let local = Peer::new(
        Network::Testnet,
        addr,
        role,
        a.unwrap(),
        MOCK_SOCKETS.try_acquire().unwrap(),
    );
    let remote = Peer::new(
        Network::Testnet,
        addr,
        role,
        b.unwrap().0,
        MOCK_SOCKETS.try_acquire().unwrap(),
    );
    (local, remote)
}

pub(in crate::governance) async fn metered_pair(role: Role) -> (Peer, Peer) {
    let (mut client, server) = pair(role).await;
    client._slot = SOCKETS.try_acquire().unwrap();
    (client, server)
}

pub(in crate::governance) async fn answer_probe(mut server: Peer) -> Peer {
    let frame = server
        .reader
        .read(&mut server.stream, server.network, &mut server.budget)
        .await
        .unwrap();
    assert_eq!(frame.command, "ping");
    server.send("pong", &frame.payload).await.unwrap();
    server
}

#[tokio::test]
async fn connections_share_one_announcement_limit_without_overflowing_the_queue() {
    let (mut client, mut server) = pair(Role::Announce).await;
    server.announcements = Arc::clone(&client.announcements);
    server
        .announcements
        .store(MAX_ANNOUNCEMENTS - 1, Ordering::Relaxed);
    let one = wire::inventory(Kind::Vote, &[[1; 32]]).unwrap();
    client.defer(&one).unwrap();
    assert_eq!(server.defer(&one), Err(Error::Limit));
    assert!(server.pending.is_empty());
}

#[tokio::test]
async fn handshake_declines_relay_handles_ping_and_ignores_unknown_commands() {
    let (mut local, mut remote) = pair(Role::Announce).await;
    let responder = async {
        let request = remote.receive().await.unwrap();
        assert_eq!(request.command, "version");
        let v: VersionMessage = deserialize(&request.payload).unwrap();
        assert!(!v.relay && !v.masternode_connection && v.user_agent.is_empty());
        assert_eq!(v.version, 70_237);
        assert_eq!(v.start_height, 123);
        let mut reply = version(remote.addr, 300).unwrap();
        reply.nonce = !v.nonce;
        reply.version = 70_242;
        remote.send("version", &serialize(&reply)).await.unwrap();
        assert_eq!(remote.receive().await.unwrap().command, "verack");
        remote.send("sendaddrv2", &[]).await.unwrap();
        remote.send("ping", &[9; 8]).await.unwrap();
        let response = remote.receive().await.unwrap();
        assert_eq!(response.command, "pong");
        assert_eq!(response.payload, [9; 8]);
        remote.send("verack", &[]).await.unwrap();
    };
    let (result, ()) = tokio::join!(local.handshake(123), responder);
    result.unwrap();
}

#[test]
fn minimum_version_loopback_and_truncated_optional_fields_are_checked() {
    let mut msg = version((Ipv4Addr::LOCALHOST, 1).into(), 1).unwrap();
    msg.nonce = 1234;
    msg.version = 70_221;
    let data = serialize(&msg);
    validate_version(&data, 1).unwrap();
    assert_eq!(validate_version(&data, msg.nonce), Err(Error::Protocol));
    assert!(validate_version(&data[..data.len() - 3], 1).is_err());
    msg.version -= 1;
    assert!(validate_version(&serialize(&msg), 1).is_err());
    msg.version += 1;
    msg.user_agent = "a".repeat(257);
    assert_eq!(validate_version(&serialize(&msg), 1), Err(Error::Limit));
}

#[tokio::test]
async fn unexpected_verack_and_closed_connections_are_not_ready() {
    let (mut client, mut server) = pair(Role::Echo).await;
    server.send("verack", &[]).await.unwrap();
    assert_eq!(client.handshake(1).await, Err(Error::Protocol));
    drop(server);
    assert!(client.probe().await.is_err());
}

#[tokio::test]
async fn probe_needs_matching_nonce_and_preserves_live_inventory() {
    let (mut client, mut server) = pair(Role::Announce).await;
    let responder = async {
        let nonce = server
            .reader
            .read(&mut server.stream, server.network, &mut server.budget)
            .await
            .unwrap();
        assert_eq!(nonce.command, "ping");
        let mut other = nonce.payload.clone();
        other[0] ^= 1;
        server.send("pong", &other).await.unwrap();
        server
            .send("inv", &wire::inventory(Kind::Vote, &[[1; 32]]).unwrap())
            .await
            .unwrap();
        server.send("pong", &nonce.payload).await.unwrap();
    };
    let (result, ()) = tokio::join!(client.probe(), responder);
    result.unwrap();
    assert_eq!(client.pending.pop_front(), Some((Kind::Vote, [1; 32])));
}
