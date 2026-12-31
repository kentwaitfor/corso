//! The way from the app to its daemon, which a test can cut.

use std::io;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

/// Both ends of everything that goes through. `None` while the line is cut.
type Open = Arc<Mutex<Option<Vec<TcpStream>>>>;

pub(super) struct Line {
    port: u16,
    open: Open,
}

impl Line {
    pub(super) fn to(daemon: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let open: Open = Arc::new(Mutex::new(Some(Vec::new())));
        let kept = open.clone();
        // It ends with the program that runs the tests.
        thread::spawn(move || {
            for near in listener.incoming().flatten() {
                // Without a line or a daemon, the app is told at once, because `near` ends here.
                let _ = connect(near, daemon, &kept);
            }
        });
        Self { port, open }
    }

    /// Where the app finds the daemon.
    pub(super) fn port(&self) -> u16 {
        self.port
    }

    /// Ends what goes through, and lets nothing else through.
    pub(super) fn cut(&self) {
        for stream in self.open.lock().unwrap().take().into_iter().flatten() {
            let _ = stream.shutdown(Shutdown::Both);
        }
    }

    pub(super) fn mend(&self) {
        *self.open.lock().unwrap() = Some(Vec::new());
    }
}

fn connect(near: TcpStream, daemon: u16, open: &Open) -> io::Result<()> {
    let mut open = open.lock().unwrap();
    let Some(open) = open.as_mut() else {
        return Ok(());
    };
    let far = TcpStream::connect(("127.0.0.1", daemon))?;
    for (from, to) in [(&near, &far), (&far, &near)] {
        let (mut from, mut to) = (from.try_clone()?, to.try_clone()?);
        thread::spawn(move || {
            let _ = io::copy(&mut from, &mut to);
            let _ = to.shutdown(Shutdown::Both);
        });
    }
    open.extend([near, far]);
    Ok(())
}
