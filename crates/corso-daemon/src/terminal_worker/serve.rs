//! The worker itself. It listens to one daemon at a time, and lives until its last terminal ends.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use corso_system::files;
use corso_system::lock_file::boot_id;
use corso_system::processes::{Inspected, ProcessId, inspect};
use corso_terminals::{CannotStart, Host, Id, News, Opened, Request as Opening, Starter};
use futures_util::future::join_all;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::unix::OwnedWriteHalf;
use tokio::net::{UnixListener, UnixStream};
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::time::{Instant, interval, sleep_until, timeout};

use super::link::PATIENCE;
use super::messages::{
    Asked, Hello, Known, Number, Reply, Request, Said, VERSION, VERSION_OVERRIDE, Welcome,
};
use super::record::{self, Record, RecordId, TerminalProgram, folder, path_of};
use super::{frames, socket};

/// How long a new worker waits for the daemon that started it.
const FIRST_DAEMON: Duration = Duration::from_secs(30);
/// How often a worker without a daemon looks for its record. Without it, no daemon can find the
/// worker any more.
const LOOK: Duration = Duration::from_secs(10);
/// A daemon that does not take this much is cut off. It asks for everything again when it is back.
const BEHIND: usize = 4 * 1024 * 1024;
/// Programs wait while the daemon has more than this to take. Otherwise a lot of output cuts off a
/// daemon that is only slower than they are, and with it everybody who watches a terminal.
///
/// Paseo needs no such number: its worker reads, draws and sends in one thread, so programs wait for
/// that. In a flood of 32 MB its daemon was never more than 0.8 MB behind. This is about as much, and
/// far enough from [`BEHIND`].
const ENOUGH: usize = 1024 * 1024;
/// How long programs wait for a daemon that takes too little. Then it is cut off, so that they go on
/// without it. In Paseo they go on at once, until the daemon is [`BEHIND`]. This is the time that a
/// daemon has to answer a first message too, and even a busy one takes [`ENOUGH`] in it.
const LONGEST_WAIT: Duration = PATIENCE;
/// How long programs have to end by themselves, and then by force.
const LIMIT: Duration = Duration::from_secs(2);
const LIMIT_OF_FORCE: Duration = Duration::from_secs(1);

/// What a worker is started with.
pub struct Setup {
    pub home: PathBuf,
    pub record: RecordId,
    pub runtime: Option<String>,
    pub starter: Starter,
}

/// A worker that listens already.
pub struct Worker {
    board: Arc<Board>,
    host: Arc<Host>,
    /// Terminals are opened one after the other, so that each gets a number of its own.
    opening: tokio::sync::Mutex<()>,
    opens: AtomicUsize,
    listener: UnixListener,
}

/// What the terminals write to while they change.
struct Board {
    home: PathBuf,
    record: Mutex<Record>,
    /// Whether the record is gone for good. Held while it is written.
    is_retired: tokio::sync::Mutex<bool>,
    tokens: Mutex<HashMap<Id, String>>,
    daemon: Mutex<Option<Daemon>>,
    /// Whether the daemon has more than [`ENOUGH`] to take.
    is_behind: watch::Sender<bool>,
    had_daemon: AtomicBool,
    /// Counts the news, without output.
    count: AtomicU64,
    /// Something happened that can be the end of the worker.
    changed: Notify,
    /// Somebody asked for the end.
    finished: Notify,
}

/// The daemon that the worker listens to.
struct Daemon {
    turn: Turn,
    queue: mpsc::UnboundedSender<Item>,
    behind: Arc<AtomicUsize>,
    /// The connection ends without this.
    _stays: oneshot::Sender<()>,
}

/// Tells one connection from the next.
type Turn = Arc<()>;

enum Item {
    News(Vec<u8>),
    Reply(Vec<u8>),
    /// Answered once everything before it is on its way.
    Written(oneshot::Sender<()>),
}

/// Runs a worker until it ends. `ready` hears where it listens.
pub async fn serve(setup: Setup, ready: impl FnOnce(&Path)) -> io::Result<()> {
    let mut terminate = signal(SignalKind::terminate())?;
    let worker = Worker::start(setup)?;
    ready(&worker.board.record().socket_path);
    let worker = Arc::new(worker);
    tokio::select! {
        () = worker.run() => {}
        _ = terminate.recv() => worker.end_all().await,
    }
    worker.board.retire().await
}

impl Worker {
    pub fn start(setup: Setup) -> io::Result<Self> {
        let Setup {
            home,
            record,
            runtime,
            starter,
        } = setup;
        files::private_folder(&folder(&home))?;
        let pid = ProcessId::own();
        let (socket_path, listener) = socket::listen(&home, pid, &record)?;
        let version = std::env::var(VERSION_OVERRIDE).ok();
        let version = version.filter(|version| !version.is_empty());
        let version = match version.map(|version| version.parse()) {
            Some(Ok(version)) => version,
            Some(Err(_)) => {
                let message = format!("{VERSION_OVERRIDE} is not an integer");
                return Err(io::Error::other(message));
            }
            None => VERSION,
        };
        let record = Record {
            record_id: record,
            pid,
            boot_id: boot_id(),
            created_at: format!("{:.3}", jiff::Timestamp::now()),
            protocol_version: version.into(),
            paseo_version: env!("CARGO_PKG_VERSION").into(),
            socket_path,
            secret: BASE64_URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()),
            runtime,
            terminals: vec![],
            closing: None,
        };
        record::write(&path_of(&home, pid), &record)?;
        let board = Arc::new(Board {
            home,
            record: Mutex::new(record),
            is_retired: tokio::sync::Mutex::new(false),
            tokens: Mutex::default(),
            daemon: Mutex::default(),
            is_behind: watch::Sender::default(),
            had_daemon: AtomicBool::new(false),
            count: AtomicU64::new(0),
            changed: Notify::new(),
            finished: Notify::new(),
        });
        let hearing = Arc::clone(&board);
        let is_behind = board.is_behind.subscribe();
        Ok(Self {
            board,
            host: Arc::new(Host::new(
                starter,
                move |news| hearing.hear(news),
                is_behind,
            )),
            opening: tokio::sync::Mutex::default(),
            opens: AtomicUsize::new(0),
            listener,
        })
    }

    /// Returns when the worker is not needed any more.
    pub async fn run(self: &Arc<Self>) {
        let first = Instant::now() + FIRST_DAEMON;
        let mut look = interval(LOOK);
        loop {
            // The first daemon can say who it is at any time from here on.
            let had_daemon = || self.board.had_daemon.load(Ordering::Relaxed);
            tokio::select! {
                connection = self.listener.accept() => match connection {
                    Ok((connection, _)) => {
                        tokio::spawn(Arc::clone(self).talk(connection));
                    }
                    Err(error) => {
                        tracing::error!(%error, "a daemon cannot connect");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                    }
                },
                () = self.board.changed.notified() => {
                    if had_daemon() && self.is_idle() {
                        return;
                    }
                }
                () = sleep_until(first), if !had_daemon() => {
                    if self.is_idle() {
                        return;
                    }
                }
                _ = look.tick() => {
                    let is_alone = self.board.daemon().is_none();
                    let own = path_of(&self.board.home, ProcessId::own());
                    if is_alone && matches!(own.try_exists(), Ok(false)) {
                        tracing::warn!("the record is gone, so all terminals end");
                        self.end_all().await;
                        return;
                    }
                }
                () = self.board.finished.notified() => return,
            }
        }
    }

    fn is_idle(&self) -> bool {
        self.board.daemon().is_none()
            && self.opens.load(Ordering::SeqCst) == 0
            && self.host.is_empty()
    }

    async fn end_all(&self) {
        // One that is just opening ends too.
        let _no_more = self.opening.lock().await;
        let all = self.host.all();
        let end = |id| async move { self.host.end(&id, LIMIT, LIMIT_OF_FORCE).await };
        join_all(all.into_iter().map(|one| end(one.terminal.id))).await;
    }

    async fn talk(self: Arc<Self>, connection: UnixStream) {
        let (from, mut to) = connection.into_split();
        let mut from = BufReader::new(from);
        let hello = timeout(PATIENCE, frames::read::<Hello>(&mut from)).await;
        let Ok(Ok(Some(hello))) = hello else { return };
        if !self.board.is_secret(&hello.secret) {
            return;
        }
        let welcome = Welcome {
            pid: ProcessId::own(),
        };
        let welcome = frames::frame(&welcome).unwrap_or_default();
        if to.write_all(&welcome).await.is_err() {
            return;
        }
        let turn = Turn::default();
        let (queue, items) = mpsc::unbounded_channel();
        let (stays, replaced) = oneshot::channel();
        let behind = Arc::<AtomicUsize>::default();
        let daemon = Daemon {
            turn: Arc::clone(&turn),
            queue,
            behind: Arc::clone(&behind),
            _stays: stays,
        };
        // The one before is cut off.
        *self.board.daemon() = Some(daemon);
        self.board.pace();
        self.board.had_daemon.store(true, Ordering::Relaxed);
        let listen = async {
            while let Some(asked) = frames::read::<Asked>(&mut from).await? {
                self.act(asked, &turn);
            }
            io::Result::Ok(())
        };
        let ended = tokio::select! {
            ended = listen => ended,
            ended = write(to, items, |news| {
                behind.fetch_sub(news, Ordering::Relaxed);
                self.board.pace();
            }) => ended,
            () = self.board.is_stuck() => Err(io::ErrorKind::TimedOut.into()),
            _ = replaced => Ok(()),
        };
        if let Err(error) = ended {
            tracing::warn!(%error, "the connection to the daemon broke");
        }
        self.board
            .daemon()
            .take_if(|now| Arc::ptr_eq(&now.turn, &turn));
        self.board.pace();
        self.board.changed.notify_one();
    }

    fn act(self: &Arc<Self>, Asked { number, request }: Asked, turn: &Turn) {
        let host = &self.host;
        let reply = match request {
            Request::Open { terminal, token } => {
                self.opens.fetch_add(1, Ordering::SeqCst);
                return self.later(number, turn, async move |worker| {
                    let opened = worker.open(*terminal, token).await;
                    worker.opens.fetch_sub(1, Ordering::SeqCst);
                    worker.board.changed.notify_one();
                    opened
                        .map(|(opened, title)| Reply::Opened(opened, title))
                        .map_err(|error| error.to_string())
                });
            }
            Request::End {
                terminal,
                limit,
                limit_of_force,
            } => {
                return self.later(number, turn, async move |worker| {
                    worker.host.end(&terminal, limit, limit_of_force).await;
                    Ok(Reply::Done)
                });
            }
            Request::Shutdown => {
                let (worker, turn) = (Arc::clone(self), Arc::clone(turn));
                tokio::spawn(async move {
                    worker.end_all().await;
                    worker.board.reply(number, Ok(Reply::Done), &turn);
                    worker.board.written().await;
                    worker.board.finished.notify_one();
                });
                return;
            }
            Request::Input { terminal, text } => {
                host.input(&terminal, &text);
                Reply::Done
            }
            Request::Resize { terminal, size } => {
                host.resize(&terminal, size);
                Reply::Done
            }
            Request::Palette { terminal, palette } => {
                host.set_palette(&terminal, palette);
                Reply::Done
            }
            Request::Rename { terminal, title } => {
                Reply::Renamed(host.choose_title(&terminal, &title))
            }
            Request::Report { terminal, reported } => {
                host.report(&terminal, reported);
                Reply::Done
            }
            Request::Seen(terminal) => {
                host.clear_attention(&terminal);
                Reply::Done
            }
            Request::Kill(terminal) => {
                host.kill(&terminal);
                Reply::Done
            }
            Request::Cut { terminal, history } => Reply::Cut(host.cut(&terminal, history)),
            Request::Lines {
                terminal,
                start,
                end,
            } => Reply::Lines(host.lines(&terminal, start, end).unwrap_or_default()),
            Request::All => return self.tell_all(number, turn),
        };
        self.board.reply(number, Ok(reply), turn);
    }

    /// The news before this are in the list, and the news after it are not.
    fn tell_all(&self, number: Number, turn: &Turn) {
        loop {
            let count = self.board.count.load(Ordering::SeqCst);
            let listed = self.host.all();
            let tokens = lock(&self.board.tokens).clone();
            let known = listed.into_iter().map(|listed| Known {
                token: tokens.get(&listed.terminal.id).cloned(),
                listed,
            });
            let frame = frame_of(number, Ok(Reply::All(known.collect())));
            // News need this too, so none can come in between.
            let daemon = self.board.daemon();
            if self.board.count.load(Ordering::SeqCst) == count {
                return Board::send(&daemon, frame, turn);
            }
        }
    }

    /// Answers when it is done, while other requests go on.
    fn later<F>(
        self: &Arc<Self>,
        number: Number,
        turn: &Turn,
        act: impl FnOnce(Arc<Self>) -> F + Send + 'static,
    ) where
        F: Future<Output = Result<Reply, String>> + Send,
    {
        let (worker, turn) = (Arc::clone(self), Arc::clone(turn));
        tokio::spawn(async move {
            let reply = act(Arc::clone(&worker)).await;
            worker.board.reply(number, reply, &turn);
        });
    }

    async fn open(
        &self,
        request: Opening,
        token: String,
    ) -> Result<(Opened, Option<String>), CannotStart> {
        let _one_after_the_other = self.opening.lock().await;
        let id = request.id.clone();
        let started = self.host.start(request).await?;
        lock(&self.board.tokens).insert(id.clone(), token);
        // Written down before anybody uses it, so that it can always be ended.
        if let Err(error) = self.board.note(started.opened()).await {
            lock(&self.board.tokens).remove(&id);
            self.board.forget(&id);
            started.end(LIMIT, LIMIT_OF_FORCE).await;
            return Err(error.into());
        }
        Ok(self.host.announce(started))
    }
}

/// Never returns `Ok` before the daemon is replaced.
async fn write(
    mut to: OwnedWriteHalf,
    mut items: mpsc::UnboundedReceiver<Item>,
    has_taken: impl Fn(usize),
) -> io::Result<()> {
    let mut frames = vec![];
    while let Some(mut item) = items.recv().await {
        let mut news = 0;
        let mut waiting = None;
        // A program can write a lot in small parts.
        loop {
            match item {
                Item::News(frame) => {
                    news += frame.len();
                    frames.extend(frame);
                }
                Item::Reply(frame) => frames.extend(frame),
                Item::Written(waits) => {
                    waiting = Some(waits);
                    break;
                }
            }
            match items.try_recv() {
                Ok(next) if frames.len() < 256 * 1024 => item = next,
                Ok(next) => {
                    to.write_all(&frames).await?;
                    has_taken(news);
                    (frames, news) = (vec![], 0);
                    item = next;
                }
                Err(_) => break,
            }
        }
        to.write_all(&frames).await?;
        has_taken(news);
        frames.clear();
        if let Some(waits) = waiting {
            let _ = waits.send(());
        }
    }
    Ok(())
}

impl Board {
    /// A terminal waits while this runs.
    fn hear(self: &Arc<Self>, news: News) {
        let ended = match &news {
            News::Exited(id, _) => Some(id.clone()),
            _ => None,
        };
        if !matches!(news, News::Output { .. }) {
            self.count.fetch_add(1, Ordering::SeqCst);
        }
        self.say(&Said::News(news));
        if let Some(id) = ended {
            lock(&self.tokens).remove(&id);
            self.forget(&id);
            let board = Arc::clone(self);
            tokio::spawn(async move {
                if let Err(error) = board.publish().await {
                    tracing::error!(%error, "the record cannot be written");
                }
                board.changed.notify_one();
            });
        }
    }

    fn say(&self, said: &Said) {
        let mut daemon = self.daemon();
        let Some(now) = &*daemon else { return };
        let frame = match frames::frame(said) {
            Ok(frame) => frame,
            Err(error) => return tracing::error!(%error, "the daemon misses something"),
        };
        let behind = now.behind.fetch_add(frame.len(), Ordering::Relaxed);
        if behind > BEHIND {
            tracing::warn!("the daemon does not keep up, so it has to connect again");
            *daemon = None;
        } else {
            let _ = now.queue.send(Item::News(frame));
        }
        drop(daemon);
        self.pace();
    }

    /// Lets the programs write or wait, whatever the daemon needs now.
    fn pace(&self) {
        // Held until it is said, so that the last word is the right one.
        let daemon = self.daemon();
        let behind = daemon
            .as_ref()
            .map(|now| now.behind.load(Ordering::Relaxed));
        let is_behind = behind.is_some_and(|behind| behind > ENOUGH);
        self.is_behind
            .send_if_modified(|before| std::mem::replace(before, is_behind) != is_behind);
    }

    /// Returns when the daemon has been behind for too long.
    async fn is_stuck(&self) {
        let mut is_behind = self.is_behind.subscribe();
        loop {
            let _ = is_behind.wait_for(|is_behind| *is_behind).await;
            let caught_up = is_behind.wait_for(|is_behind| !is_behind);
            if timeout(LONGEST_WAIT, caught_up).await.is_err() {
                return;
            }
        }
    }

    fn reply(&self, number: Number, reply: Result<Reply, String>, turn: &Turn) {
        let frame = frame_of(number, reply);
        Self::send(&self.daemon(), frame, turn);
    }

    /// Only the daemon that asked gets it.
    fn send(daemon: &Option<Daemon>, frame: Vec<u8>, turn: &Turn) {
        let asked = daemon.as_ref().filter(|now| Arc::ptr_eq(&now.turn, turn));
        if let Some(now) = asked {
            let _ = now.queue.send(Item::Reply(frame));
        }
    }

    /// Returns when the daemon has everything, or is gone.
    async fn written(&self) {
        let (sender, written) = oneshot::channel();
        if let Some(now) = &*self.daemon() {
            let _ = now.queue.send(Item::Written(sender));
        }
        let _ = timeout(PATIENCE, written).await;
    }

    fn is_secret(&self, secret: &str) -> bool {
        // The time that this takes says nothing about where the two differ.
        Sha256::digest(secret) == Sha256::digest(&self.record().secret)
    }

    async fn note(&self, opened: &Opened) -> io::Result<()> {
        let process = i32::try_from(opened.process).ok();
        let Some(pid) = process.and_then(|process| process.try_into().ok()) else {
            return Err(io::Error::other("the terminal has no program"));
        };
        let started_at = match inspect(pid).await {
            // It ended already.
            Inspected::Gone => return Ok(()),
            Inspected::Alive { started_at, .. } => started_at,
            Inspected::Failed(error) => {
                tracing::error!(error, %pid, "no force can be used against this program later");
                None
            }
        };
        self.record().terminals.push(TerminalProgram {
            id: opened.id.clone(),
            pid,
            started_at,
        });
        self.publish().await
    }

    fn forget(&self, id: &Id) {
        self.record().terminals.retain(|one| one.id != *id);
    }

    async fn publish(&self) -> io::Result<()> {
        let is_retired = self.is_retired.lock().await;
        if *is_retired {
            return Ok(());
        }
        let record = self.record().clone();
        let path = path_of(&self.home, record.pid);
        tokio::task::spawn_blocking(move || record::write(&path, &record)).await?
    }

    /// Takes the record and the socket away.
    async fn retire(&self) -> io::Result<()> {
        *self.is_retired.lock().await = true;
        let record = self.record();
        record::remove(&path_of(&self.home, record.pid))?;
        record::remove(&record.socket_path)
    }

    fn record(&self) -> MutexGuard<'_, Record> {
        lock(&self.record)
    }

    fn daemon(&self) -> MutexGuard<'_, Option<Daemon>> {
        lock(&self.daemon)
    }
}

fn frame_of(number: Number, reply: Result<Reply, String>) -> Vec<u8> {
    let frame = frames::frame(&Said::Reply(number, reply));
    let too_long = |error: io::Error| frames::frame(&Said::Reply(number, Err(error.to_string())));
    frame.or_else(too_long).unwrap_or_default()
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
pub mod tests {
    use corso_screen::{Palette, Size};

    use super::super::launch::Launch;
    use super::super::link::Link;
    use super::*;

    /// A worker without a process of its own. It ends with the test.
    pub fn launch_inside(home: &Path) -> Launch {
        let home = home.to_owned();
        Box::new(move || {
            let home = home.clone();
            Box::pin(async move {
                let worker = Worker::start(Setup {
                    home,
                    record: RecordId::new(),
                    runtime: None,
                    // The daemon's own program is not there for unit tests.
                    starter: Starter {
                        program: "/bin/sh".into(),
                        arguments: vec!["-c".into(), "cd \"$0\" && exec \"$@\"".into()],
                    },
                })?;
                let worker = Arc::new(worker);
                let record = worker.board.record().clone();
                let socket = Socket(record.socket_path.clone());
                tokio::spawn(async move {
                    let _socket = socket;
                    worker.run().await;
                    worker.board.retire().await.unwrap();
                });
                Ok(record)
            })
        })
    }

    /// It can be outside of the folder of the test.
    struct Socket(PathBuf);

    impl Drop for Socket {
        fn drop(&mut self) {
            let _ = record::remove(&self.0);
        }
    }

    struct Home(PathBuf);

    impl Home {
        fn new() -> Self {
            let name = format!("corso-serve-{}", uuid::Uuid::new_v4());
            let home = std::env::temp_dir().join(name);
            std::fs::create_dir(&home).unwrap();
            Self(home)
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Much more than a daemon may be behind.
    const LOT: usize = 8 * 1024 * 1024;

    /// A daemon with a terminal that writes a lot, all of it after the daemon knows the terminal.
    async fn flooded(home: &Path) -> Link {
        let record = launch_inside(home)().await.unwrap();
        let mut link = Link::open(&record, PATIENCE).await.unwrap();
        let script = format!("read line; head -c {LOT} /dev/zero | tr '\\0' x");
        let terminal = Opening {
            id: Id::new("t"),
            cwd: "/".into(),
            workspace: "w".into(),
            name: None,
            title: None,
            command: Some(("/bin/sh".into(), vec!["-c".into(), script])),
            environment: Default::default(),
            start: Default::default(),
            size: Size::new(80, 24),
            palette: Palette::default(),
        };
        let request = Request::Open {
            terminal: Box::new(terminal),
            token: "token".into(),
        };
        ask(&mut link, 1, request).await;
        loop {
            match frames::read::<Said>(&mut link.from).await.unwrap() {
                Some(Said::Reply(_, reply)) => break assert!(reply.is_ok(), "{reply:?}"),
                Some(Said::News(_)) => {}
                None => panic!("the worker is gone"),
            }
        }
        let request = Request::Input {
            terminal: Id::new("t"),
            text: "\r".into(),
        };
        ask(&mut link, 2, request).await;
        link
    }

    async fn ask(link: &mut Link, number: u64, request: Request) {
        let number = Number(number);
        let asked = frames::frame(&Asked { number, request }).unwrap();
        link.to.write_all(&asked).await.unwrap();
    }

    /// Returns how much a daemon gets until the connection or the terminal ends, and whether it was
    /// the terminal.
    async fn drain(link: &mut Link) -> (usize, bool) {
        let mut length = 0;
        while let Ok(Some(said)) = frames::read::<Said>(&mut link.from).await {
            match said {
                Said::News(News::Output { text, .. }) => {
                    length += text.matches('x').count();
                }
                Said::News(News::Exited(..)) => return (length, true),
                _ => {}
            }
        }
        (length, false)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_waits_for_a_daemon_that_is_slower() {
        let home = Home::new();
        let mut link = flooded(&home.0).await;
        tokio::time::sleep(LONGEST_WAIT / 2).await;
        let (length, has_ended) = drain(&mut link).await;
        assert!(has_ended, "the daemon was cut off after {length}");
        assert_eq!(length, LOT);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_daemon_that_takes_nothing_is_cut_off() {
        let home = Home::new();
        let mut link = flooded(&home.0).await;
        tokio::time::sleep(LONGEST_WAIT + Duration::from_secs(1)).await;
        let (length, has_ended) = drain(&mut link).await;
        assert!(!has_ended && length < BEHIND, "{length}");
    }
}
