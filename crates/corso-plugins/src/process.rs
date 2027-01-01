//! The process of a plugin, whichever language it is in. It finds the pipe as its file 3, as a Node program finds Node's
//! own channel in Paseo. What it prints goes to its log.

use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream as Socket;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use corso_system::starting::{Start, alone};
use rustix::process::{Pid, Signal, kill_process};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot, watch};

use crate::messages::{FromPlugin, ToPlugin, Unreadable};
use crate::parcels::Parcel;

/// How long a plugin has to end by itself, and then again after it was asked by the system. As in Paseo.
const END_LIMIT: Duration = Duration::from_secs(2);
/// Moves the pipe from file 0, the only place where Rust can put it safely, and becomes the program. The program reads
/// nothing from its file 0, as in Paseo.
const MOVE_PIPE: &str = "exec 3<&0 </dev/null; exec \"$@\"";

/// How to start a plugin.
#[derive(Debug, Clone)]
pub struct Launch {
    pub program: PathBuf,
    pub arguments: Vec<PathBuf>,
    /// What the program needs to hear before Paseo's messages, if it is one of ours.
    pub first: Option<Parcel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl Stream {
    pub fn name(self) -> &'static str {
        match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum News<M = FromPlugin> {
    Said(M),
    Unreadable(Unreadable),
    Printed(Stream, Vec<u8>),
    /// Always the last one. It has ended, and nobody can print to its log any more.
    Ended,
}

#[derive(Debug)]
struct Outgoing {
    parcel: Vec<u8>,
    /// Told once the parcel is in the pipe, and dropped if it never gets there.
    written: Option<oneshot::Sender<()>>,
}

/// A plugin that runs. It ends when this is dropped.
#[derive(Debug)]
pub struct Process {
    outgoing: mpsc::UnboundedSender<Outgoing>,
    signals: mpsc::UnboundedSender<Signal>,
    ended: watch::Receiver<bool>,
}

impl Process {
    /// `M` is what the program says.
    pub fn start<M>(launch: Launch) -> io::Result<(Self, mpsc::UnboundedReceiver<News<M>>)>
    where
        M: TryFrom<Parcel, Error = Unreadable> + Send + 'static,
    {
        let (ours, theirs) = alone(Socket::pair)?;
        ours.set_nonblocking(true)?;
        let (mut from, mut to) = UnixStream::from_std(ours)?.into_split();
        let mut command = Command::new("/bin/sh");
        command.args(["-c", MOVE_PIPE, "sh"]).arg(&launch.program);
        let mut child = command
            .args(&launch.arguments)
            .stdin(OwnedFd::from(theirs))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .start()?;
        // It holds the other end of the pipe, which would never close.
        drop(command);

        let (outgoing, mut parcels) = mpsc::unbounded_channel::<Outgoing>();
        if let Some(first) = launch.first {
            let _ = outgoing.send(Outgoing {
                parcel: first.pack()?,
                written: None,
            });
        }
        tokio::spawn(async move {
            while let Some(next) = parcels.recv().await {
                if to.write_all(&next.parcel).await.is_err() {
                    break;
                }
                if let Some(written) = next.written {
                    let _ = written.send(());
                }
            }
        });

        let (news, incoming) = mpsc::unbounded_channel();
        let said = {
            let news = news.clone();
            tokio::spawn(async move {
                let mut from = BufReader::new(&mut from);
                loop {
                    let next = match Parcel::read(&mut from).await {
                        Ok(Some(parcel)) => {
                            parcel.try_into().map_or_else(News::Unreadable, News::Said)
                        }
                        Ok(None) => break,
                        Err(error) => {
                            tracing::debug!(%error, "the pipe of a plugin broke");
                            break;
                        }
                    };
                    let _ = news.send(next);
                }
            })
        };
        let stdout = tokio::spawn(print(child.stdout.take(), Stream::Stdout, news.clone()));
        let stderr = tokio::spawn(print(child.stderr.take(), Stream::Stderr, news.clone()));
        let (signals, wanted) = mpsc::unbounded_channel();
        let (tell_ended, ended) = watch::channel(false);
        tokio::spawn(async move {
            watch_over(child, wanted).await;
            for part in [said, stdout, stderr] {
                let _ = part.await;
            }
            let _ = news.send(News::Ended);
            tell_ended.send_replace(true);
        });
        let process = Self {
            outgoing,
            signals,
            ended,
        };
        Ok((process, incoming))
    }

    /// Whether it can still hear it.
    pub fn tell(&self, message: impl Into<Parcel>) -> io::Result<bool> {
        self.send(message, None)
    }

    /// Returns once the message is in the pipe, and says whether it got there.
    pub async fn hand_over(&self, message: impl Into<Parcel>) -> io::Result<bool> {
        let (written, done) = oneshot::channel();
        self.send(message, Some(written))?;
        Ok(done.await.is_ok())
    }

    fn send(
        &self,
        message: impl Into<Parcel>,
        written: Option<oneshot::Sender<()>>,
    ) -> io::Result<bool> {
        let parcel = message.into().pack()?;
        Ok(self.outgoing.send(Outgoing { parcel, written }).is_ok())
    }

    /// Asks the system to end the plugin.
    pub fn terminate(&self) {
        let _ = self.signals.send(Signal::TERM);
    }

    /// Asks the plugin to end, and ends it by force if it does not. Returns once it has ended.
    pub async fn stop(&self) {
        let _ = self.tell(ToPlugin::Shutdown);
        for signal in [Signal::TERM, Signal::KILL] {
            if tokio::time::timeout(END_LIMIT, self.has_ended())
                .await
                .is_ok()
            {
                return;
            }
            let _ = self.signals.send(signal);
        }
        self.has_ended().await;
    }

    /// Returns once it has ended.
    pub async fn has_ended(&self) {
        let mut ended = self.ended.clone();
        // An error says that whoever watched over it is gone, and the process with it.
        let _ = ended.wait_for(|ended| *ended).await;
    }
}

async fn print<M>(
    stream: Option<impl AsyncRead + Unpin>,
    name: Stream,
    news: mpsc::UnboundedSender<News<M>>,
) {
    let Some(mut stream) = stream else { return };
    let mut chunk = vec![0; 1 << 14];
    while let Ok(length @ 1..) = stream.read(&mut chunk).await {
        let _ = news.send(News::Printed(name, chunk[..length].to_vec()));
    }
}

/// Waits for the end of the program and passes signals on until then. If nobody has the [`Process`] any more, it kills it.
async fn watch_over(mut child: Child, mut wanted: mpsc::UnboundedReceiver<Signal>) {
    loop {
        tokio::select! {
            _ = child.wait() => return,
            signal = wanted.recv() => {
                let id = child.id().and_then(|id| Pid::from_raw(id.cast_signed()));
                // The id is still the program's, because this is who waits for it.
                let sent = id.map(|id| kill_process(id, signal.unwrap_or(Signal::KILL)));
                if let Some(Err(error)) = sent {
                    tracing::debug!(%error, "a plugin ended by itself");
                }
                if signal.is_none() {
                    let _ = child.wait().await;
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use corso_system::files::TestFolder;
    use serde_json::json;

    use super::*;
    use crate::messages::{Content, Frame, Initialize, Ready};

    /// A plugin in Perl, which knows nothing of Node. It answers a call with what it got, a frame with the same frame, and
    /// may not want to end.
    const PLUGIN: &str = r#"
        use strict; use JSON::PP;
        open(my $pipe, "+<&=", 3) or die; binmode $pipe; $| = 1;
        my $json = JSON::PP->new->utf8;
        sub get { my $n = shift; my $all = ""; while (length $all < $n) {
            sysread($pipe, $all, $n - length $all, length $all) or exit } $all }
        sub put { my ($message, $bytes) = @_; my $text = $json->encode($message);
            syswrite($pipe, pack("NN", length $text, length $bytes) . $text . $bytes) }
        $SIG{TERM} = "IGNORE" if $ARGV[0] eq "stubborn";
        print "input: ", (defined(<STDIN>) ? "something" : "nothing"), "\n";
        while (1) {
            my ($long, $more) = unpack("NN", get(8));
            my ($message, $bytes) = ($json->decode(get($long)), get($more));
            my $type = $message->{type};
            put({ type => "ready", methods => [$message->{pluginId}] }, "") if $type eq "initialize";
            put({ type => "result", requestId => $message->{requestId}, '$bytes' => "output" }, $bytes) if $type eq "invoke";
            put($message, $bytes) if $type eq "paseo_frame";
            exit if $type eq "shutdown" and $ARGV[0] ne "stubborn";
        }
    "#;

    fn start(folder: &TestFolder, manner: &str) -> (Process, mpsc::UnboundedReceiver<News>) {
        let file = folder.0.join("plugin.pl");
        std::fs::write(&file, PLUGIN).unwrap();
        Process::start(Launch {
            program: "/usr/bin/perl".into(),
            arguments: vec![file, manner.into()],
            first: None,
        })
        .unwrap()
    }

    /// The next thing it says, and not what it prints.
    async fn said(news: &mut mpsc::UnboundedReceiver<News>) -> News {
        loop {
            match news.recv().await.unwrap() {
                News::Printed(..) => {}
                news => return news,
            }
        }
    }

    #[tokio::test]
    async fn a_plugin_in_another_language_can_use_the_pipe() {
        let folder = TestFolder::new();
        let (plugin, mut news) = start(&folder, "");
        // It is not left to read what belongs to the pipe.
        let printed = News::Printed(Stream::Stdout, b"input: nothing\n".to_vec());
        assert_eq!(news.recv().await, Some(printed));

        let first = ToPlugin::Initialize(Initialize {
            plugin_id: "pearl".into(),
            app_version: "0.22.4".into(),
            plugin_directory: "/".into(),
            settings_directory: None,
        });
        assert!(plugin.tell(first).unwrap());
        let ready = Ready {
            methods: vec!["pearl".into()],
            ..Ready::default()
        };
        assert_eq!(said(&mut news).await, News::Said(FromPlugin::Ready(ready)));

        // Larger than what a pipe holds.
        let large: Vec<u8> = (0..=255).cycle().take(1 << 20).collect();
        plugin
            .tell(ToPlugin::Invoke {
                request: "1".into(),
                method: "pearl".into(),
                input: Content::Bytes(large.clone()),
            })
            .unwrap();
        let answer = FromPlugin::Answer {
            request: "1".into(),
            answer: Ok(Content::Bytes(large)),
        };
        assert_eq!(said(&mut news).await, News::Said(answer));
        for frame in [
            Frame::Text(json!({"é": 1}).to_string()),
            Frame::Binary(vec![]),
        ] {
            plugin.tell(ToPlugin::Frame(frame.clone())).unwrap();
            assert_eq!(said(&mut news).await, News::Said(FromPlugin::Frame(frame)));
        }

        plugin.stop().await;
        assert_eq!(said(&mut news).await, News::Ended);
        assert_eq!(news.recv().await, None);
    }

    #[tokio::test]
    async fn a_plugin_that_does_not_want_to_end_is_ended() {
        let folder = TestFolder::new();
        let (plugin, mut news) = start(&folder, "stubborn");
        news.recv().await.unwrap();
        let started = tokio::time::Instant::now();
        plugin.stop().await;
        assert!(started.elapsed() >= 2 * END_LIMIT);
        assert_eq!(said(&mut news).await, News::Ended);
    }

    #[tokio::test]
    async fn a_plugin_ends_with_the_one_who_has_it() {
        let folder = TestFolder::new();
        let (plugin, mut news) = start(&folder, "stubborn");
        news.recv().await.unwrap();
        drop(plugin);
        let limit = Duration::from_secs(10);
        let ended = tokio::time::timeout(limit, said(&mut news)).await;
        assert_eq!(ended.unwrap(), News::Ended);
    }
}
