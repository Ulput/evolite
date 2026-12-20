use std::cell::Cell;
use std::collections::VecDeque;
use std::io;
use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::mpsc::{self, TryRecvError};
use std::thread::{self, JoinHandle};

use dapi_grpc::Message;
use dapi_grpc::platform::v0::BroadcastStateTransitionRequest;
use rusqlite::{Connection, OpenFlags};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use super::journal::Event;
use super::{
    COMPLETED, Counts, ENTERED, Effects, Fault, LOOKUP, MAX_PAYLOAD, PLATFORM, READY, SUBMIT,
    journal,
};

pub(in super::super) struct Receiver {
    port: u16,
    reader: Connection,
    events: mpsc::Receiver<u64>,
    mismatch: Cell<bool>,
    release: Option<UnboundedSender<u64>>,
    worker: Option<JoinHandle<io::Result<()>>>,
}

impl Receiver {
    pub fn start(
        path: &Path,
        script: impl IntoIterator<Item = (u64, Fault)>,
        effects: Effects,
    ) -> io::Result<Self> {
        Self::launch(path, script, effects, true)
    }

    pub fn reopen(
        path: &Path,
        script: impl IntoIterator<Item = (u64, Fault)>,
        effects: Effects,
    ) -> io::Result<Self> {
        Self::launch(path, script, effects, false)
    }

    fn launch(
        path: &Path,
        script: impl IntoIterator<Item = (u64, Fault)>,
        effects: Effects,
        create: bool,
    ) -> io::Result<Self> {
        let db = journal::open(path, create)?;
        let reader = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(io::Error::other)?;
        let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let (send, events) = mpsc::channel();
        let (release, commands) = unbounded_channel();
        let mut peer = Peer {
            db,
            script: script.into_iter().collect(),
            effects,
            events: send,
            suppressed: Vec::new(),
            deferred: None,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let worker = thread::Builder::new().spawn(move || {
            runtime.block_on(async {
                peer.serve(TcpListener::from_std(listener)?, commands).await
            })
        })?;
        Ok(Self {
            port,
            reader,
            events,
            mismatch: Cell::new(false),
            release: Some(release),
            worker: Some(worker),
        })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn counts(&self) -> io::Result<Counts> {
        journal::counts(&self.reader)
    }

    pub fn accepted_bytes(&self, id: u64) -> io::Result<Option<Vec<u8>>> {
        use rusqlite::OptionalExtension;

        self.reader
            .query_row(
                "SELECT body FROM events WHERE request = ?1 AND valid AND accepted",
                [&id.to_be_bytes()[..]],
                |row| row.get(0),
            )
            .optional()
            .map_err(io::Error::other)
    }

    /// The process supervisor owns the deadline and checks client liveness.
    pub fn try_suppressed(&self, id: u64) -> io::Result<bool> {
        if self.worker.as_ref().is_none_or(JoinHandle::is_finished) {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        match self.events.try_recv() {
            Ok(actual) if actual == id => Ok(true),
            Ok(_) => {
                self.mismatch.set(true);
                Err(io::Error::other("unexpected suppression event"))
            }
            Err(TryRecvError::Empty) => Ok(false),
            Err(TryRecvError::Disconnected) => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    pub fn release_deferred(&self, id: u64) -> io::Result<()> {
        self.release
            .as_ref()
            .ok_or(io::ErrorKind::BrokenPipe)?
            .send(id)
            .map_err(|_| io::ErrorKind::BrokenPipe.into())
    }

    /// Call after the clients exit. Require an exhausted script and surface worker failures.
    pub fn finish(mut self) -> io::Result<()> {
        self.stop()?;
        if self.mismatch.get() || self.events.try_recv().is_ok() {
            return Err(io::Error::other("unmatched suppression event"));
        }
        journal::verify(&self.reader)
    }

    fn stop(&mut self) -> io::Result<()> {
        drop(self.release.take());
        if let Some(worker) = self.worker.take() {
            worker
                .join()
                .map_err(|_| io::Error::other("receiver panicked"))??;
        }
        Ok(())
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        let _ = self.stop();
    }
}

struct Peer {
    db: Connection,
    script: VecDeque<(u64, Fault)>,
    effects: Effects,
    events: mpsc::Sender<u64>,
    suppressed: Vec<TcpStream>,
    deferred: Option<(u64, TcpStream)>,
}

impl Peer {
    async fn serve(
        &mut self,
        listener: TcpListener,
        mut commands: UnboundedReceiver<u64>,
    ) -> io::Result<()> {
        loop {
            tokio::select! {
                command = commands.recv() => {
                    let Some(id) = command else { break };
                    let Some((expected, socket)) = self.deferred.take() else {
                        return Err(io::Error::other("no deferred reply"));
                    };
                    if id != expected {
                        return Err(io::Error::other("wrong deferred request"));
                    }
                    reply(socket, id, 0).await?;
                }
                client = listener.accept() => {
                    let (socket, _) = client?;
                    self.read_request(socket).await?;
                }
            }
        }
        // Shutdown can win select! with an extra request already queued.
        // Record the request even if it violates the script.
        let listener = listener.into_std()?;
        match listener.accept() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => return Err(e),
            Ok((socket, _)) => {
                socket.set_nonblocking(true)?;
                self.read_request(TcpStream::from_std(socket)?).await?;
                return Err(io::Error::other("unprocessed connection at shutdown"));
            }
        }
        if !self.script.is_empty() || self.deferred.is_some() {
            return Err(io::Error::other("unfinished transport script"));
        }
        Ok(())
    }

    async fn read_request(&mut self, socket: TcpStream) -> io::Result<()> {
        tokio::time::timeout(std::time::Duration::from_secs(5), self.handle(socket))
            .await
            .map_err(|_| io::ErrorKind::TimedOut)?
    }

    async fn handle(&mut self, mut socket: TcpStream) -> io::Result<()> {
        let kind = socket.read_u8().await?;
        let id = socket.read_u64().await?;
        let len = socket.read_u32().await? as usize;
        if len > MAX_PAYLOAD || (len == 0) != matches!(kind, ENTERED | COMPLETED) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut body = vec![0; len];
        socket.read_exact(&mut body).await?;
        if matches!(kind, ENTERED | COMPLETED | READY) {
            journal::record(
                &self.db,
                Event {
                    kind,
                    id: None,
                    protocol: None,
                    body: &body,
                    accepted: false,
                    valid: id == 0,
                },
                self.effects,
            )?;
            return reply(socket, id, 0).await;
        }
        let protocol = match kind {
            LOOKUP => None,
            SUBMIT => Some(0),
            PLATFORM if len > 4 => {
                let mut packet = &body[..];
                let version = packet.read_u32().await?;
                let request = BroadcastStateTransitionRequest::decode(packet)
                    .map_err(|_| io::ErrorKind::InvalidData)?;
                if !matches!(version, 14 | 15) || request.state_transition.is_empty() {
                    return Err(io::ErrorKind::InvalidData.into());
                }
                body = request.state_transition;
                Some(version)
            }
            _ => return Err(io::ErrorKind::InvalidData.into()),
        };
        let step = self.script.pop_front();
        let fault = step.map_or(Fault::Reject, |(_, fault)| fault);
        let valid = step.is_some_and(|(expected, _)| id == expected)
            && (kind == LOOKUP) == matches!(fault, Fault::NotFound | Fault::Unavailable);
        journal::record(
            &self.db,
            Event {
                kind,
                id: Some(id),
                protocol,
                body: &body,
                accepted: valid && kind != LOOKUP && !matches!(fault, Fault::Reject),
                valid,
            },
            self.effects,
        )?;
        match fault {
            Fault::NotFound => reply(socket, id, 2).await,
            Fault::Unavailable => reply(socket, id, 3).await,
            Fault::Suppress => {
                // Keep the connection open. Sending EOF here would let the client recover.
                self.suppressed.push(socket);
                self.events
                    .send(id)
                    .map_err(|_| io::ErrorKind::BrokenPipe.into())
            }
            Fault::Defer if self.deferred.is_none() => {
                self.deferred = Some((id, socket));
                Ok(())
            }
            Fault::Partial => socket.write_u64(id).await,
            Fault::Stale(previous) if previous != id => reply(socket, previous, 0).await,
            Fault::Malformed => reply(socket, id, 255).await,
            Fault::Reject => reply(socket, id, 1).await,
            Fault::Reply => reply(socket, id, 0).await,
            _ => Err(io::Error::other("invalid response script")),
        }
    }
}

async fn reply(mut socket: TcpStream, id: u64, status: u8) -> io::Result<()> {
    socket.write_u64(id).await?;
    socket.write_u8(status).await
}
