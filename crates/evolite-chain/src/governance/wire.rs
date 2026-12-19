//! Dash Core V1 framing. Governance inventory is intentionally separate from SPV.
use dashcore::Network;
use dashcore::consensus::{deserialize, serialize};
use dashcore::network::message_blockdata::Inventory;
use tokio::io::{AsyncRead, AsyncReadExt};

use super::session::Error;

mod codec;
use codec::{DecodeError, HEADER, MAX_PAYLOAD, checksum, command_name};
pub(super) use codec::{Frame, Hash, Kind, MAX_INV};

pub(super) const GETDATA: usize = 1_000;

impl From<DecodeError> for Error {
    fn from(error: DecodeError) -> Self {
        match error {
            DecodeError::Protocol => Self::Protocol,
            DecodeError::Limit => Self::Limit,
        }
    }
}

impl Kind {
    pub(super) fn command(self) -> &'static str {
        match self {
            Self::Object => "govobj",
            Self::Vote => "govobjvote",
        }
    }

    pub(super) fn status(self) -> i32 {
        match self {
            Self::Object => 10,
            Self::Vote => 11,
        }
    }
}

pub(super) fn encode(network: Network, command: &str, payload: &[u8]) -> Result<Vec<u8>, Error> {
    if payload.len() > MAX_PAYLOAD || command_name(command.as_bytes())? != command {
        return Err(Error::InvalidPayload);
    }
    let mut bytes = Vec::with_capacity(HEADER + payload.len());
    bytes.extend(network.magic().to_le_bytes());
    bytes.extend(command.as_bytes());
    bytes.resize(16, 0);
    bytes.extend((payload.len() as u32).to_le_bytes());
    bytes.extend(checksum(payload));
    bytes.extend(payload);
    Ok(bytes)
}

/// Retain partial bytes when a live poll yields to the runtime. Never restart
/// framing in the middle of a payload after a cancelled read.
#[derive(Default)]
pub(super) struct Reader {
    bytes: Vec<u8>,
}

impl Reader {
    async fn fill(
        &mut self,
        stream: &mut (impl AsyncRead + Unpin),
        end: usize,
    ) -> Result<(), Error> {
        while self.bytes.len() < end {
            let remaining = end - self.bytes.len();
            self.bytes.reserve(remaining);
            let n = (&mut *stream)
                .take(remaining as u64)
                .read_buf(&mut self.bytes)
                .await
                .map_err(|_| Error::Network)?;
            if n == 0 {
                return Err(Error::Network);
            }
        }
        Ok(())
    }

    pub(super) async fn read(
        &mut self,
        stream: &mut (impl AsyncRead + Unpin),
        network: Network,
        budget: &mut usize,
    ) -> Result<Frame, Error> {
        self.fill(stream, HEADER).await?;
        let size = codec::frame_size(network, &self.bytes)?;
        if size > *budget {
            return Err(Error::Limit);
        }
        self.fill(stream, size).await?;
        let frame = codec::decode_frame(network, &self.bytes)?;
        *budget -= size;
        self.bytes.clear();
        Ok(frame)
    }
}

pub(super) fn decode_inv(payload: &[u8]) -> Result<Vec<(Kind, Hash)>, Error> {
    codec::decode_inv(payload).map_err(Error::from)
}

pub(super) fn inventory(kind: Kind, hashes: &[Hash]) -> Result<Vec<u8>, Error> {
    if hashes.is_empty() || hashes.len() > GETDATA {
        return Err(Error::Limit);
    }
    let items: Vec<_> = hashes
        .iter()
        .map(|&hash| Inventory::Unknown {
            inv_type: kind as u32,
            hash,
        })
        .collect();
    Ok(serialize(&items))
}

pub(super) fn status(payload: &[u8], kind: Kind) -> Result<Option<usize>, Error> {
    if payload.len() != 8 {
        return Err(Error::Protocol);
    }
    let item = deserialize::<i32>(&payload[..4]).map_err(|_| Error::Protocol)?;
    let count = deserialize::<i32>(&payload[4..]).map_err(|_| Error::Protocol)?;
    if item != kind.status() {
        return Ok(None);
    }
    if !(0..=100_000).contains(&count) {
        return Err(Error::Limit);
    }
    Ok(Some(count as usize))
}

/// Core net_governance.cpp distinguishes object fetch from vote sync by
/// the serialized bloom vector length, independently of its remaining fields.
pub(super) fn govsync(proposal: Hash, kind: Kind) -> Result<Vec<u8>, Error> {
    let mut bytes = proposal.to_vec();
    match kind {
        Kind::Object => bytes.extend([0; 10]),
        Kind::Vote if proposal != [0; 32] => bytes.extend([1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]),
        Kind::Vote => return Err(Error::InvalidPayload),
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests;
