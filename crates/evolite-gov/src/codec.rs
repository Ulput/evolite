use crate::Error;
use dashcore::OutPoint;
use dashcore::hashes::sha256d;

pub(crate) fn digest(bytes: &[u8]) -> [u8; 32] {
    sha256d::Hash::hash(bytes).to_byte_array()
}

pub(crate) fn push_outpoint(bytes: &mut Vec<u8>, outpoint: OutPoint) {
    bytes.extend_from_slice(&<[u8; 36]>::from(outpoint));
}

pub(crate) fn push_legacy_input(bytes: &mut Vec<u8>, outpoint: OutPoint) {
    push_outpoint(bytes, outpoint);
    bytes.push(0);
    bytes.extend_from_slice(&u32::MAX.to_le_bytes());
}

pub(crate) fn push_vector(bytes: &mut Vec<u8>, value: &[u8]) {
    let len = value.len() as u64;
    match len {
        0..=252 => bytes.push(len as u8),
        253..=65_535 => {
            bytes.push(253);
            bytes.extend_from_slice(&(len as u16).to_le_bytes());
        }
        65_536..=4_294_967_295 => {
            bytes.push(254);
            bytes.extend_from_slice(&(len as u32).to_le_bytes());
        }
        _ => {
            bytes.push(255);
            bytes.extend_from_slice(&len.to_le_bytes());
        }
    }
    bytes.extend_from_slice(value);
}

pub(crate) struct Reader<'a>(pub(crate) &'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let (value, rest) = self.0.split_at_checked(n).ok_or(Error::Truncated)?;
        self.0 = rest;
        Ok(value)
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        self.take(N)?.try_into().map_err(|_| Error::Truncated)
    }

    pub(crate) fn int(&mut self) -> Result<i32, Error> {
        Ok(i32::from_le_bytes(self.array()?))
    }

    pub(crate) fn time(&mut self) -> Result<i64, Error> {
        Ok(i64::from_le_bytes(self.array()?))
    }

    pub(crate) fn outpoint(&mut self) -> Result<OutPoint, Error> {
        Ok(OutPoint::from(self.array::<36>()?))
    }

    pub(crate) fn vector(&mut self, max: usize) -> Result<&'a [u8], Error> {
        let (len, minimum) = match self.array::<1>()?[0] {
            253 => (u64::from(u16::from_le_bytes(self.array()?)), 253),
            254 => (u64::from(u32::from_le_bytes(self.array()?)), 65_536),
            255 => (u64::from_le_bytes(self.array()?), 4_294_967_296),
            n => (u64::from(n), 0),
        };
        if len < minimum {
            return Err(Error::NonCanonical);
        }
        if len > max as u64 {
            return Err(Error::Payload);
        }
        self.take(len as usize)
    }

    pub(crate) fn finish(self) -> Result<(), Error> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(Error::TrailingBytes)
        }
    }
}
