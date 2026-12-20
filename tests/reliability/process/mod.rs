//! Each phase runs one ignored libtest entry in a fresh process. Only the parent
//! owns the directory. A process kill does not simulate loss of power.

use std::env;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

const CONTROL: &str = "EVOLITE_RELIABILITY_CONTROL";
const PHASE: &str = "EVOLITE_RELIABILITY_PHASE";
const DATABASE: &str = "client.sqlite";
const TIMEOUT: Duration = Duration::from_secs(30);

pub(super) enum Stop<'a> {
    /// Kill while the child is blocked inside its local barrier.
    Crash,
    /// Release the same barrier and require a successful return.
    Resume,
    /// Require a successful return without a local barrier.
    Finish,
    /// Poll the independent receiver for this attempt's durable acceptance
    /// and withheld reply. The probe must never block or consume a stale event.
    Receiver(&'a mut dyn FnMut() -> io::Result<bool>),
}

pub(super) struct Harness {
    root: PathBuf,
    launch: u64,
    timeout: Duration,
}

impl Harness {
    pub(super) fn new() -> io::Result<Self> {
        if env::var_os(CONTROL).is_some() {
            return Err(io::Error::other("nested process harness"));
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|_| io::Error::other("temporary name unavailable"))?;
        let name = format!("reliability-{:032x}", u128::from_le_bytes(bytes));
        let root = std::path::absolute(env::temp_dir())?.join(name);
        // Never adopt or clean a directory that already exists.
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&root)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&root)?;
        Ok(Self {
            root,
            launch: 0,
            timeout: TIMEOUT,
        })
    }

    pub(super) fn root(&self) -> &Path {
        &self.root
    }

    /// Single-database fixture only. Real scenarios use the full layout under root().
    pub(super) fn db_path(&self) -> PathBuf {
        self.root().join(DATABASE)
    }

    pub(super) fn run(&mut self, exact_test: &str, phase: &str, stop: Stop<'_>) -> io::Result<()> {
        if exact_test.is_empty() || exact_test.starts_with('-') || phase.is_empty() {
            return Err(io::Error::other("missing child test or phase"));
        }
        // Markers are single-use, even when a phase is repeated after a failure.
        self.launch += 1;
        let control = self.root.join(format!("run-{}", self.launch));
        fs::create_dir(&control)?;
        let deadline = Instant::now() + self.timeout;
        let mut client = Client(
            Command::new(env::current_exe()?)
                .args(["--ignored", "--exact", exact_test, "--test-threads=1"])
                .env(CONTROL, &control)
                .env(PHASE, phase)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()?,
        );
        client.supervise(&control, deadline, stop)
    }

    pub(super) fn close(mut self) -> io::Result<()> {
        fs::remove_dir_all(&self.root)?;
        self.root.clear();
        Ok(())
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        if !self.root.as_os_str().is_empty() {
            let _ = fs::remove_dir_all(&self.root);
        }
    }
}

struct Client(Child);

impl Drop for Client {
    fn drop(&mut self) {
        // A failed probe, timeout or parent panic must not leave the client
        // holding the database open when the parent removes its directory.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.kill_and_wait();
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::Error::new(io::ErrorKind::TimedOut, "child deadline"));
    }
    Ok(left)
}

fn next_poll(deadline: Instant) -> io::Result<()> {
    // Throttle polling only. Elapsed time can never satisfy a barrier.
    std::thread::park_timeout(remaining(deadline)?.min(Duration::from_millis(5)));
    Ok(())
}

impl Client {
    fn require_live(&mut self, control: &Path, deadline: Instant) -> io::Result<()> {
        let returned = control.join("done").try_exists()?;
        let status = self.0.try_wait()?;
        if status.is_some_and(|exit| !exit.success()) {
            return Err(io::Error::other("child test failed"));
        }
        if returned || status.is_some() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "child returned before crash or release",
            ));
        }
        remaining(deadline)?;
        Ok(())
    }

    fn kill_and_wait(&mut self) -> io::Result<ExitStatus> {
        // Child::wait closes stdin before waiting. Keep the writer alive so
        // EOF cannot release the child while termination is still pending.
        self.0.kill()?;
        let input = self.0.stdin.take();
        let status = self.0.wait();
        drop(input);
        status
    }

    fn finish(&mut self, control: &Path, deadline: Instant, released: bool) -> io::Result<()> {
        loop {
            if !released && control.join("blocked").try_exists()? {
                return Err(io::Error::other("unexpected local barrier"));
            }
            if let Some(status) = self.0.try_wait()? {
                remaining(deadline)?;
                if !status.success() {
                    return Err(io::Error::other("child test failed"));
                }
                // libtest exits successfully when --exact selected zero tests.
                if !control.join("entered").try_exists()? || !control.join("done").try_exists()? {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "missing child completion",
                    ));
                }
                return Ok(());
            }
            next_poll(deadline)?;
        }
    }

    fn supervise(
        &mut self,
        control: &Path,
        deadline: Instant,
        mut stop: Stop<'_>,
    ) -> io::Result<()> {
        if matches!(stop, Stop::Finish) {
            return self.finish(control, deadline, false);
        }
        let entered = control.join("entered");
        let blocked = control.join("blocked");
        loop {
            let started = entered.try_exists()?;
            self.require_live(control, deadline)?;
            let reached = match &mut stop {
                Stop::Receiver(probe) if started => {
                    let confirmed = probe()?;
                    if blocked.try_exists()? {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "expected an external barrier",
                        ));
                    }
                    confirmed
                }
                Stop::Crash | Stop::Resume => started && blocked.try_exists()?,
                _ => false,
            };
            if reached {
                break;
            }
            next_poll(deadline)?;
        }
        self.require_live(control, deadline)?;
        if !matches!(stop, Stop::Resume) {
            let status = self.kill_and_wait()?;
            return verify_kill(status, control);
        }
        self.0
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("missing control pipe"))?
            .write_all(b"R")?;
        self.finish(control, deadline, true)
    }
}

fn verify_kill(status: ExitStatus, control: &Path) -> io::Result<()> {
    // kill() can succeed for an already exited child. Check both the OS
    // outcome and a return racing the last liveness check.
    if status.success() || control.join("done").try_exists()? {
        return Err(io::Error::other("child returned during kill"));
    }
    #[cfg(unix)]
    if std::os::unix::process::ExitStatusExt::signal(&status) != Some(9) {
        return Err(io::Error::other("child did not exit by SIGKILL"));
    }
    // The pinned Rust standard library calls TerminateProcess(handle, 1).
    // A libtest failure (101) or an exception must not count as a kill.
    #[cfg(windows)]
    if status.code() != Some(1) {
        return Err(io::Error::other("unexpected Windows termination code"));
    }
    Ok(())
}

pub(super) struct Context {
    control: PathBuf,
    phase: String,
}

impl Context {
    /// Shared across launches, including every store used by the scenario.
    pub(super) fn root(&self) -> &Path {
        self.control.parent().expect("missing scenario root")
    }

    pub(super) fn db_path(&self) -> PathBuf {
        self.root().join(DATABASE)
    }

    pub(super) fn phase(&self) -> &str {
        &self.phase
    }

    pub(super) fn barrier(&self) {
        File::create_new(self.control.join("blocked")).expect("duplicate or failed barrier");
        let mut byte = [0];
        io::stdin().read_exact(&mut byte).expect("parent lost");
        assert_eq!(byte, *b"R");
    }
}

/// Call from an ignored test. Completion must follow the scenario's own checks
/// and teardown, including joining any worker threads it started. Return or
/// panic normally. Never set the process exit code from a scenario.
pub(super) fn child(scenario: impl FnOnce(&Context)) {
    let ctx = Context {
        control: env::var_os(CONTROL).expect("parent required").into(),
        phase: env::var(PHASE).expect("phase required"),
    };
    File::create_new(ctx.control.join("entered")).expect("invalid child launch");
    scenario(&ctx);
    File::create_new(ctx.control.join("done")).expect("missing completion");
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::{Connection, OpenFlags};

    const ENTRY: &str = "reliability::process::tests::scenario_child";

    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            fs::write(&self.0, b"closed").expect("record normal teardown");
        }
    }

    fn trace(db: &Connection) -> String {
        db.query_row(
            "SELECT group_concat(event, ',') FROM (SELECT event FROM trace ORDER BY rowid)",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn reopen(path: &Path) -> Connection {
        Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE).unwrap()
    }

    // Exercise SQLite commit boundaries only. No wallet state machine lives here.
    fn hold_transaction(ctx: &Context, mut db: Connection) {
        let _cleanup = Cleanup(ctx.root().join("cleanup"));
        let tx = db.transaction().unwrap();
        tx.execute("INSERT INTO trace VALUES ('released')", [])
            .unwrap();
        ctx.barrier();
        tx.commit().unwrap();
    }

    #[test]
    #[ignore = "private subprocess entry"]
    fn scenario_child() {
        child(|ctx| {
            assert!(Harness::new().is_err());
            match ctx.phase() {
                "write" => {
                    let db = Connection::open(ctx.db_path()).unwrap();
                    let mode: String = db
                        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
                        .unwrap();
                    assert_eq!(mode, "wal");
                    db.execute_batch(
                        "PRAGMA synchronous=FULL;
                         CREATE TABLE trace(event TEXT NOT NULL);
                         INSERT INTO trace VALUES ('committed');",
                    )
                    .unwrap();
                    hold_transaction(ctx, db);
                }
                "interrupt" => {
                    let db = reopen(&ctx.db_path());
                    assert_eq!(trace(&db), "committed");
                    db.execute("INSERT INTO trace VALUES ('interrupted')", [])
                        .unwrap();
                    hold_transaction(ctx, db);
                }
                "recover" | "retry" => {
                    let db = reopen(&ctx.db_path());
                    let expected = if ctx.phase() == "retry" {
                        "committed,interrupted"
                    } else {
                        "committed"
                    };
                    assert_eq!(trace(&db), expected);
                    db.execute("INSERT INTO trace VALUES ('reopened')", [])
                        .unwrap();
                }
                "verify" => assert_eq!(trace(&reopen(&ctx.db_path())), "committed,reopened"),
                "verify_retry" => assert_eq!(
                    trace(&reopen(&ctx.db_path())),
                    "committed,interrupted,reopened"
                ),
                "return" => (),
                "wait" => {
                    // Hold an exclusive lock until the parent terminates this process.
                    let db = Connection::open(ctx.db_path()).unwrap();
                    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
                    File::create_new(ctx.root().join("waiting")).unwrap();
                    let mut byte = [0];
                    io::stdin().read_exact(&mut byte).unwrap();
                    panic!("unexpected release");
                }
                _ => panic!("unknown phase"),
            }
        });
    }

    fn require_no_cleanup(harness: &Harness) -> io::Result<()> {
        if harness.root().join("cleanup").try_exists()? {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "cleanup ran"));
        }
        Ok(())
    }

    #[test]
    fn crash_then_reopen_twice() -> io::Result<()> {
        let mut harness = Harness::new()?;
        let root = harness.root().to_owned();
        harness.run(ENTRY, "write", Stop::Crash)?;
        require_no_cleanup(&harness)?;
        assert!(harness.db_path().is_file());
        harness.run(ENTRY, "recover", Stop::Finish)?;
        harness.run(ENTRY, "verify", Stop::Finish)?;
        harness.close()?;
        assert!(!root.try_exists()?);
        Ok(())
    }

    #[test]
    fn crash_during_recovery_then_reopen_twice() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.run(ENTRY, "write", Stop::Crash)?;
        require_no_cleanup(&harness)?;
        harness.run(ENTRY, "interrupt", Stop::Crash)?;
        require_no_cleanup(&harness)?;
        harness.run(ENTRY, "retry", Stop::Finish)?;
        harness.run(ENTRY, "verify_retry", Stop::Finish)?;
        harness.close()
    }

    #[test]
    fn clean_close_fails_crash_check() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.run(ENTRY, "write", Stop::Resume)?;
        let error = require_no_cleanup(&harness).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(trace(&reopen(&harness.db_path())), "committed,released");
        harness.close()
    }

    #[cfg(any(unix, windows))]
    #[test]
    fn rejects_normal_exit_failure_and_return_racing_kill() -> io::Result<()> {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;

        let harness = Harness::new()?;
        let control = harness.root();
        #[cfg(unix)]
        let (failure, killed) = (101 << 8, 9);
        #[cfg(windows)]
        let (failure, killed) = (101, 1);
        verify_kill(ExitStatus::from_raw(0), control).unwrap_err();
        verify_kill(ExitStatus::from_raw(failure), control).unwrap_err();
        verify_kill(ExitStatus::from_raw(killed), control)?;
        File::create_new(control.join("done"))?;
        verify_kill(ExitStatus::from_raw(killed), control).unwrap_err();
        harness.close()
    }

    #[test]
    fn receiver_probe_must_confirm_before_kill() -> io::Result<()> {
        let mut harness = Harness::new()?;
        // A synthetic probe tests the polling contract only.
        let mut replies = [false, true].into_iter();
        let mut probe = || Ok(replies.next().expect("confirmation already consumed"));
        harness.run(ENTRY, "wait", Stop::Receiver(&mut probe))?;
        assert!(replies.next().is_none());
        harness.close()
    }

    #[test]
    fn local_barrier_cannot_replace_receiver_confirmation() -> io::Result<()> {
        let mut harness = Harness::new()?;
        let mut pending = || Ok(false);
        let error = harness
            .run(ENTRY, "write", Stop::Receiver(&mut pending))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert_eq!(trace(&reopen(&harness.db_path())), "committed");
        harness.close()
    }

    #[test]
    fn receiver_error_reaps_child_and_cleans_only_its_directory() -> io::Result<()> {
        let other = Harness::new()?;
        let sentinel = other.root().join("keep");
        fs::write(&sentinel, b"other")?;
        let root = {
            let mut harness = Harness::new()?;
            let root = harness.root().to_owned();
            let mut probe = || {
                if root.join("waiting").try_exists()? {
                    return Err(io::Error::from(io::ErrorKind::BrokenPipe));
                }
                Ok(false)
            };
            let error = harness
                .run(ENTRY, "wait", Stop::Receiver(&mut probe))
                .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            let db = reopen(&harness.db_path());
            db.busy_timeout(Duration::ZERO).unwrap();
            db.execute_batch("BEGIN EXCLUSIVE; ROLLBACK;").unwrap();
            root
        };
        assert!(!root.try_exists()?);
        assert_eq!(fs::read(sentinel)?, b"other");
        other.close()
    }

    #[test]
    fn rejects_missing_test_and_early_return() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.run(ENTRY, "return", Stop::Finish)?;
        let missing = harness
            .run("reliability::process::missing", "return", Stop::Finish)
            .unwrap_err();
        assert_eq!(missing.kind(), io::ErrorKind::InvalidData);
        let mut pending = || Ok(false);
        for stop in [Stop::Crash, Stop::Resume, Stop::Receiver(&mut pending)] {
            let early = harness.run(ENTRY, "return", stop).unwrap_err();
            assert_eq!(early.kind(), io::ErrorKind::UnexpectedEof);
        }
        harness.close()
    }

    #[test]
    fn expired_deadline_never_confirms_a_barrier() -> io::Result<()> {
        let mut harness = Harness::new()?;
        harness.timeout = Duration::ZERO;
        let mut probe = || -> io::Result<bool> { panic!("late probe") };
        let error = harness
            .run(ENTRY, "wait", Stop::Receiver(&mut probe))
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        harness.close()
    }
}
