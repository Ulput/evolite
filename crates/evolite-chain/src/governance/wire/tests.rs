use super::*;
use dashcore::consensus::encode::VarInt;
use dashcore::network::message::{NetworkMessage, RawNetworkMessage};
use tokio::io::AsyncWriteExt;

const NET: Network = Network::Testnet;

struct Bytes(u64);

impl Bytes {
    fn next(&mut self) -> u8 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as u8
    }

    fn mutate(&mut self, seed: &[u8]) -> Vec<u8> {
        let mut bytes = seed.to_vec();
        for _ in 0..=self.next() % 8 {
            let index = usize::from(self.next()) % bytes.len().max(1);
            match self.next() % 4 {
                0 => bytes.truncate(index),
                1 => bytes.push(self.next()),
                2 if !bytes.is_empty() => bytes[index] ^= 1 << (self.next() % 8),
                _ => bytes.insert(index, self.next()),
            }
        }
        bytes
    }
}

#[test]
fn seeded_frame_mutations_require_exact_round_trip_and_match_consensus_envelopes() {
    let mut random = Bytes(0x43f2_c030_dd0e_75fb);
    for i in 0..4096 {
        let nonce = u64::from_le_bytes(std::array::from_fn(|_| random.next()));
        let frame = serialize(&RawNetworkMessage {
            magic: NET.magic(),
            payload: NetworkMessage::Ping(nonce),
        });
        assert_eq!(frame, encode(NET, "ping", &serialize(&nonce)).unwrap());
        let parsed = codec::decode_frame(NET, &frame).unwrap();
        assert_eq!(parsed.command, "ping");
        assert_eq!(parsed.payload, nonce.to_le_bytes());
        let mut bad = frame.clone();
        bad[HEADER + i % 8] ^= 1 << (random.next() % 8);
        assert!(codec::decode_frame(NET, &bad).is_err());
        let mutated = random.mutate(&frame);
        if let Ok(value) = codec::decode_frame(NET, &mutated) {
            assert!(value.payload.len() <= MAX_PAYLOAD);
            assert_eq!(
                encode(NET, &value.command, &value.payload).unwrap(),
                mutated
            );
        }
    }
    let limit = encode(NET, "block", &vec![0; MAX_PAYLOAD]).unwrap();
    assert_eq!(
        codec::decode_frame(NET, &limit).unwrap().payload.len(),
        MAX_PAYLOAD
    );
    let mut excessive = limit;
    excessive.push(0);
    assert!(codec::decode_frame(NET, &excessive).is_err());
    excessive[16..20].copy_from_slice(&((MAX_PAYLOAD + 1) as u32).to_le_bytes());
    assert!(matches!(
        codec::decode_frame(NET, &excessive),
        Err(codec::DecodeError::Limit)
    ));
}

#[test]
fn seeded_inventory_mutations_agree_with_fixed_width_consensus_entries() {
    let mut random = Bytes(0xdf9a_0e51_78b1_eac9);
    for _ in 0..4096 {
        let ids = [
            (Kind::Vote, std::array::from_fn(|_| random.next())),
            (Kind::Object, std::array::from_fn(|_| random.next())),
        ];
        let entries: Vec<_> = ids
            .iter()
            .map(|&(kind, hash)| Inventory::Unknown {
                inv_type: kind as u32,
                hash,
            })
            .collect();
        let encoded = serialize(&entries);
        assert_eq!(decode_inv(&encoded).unwrap(), ids);
        let mutated = random.mutate(&encoded);
        if let Ok(decoded) = codec::decode_inv(&mutated) {
            assert!(decoded.len() <= MAX_INV);
            let (VarInt(count), offset) =
                dashcore::consensus::deserialize_partial(&mutated).unwrap();
            let (entries, rest) = mutated[offset..].as_chunks::<36>();
            assert!(rest.is_empty());
            assert_eq!(entries.len() as u64, count);
            let expected: Vec<_> = entries
                .iter()
                .map(|bytes| deserialize::<(u32, [u8; 32])>(bytes).unwrap())
                .filter_map(|entry| match entry {
                    (17, hash) => Some((Kind::Object, hash)),
                    (18, hash) => Some((Kind::Vote, hash)),
                    _ => None,
                })
                .collect();
            assert_eq!(decoded, expected);
        }
    }
}

#[test]
fn all_shorter_prefixes_and_seeded_noise_are_safe_for_both_decoders() {
    let mut random = Bytes(0xb71f_1a14_ee2f_683d);
    let inv = inventory(Kind::Vote, &[[1; 32], [2; 32]]).unwrap();
    let frame = encode(NET, "inv", &inv).unwrap();
    for end in 0..frame.len() {
        assert!(codec::decode_frame(NET, &frame[..end]).is_err());
    }
    for end in 0..inv.len() {
        assert!(codec::decode_inv(&inv[..end]).is_err());
    }
    for len in 0..1024 {
        let noise: Vec<_> = (0..len).map(|_| random.next()).collect();
        let _ = codec::decode_inv(&noise);
        let _ = codec::decode_frame(NET, &noise);
    }
}

async fn parse(mut bytes: &[u8], limit: usize) -> Result<Frame, Error> {
    let mut budget = limit;
    Reader::default().read(&mut bytes, NET, &mut budget).await
}

#[tokio::test]
async fn v1_empty_message_and_fragmented_tcp_frames() {
    let bytes = encode(NET, "verack", &[]).unwrap();
    assert_eq!(
        bytes,
        [
            0xce, 0xe2, 0xca, 0xff, b'v', b'e', b'r', b'a', b'c', b'k', 0, 0, 0, 0, 0, 0, 0, 0, 0,
            0, 0x5d, 0xf6, 0xe0, 0xe2,
        ]
    );
    let (mut client, mut server) = tokio::io::duplex(3);
    let send = async {
        server.write_all(&bytes).await.unwrap();
        server
            .write_all(&encode(NET, "ping", &[2; 8]).unwrap())
            .await
            .unwrap();
    };
    let read = async {
        let mut reader = Reader::default();
        let mut budget = 56;
        assert_eq!(
            reader
                .read(&mut client, NET, &mut budget)
                .await
                .unwrap()
                .command,
            "verack"
        );
        assert_eq!(
            reader
                .read(&mut client, NET, &mut budget)
                .await
                .unwrap()
                .payload,
            [2; 8]
        );
        assert_eq!(budget, 0);
    };
    tokio::join!(send, read);
}

#[tokio::test(start_paused = true)]
async fn yielding_a_partial_frame_does_not_consume_the_next_header() {
    let bytes = encode(NET, "inv", &[0; 50]).unwrap();
    let (mut client, mut server) = tokio::io::duplex(100);
    let mut reader = Reader::default();
    let mut budget = bytes.len();
    server.write_all(&bytes[..30]).await.unwrap();
    let first = reader.read(&mut client, NET, &mut budget);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(1), first)
            .await
            .is_err()
    );
    server.write_all(&bytes[30..]).await.unwrap();
    let frame = reader.read(&mut client, NET, &mut budget).await.unwrap();
    assert_eq!(frame.payload, [0; 50]);
    assert_eq!(budget, 0);
}

#[tokio::test]
async fn rejects_corruption_truncation_wrong_network_and_over_budget_before_body() {
    let original = encode(NET, "ping", &[1; 8]).unwrap();
    for offset in [0, 5, 12, 21, 31] {
        let mut bad = original.clone();
        bad[offset] = if offset == 5 { 0 } else { bad[offset] ^ 1 };
        assert!(matches!(parse(&bad, 100).await, Err(Error::Protocol)));
    }
    for end in 0..original.len() {
        assert!(matches!(
            parse(&original[..end], 100).await,
            Err(Error::Network)
        ));
    }
    assert!(matches!(parse(&original, 31).await, Err(Error::Limit)));
    let mut large = original[..24].to_vec();
    large[16..20].copy_from_slice(&((MAX_PAYLOAD + 1) as u32).to_le_bytes());
    assert!(matches!(parse(&large, usize::MAX).await, Err(Error::Limit)));
    for command in ["", "bad\0tag", "bad\n", "1234567890123"] {
        assert!(encode(NET, command, &[]).is_err());
    }
}

#[test]
fn empty_fetch_and_nonempty_zero_bloom_cannot_be_interchanged() {
    let hash = [7; 32];
    assert_eq!(govsync([0; 32], Kind::Object).unwrap(), [0; 42]);
    let object = govsync(hash, Kind::Object).unwrap();
    assert_eq!(&object[..32], &hash);
    assert_eq!(&object[32..], &[0; 10]);
    let vote = govsync(hash, Kind::Vote).unwrap();
    assert_eq!(&vote[32..], &[1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(govsync([0; 32], Kind::Vote).is_err());
}

#[test]
fn zero_inventory_type_still_consumes_its_hash_between_votes() {
    let mut raw = vec![3];
    for (tag, hash) in [(18_u32, [1; 32]), (0, [17; 32]), (18, [2; 32])] {
        raw.extend(tag.to_le_bytes());
        raw.extend(hash);
    }
    assert_eq!(
        decode_inv(&raw).unwrap(),
        [(Kind::Vote, [1; 32]), (Kind::Vote, [2; 32])]
    );
    raw.pop();
    assert!(decode_inv(&raw).is_err());
}

#[test]
fn inventory_is_canonical_bounded_and_skips_unrelated_types() {
    let hash = [5; 32];
    let mut raw = vec![3];
    for kind in [17_u32, 99, 18] {
        raw.extend(kind.to_le_bytes());
        raw.extend(hash);
    }
    assert_eq!(
        decode_inv(&raw).unwrap(),
        [(Kind::Object, hash), (Kind::Vote, hash)]
    );
    assert_eq!(inventory(Kind::Object, &[hash]).unwrap()[1..], raw[1..37]);
    raw.push(0);
    assert!(decode_inv(&raw).is_err());
    assert!(decode_inv(&[253, 0, 0]).is_err());
    assert!(decode_inv(&[255; 9]).is_err());
    assert!(inventory(Kind::Vote, &vec![hash; GETDATA + 1]).is_err());
    let mut maximum = serialize(&VarInt(MAX_INV as u64));
    maximum.resize(maximum.len() + MAX_INV * 36, 0);
    assert!(decode_inv(&maximum).unwrap().is_empty());
    maximum[..3].copy_from_slice(&serialize(&VarInt(MAX_INV as u64 + 1)));
    maximum.extend([0; 36]);
    assert_eq!(decode_inv(&maximum), Err(Error::Limit));
}
