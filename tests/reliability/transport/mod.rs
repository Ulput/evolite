//! A local transport boundary. Only the parent owns the fault script and the ledger.
//! Acceptance here says nothing about mining, Platform execution or finality.
#![cfg(test)]

mod journal;
mod peer;

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use dapi_grpc::Message;
use dapi_grpc::platform::v0::{BroadcastStateTransitionRequest, BroadcastStateTransitionResponse};
use dapi_grpc::tonic::Status;
use dpp::version::PlatformVersion;
use platform_wallet::broadcaster::BroadcastError;

pub(super) use peer::Receiver;

const ENTERED: u8 = 1;
const SUBMIT: u8 = 2;
const LOOKUP: u8 = 3;
const PLATFORM: u8 = 4;
const COMPLETED: u8 = 5;
const READY: u8 = 6;
const MAX_PAYLOAD: usize = 4 * 1024 * 1024;
// Bound connection setup and receipts. Only the supervisor can end a suppressed submission.
const IO_LIMIT: Duration = Duration::from_secs(60);

/// One payment per transaction. Each input is a complete canonical outpoint.
pub(super) enum Effect {
    Payment { inputs: Vec<Vec<u8>> },
    NoPayment,
}

pub(super) type Effects = fn(&[u8]) -> io::Result<Effect>;

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Counts {
    pub signer_entered: u64,
    pub signer_completed: u64,
    pub signed_object_ready: u64,
    pub ready_objects: u64,
    pub transmissions: u64,
    pub acceptances: u64,
    pub unique_objects: u64,
    pub accepted_objects: u64,
    pub conflicts: u64,
    pub effects: u64,
}

#[derive(Clone, Copy)]
pub(super) enum Fault {
    Reply,
    Reject,
    Suppress,
    Defer,
    Partial,
    Stale(u64),
    Malformed,
    NotFound,
    Unavailable,
}

pub(super) enum CoreSend {
    RejectBeforeSend,
    Send,
}

/// A single observation, never a verdict on any earlier attempt.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Reply {
    Accepted,
    Rejected,
    NotFound,
    Unavailable,
    Stale,
    Partial,
    Malformed,
    Timeout,
}

pub(super) struct Pending {
    id: u64,
    stream: TcpStream,
}

impl Pending {
    pub(super) fn receive(self, timeout: Duration) -> io::Result<Reply> {
        self.stream.set_read_timeout(Some(timeout))?;
        self.read_reply()
    }

    fn read_reply(mut self) -> io::Result<Reply> {
        let mut frame = [0; 9];
        let mut filled = 0;
        while filled < frame.len() {
            match self.stream.read(&mut frame[filled..]) {
                Ok(0) if filled == 0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(0) => return Ok(Reply::Partial),
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    return Ok(Reply::Timeout);
                }
                Err(e) => return Err(e),
            }
        }
        if frame[..8] != self.id.to_be_bytes() {
            return Ok(Reply::Stale);
        }
        Ok(match frame[8] {
            0 => Reply::Accepted,
            1 => Reply::Rejected,
            2 => Reply::NotFound,
            3 => Reply::Unavailable,
            _ => Reply::Malformed,
        })
    }
}

/// Blocking test adapter for an isolated client process, with no automatic retries.
pub(super) struct SdkAdapter(SocketAddr);

impl SdkAdapter {
    pub(super) fn new(port: u16) -> Self {
        Self((Ipv4Addr::LOCALHOST, port).into())
    }

    fn send(&self, kind: u8, id: u64, payload: &[u8]) -> io::Result<Pending> {
        if payload.len() > MAX_PAYLOAD
            || (!matches!(kind, ENTERED | COMPLETED) && payload.is_empty())
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut stream = TcpStream::connect_timeout(&self.0, IO_LIMIT)?;
        stream.set_write_timeout(Some(IO_LIMIT))?;
        stream.write_all(&[kind])?;
        stream.write_all(&id.to_be_bytes())?;
        stream.write_all(&(payload.len() as u32).to_be_bytes())?;
        stream.write_all(payload)?;
        Ok(Pending { id, stream })
    }

    fn receipt(&self, kind: u8, payload: &[u8]) -> io::Result<()> {
        match self.send(kind, 0, payload)?.receive(IO_LIMIT)? {
            Reply::Accepted => Ok(()),
            _ => Err(io::Error::other("missing signer receipt")),
        }
    }

    /// The caller must receive this receipt before delegating to the signer.
    pub(super) fn signer_entered(&self) -> io::Result<()> {
        self.receipt(ENTERED, &[])
    }

    pub(super) fn signer_completed(&self) -> io::Result<()> {
        self.receipt(COMPLETED, &[])
    }

    pub(super) fn signed_object_ready(&self, bytes: &[u8]) -> io::Result<()> {
        self.receipt(READY, bytes)
    }

    pub(super) fn call_signer<T, E>(
        &self,
        sign: impl FnOnce() -> Result<T, E>,
    ) -> io::Result<Result<T, E>> {
        self.signer_entered()?;
        let result = sign();
        if result.is_ok() {
            self.signer_completed()?;
        }
        Ok(result)
    }

    pub(super) fn begin(&self, id: u64, bytes: &[u8]) -> io::Result<Pending> {
        self.send(SUBMIT, id, bytes)
    }

    pub(super) fn submit(&self, id: u64, bytes: &[u8]) -> io::Result<Reply> {
        self.begin(id, bytes)?.read_reply()
    }

    /// Outer errors fail the harness. Only the inner result belongs to the SDK boundary.
    pub(super) fn broadcast_core(
        &self,
        id: u64,
        bytes: &[u8],
        mode: CoreSend,
    ) -> io::Result<Result<(), BroadcastError>> {
        if matches!(mode, CoreSend::RejectBeforeSend) {
            return Ok(Err(BroadcastError::Rejected {
                reason: "transport unavailable before send".into(),
            }));
        }
        Ok(match self.submit(id, bytes)? {
            Reply::Accepted => Ok(()),
            Reply::Rejected => Err(BroadcastError::Rejected {
                reason: "endpoint refused request".into(),
            }),
            _ => Err(BroadcastError::MaybeSent {
                reason: "no reliable acceptance signal".into(),
            }),
        })
    }

    pub(super) fn lookup(&self, id: u64, bytes: &[u8]) -> io::Result<Reply> {
        self.send(LOOKUP, id, bytes)?.receive(IO_LIMIT)
    }

    /// Carry the SDK's actual protobuf request. The empty response is just a transport ACK.
    pub(super) fn broadcast(
        &self,
        id: u64,
        version: &PlatformVersion,
        request: &BroadcastStateTransitionRequest,
    ) -> Result<BroadcastStateTransitionResponse, Status> {
        if !matches!(version.protocol_version, 14 | 15) || request.state_transition.is_empty() {
            return Err(Status::invalid_argument("unsupported fixture"));
        }
        let mut payload = version.protocol_version.to_be_bytes().to_vec();
        payload.extend(request.encode_to_vec());
        match self
            .send(PLATFORM, id, &payload)
            .and_then(Pending::read_reply)
        {
            Ok(Reply::Accepted) => Ok(BroadcastStateTransitionResponse {}),
            Ok(Reply::Rejected) => Err(Status::invalid_argument("attempt rejected")),
            Ok(Reply::Timeout) => Err(Status::deadline_exceeded("missing reply")),
            Ok(_) => Err(Status::data_loss("invalid broadcast reply")),
            Err(_) => Err(Status::unavailable("transport failed")),
        }
    }
}

mod tests;
