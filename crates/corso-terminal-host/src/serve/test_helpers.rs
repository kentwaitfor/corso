//! What tests of this and other crates share.

use super::*;
use crate::launch::Launch;

/// Goes to a folder and becomes a program there. It gets both as arguments.
const IN_A_SESSION: &str =
    "POSIX::setsid(); chdir shift or exit 127; exec { $ARGV[0] } @ARGV or exit 127";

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
                // The daemon's own program is not there for unit tests. As with that one, each terminal gets a session
                // of its own. Without it, a shell that is asked to end passes that on to the whole test run.
                starter: Starter {
                    program: "/usr/bin/perl".into(),
                    arguments: vec!["-MPOSIX".into(), "-e".into(), IN_A_SESSION.into()],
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
