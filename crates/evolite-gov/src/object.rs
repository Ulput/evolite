use crate::codec::{Reader, digest, push_legacy_input, push_outpoint, push_vector};
use crate::{Error, MAX_OBJECT_BYTES, MAX_PROPOSAL_BYTES, MAX_SIGNATURE_BYTES};
use dashcore::OutPoint;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(i32)]
pub enum ObjectKind {
    Proposal = 1,
    Trigger = 2,
}

#[derive(Clone, Eq, PartialEq)]
pub struct GovernanceObject {
    pub parent_hash: [u8; 32],
    pub revision: i32,
    pub time: i64,
    pub collateral_hash: [u8; 32],
    pub data: Vec<u8>,
    pub kind: ObjectKind,
    pub outpoint: OutPoint,
    pub signature: Vec<u8>,
}

impl std::fmt::Debug for GovernanceObject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("GovernanceObject")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}

impl GovernanceObject {
    pub fn is_proposal(&self) -> bool {
        self.kind == ObjectKind::Proposal
    }

    fn validate_shape(&self) -> Result<(), Error> {
        if self.data.is_empty()
            || self.data.len() > MAX_OBJECT_BYTES
            || (self.is_proposal() && self.data.len() > MAX_PROPOSAL_BYTES)
            || self.signature.len() > MAX_SIGNATURE_BYTES
        {
            return Err(Error::Payload);
        }
        if self.revision < 0
            || self.time < 0
            || (self.outpoint.vout == u32::MAX && !self.outpoint.is_null())
        {
            return Err(Error::InvalidObject);
        }
        Ok(())
    }

    /// Core governance/common.h. Bound each slice before copying it.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let mut reader = Reader(bytes);
        let parent_hash = reader.array()?;
        let revision = reader.int()?;
        let time = reader.time()?;
        let collateral_hash = reader.array()?;
        let data = reader.vector(MAX_OBJECT_BYTES)?;
        let kind = match reader.int()? {
            1 => ObjectKind::Proposal,
            2 => ObjectKind::Trigger,
            _ => return Err(Error::InvalidObject),
        };
        if kind == ObjectKind::Proposal && data.len() > MAX_PROPOSAL_BYTES {
            return Err(Error::Payload);
        }
        let outpoint = reader.outpoint()?;
        let signature = reader.vector(MAX_SIGNATURE_BYTES)?;
        reader.finish()?;
        let object = Self {
            parent_hash,
            revision,
            time,
            collateral_hash,
            data: data.to_vec(),
            kind,
            outpoint,
            signature: signature.to_vec(),
        };
        object.validate_shape()?;
        Ok(object)
    }

    fn header(&self) -> Vec<u8> {
        let mut bytes = self.parent_hash.to_vec();
        bytes.extend_from_slice(&self.revision.to_le_bytes());
        bytes.extend_from_slice(&self.time.to_le_bytes());
        bytes
    }

    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        self.validate_shape()?;
        let mut bytes = self.header();
        bytes.extend_from_slice(&self.collateral_hash);
        push_vector(&mut bytes, &self.data);
        bytes.extend_from_slice(&(self.kind as i32).to_le_bytes());
        push_outpoint(&mut bytes, self.outpoint);
        push_vector(&mut bytes, &self.signature);
        Ok(bytes)
    }

    pub fn data_hex(&self) -> String {
        hex::encode(&self.data)
    }

    /// Core governance/common.cpp Object::GetHash commits to lowercase hex
    /// and the legacy input. Type and collateral are intentionally excluded.
    pub fn hash(&self) -> [u8; 32] {
        let mut bytes = self.header();
        push_vector(&mut bytes, self.data_hex().as_bytes());
        push_legacy_input(&mut bytes, self.outpoint);
        push_vector(&mut bytes, &self.signature);
        digest(&bytes)
    }
}
