//! Stateless, exact-length decoders shared by the stream reader and fuzz targets.
use dashcore::Network;
use dashcore::consensus::encode::VarInt;
use dashcore::consensus::{deserialize, deserialize_partial};
use sha2::{Digest, Sha256};

pub const HEADER: usize = 24;
pub const MAX_PAYLOAD: usize = 2 * 1024 * 1024;
pub const MAX_INV: usize = 50_000;
pub type Hash = [u8; 32];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DecodeError {
    Protocol,
    Limit,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Kind {
    Object = 17,
    Vote = 18,
}

pub struct Frame {
    pub command: String,
    pub payload: Vec<u8>,
}

pub fn checksum(payload: &[u8]) -> [u8; 4] {
    let digest = Sha256::digest(Sha256::digest(payload));
    [digest[0], digest[1], digest[2], digest[3]]
}

pub fn command_name(bytes: &[u8]) -> Result<&str, DecodeError> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    if end == 0
        || end > 12
        || !bytes[..end].iter().all(|b| (0x20..=0x7e).contains(b))
        || bytes[end..].iter().any(|&b| b != 0)
    {
        return Err(DecodeError::Protocol);
    }
    std::str::from_utf8(&bytes[..end]).map_err(|_| DecodeError::Protocol)
}

pub fn frame_size(network: Network, bytes: &[u8]) -> Result<usize, DecodeError> {
    if bytes.len() < HEADER || bytes[..4] != network.magic().to_le_bytes() {
        return Err(DecodeError::Protocol);
    }
    command_name(&bytes[4..16])?;
    let size = deserialize::<u32>(&bytes[16..20]).map_err(|_| DecodeError::Protocol)? as usize;
    if size > MAX_PAYLOAD {
        return Err(DecodeError::Limit);
    }
    Ok(HEADER + size)
}

pub fn decode_frame(network: Network, bytes: &[u8]) -> Result<Frame, DecodeError> {
    if frame_size(network, bytes)? != bytes.len() || bytes[20..24] != checksum(&bytes[HEADER..]) {
        return Err(DecodeError::Protocol);
    }
    Ok(Frame {
        command: command_name(&bytes[4..16])?.to_owned(),
        payload: bytes[HEADER..].to_vec(),
    })
}

/// Check the CompactSize and the exact fixed-width body before any allocation.
/// Unknown inventory types are legal but never lead to a download.
pub fn decode_inv(payload: &[u8]) -> Result<Vec<(Kind, Hash)>, DecodeError> {
    let (VarInt(count), offset) =
        deserialize_partial(payload).map_err(|_| DecodeError::Protocol)?;
    let (inventory, remainder) = payload[offset..].as_chunks::<36>();
    let count = usize::try_from(count).map_err(|_| DecodeError::Limit)?;
    if count > MAX_INV || !remainder.is_empty() || inventory.len() != count {
        return Err(DecodeError::Limit);
    }
    let mut entries = Vec::new();
    for raw in inventory {
        // Core serializes the hash even for type zero. Inventory::Error in
        // rust-dashcore consumes only the type, leaving that hash unread.
        let (tag, hash) = raw.split_at(4);
        let kind = match u32::from_le_bytes(tag.try_into().map_err(|_| DecodeError::Protocol)?) {
            17 => Kind::Object,
            18 => Kind::Vote,
            _ => continue,
        };
        entries.push((kind, hash.try_into().map_err(|_| DecodeError::Protocol)?));
    }
    Ok(entries)
}
