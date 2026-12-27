//! What tests of this and other crates share.

use super::*;
use crate::launch::Launch;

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
