//! Who is behind a connection. Every program of this computer reaches the port of the proxy, also those of other
//! people, and they must not get into the other computer that way.

use std::net::SocketAddr;

/// Tells whether a connection comes from somebody who may use the proxy.
pub trait Owner: Send + Sync + 'static {
    /// `client` and `server` are both ends of it, on this computer.
    fn may_enter(
        &self,
        client: SocketAddr,
        server: SocketAddr,
    ) -> impl Future<Output = bool> + Send;
}

/// Lets only programs of the same user in. If it can't tell, it lets nobody in.
pub struct SameUser;

impl Owner for SameUser {
    async fn may_enter(&self, client: SocketAddr, server: SocketAddr) -> bool {
        let user = system::user_of(client.port(), server.port()).await;
        user == Some(rustix::process::getuid().as_raw())
    }
}

#[cfg(target_os = "linux")]
mod system {
    use tokio::fs::read_to_string;

    /// 127.0.0.1, the way the system writes it, and the same as an address of IPv6.
    const HERE: [&str; 2] = ["0100007F", "0000000000000000FFFF00000100007F"];

    pub async fn user_of(client: u16, server: u16) -> Option<u32> {
        let table = read_to_string("/proc/net/tcp").await.ok()?;
        if let Some(user) = find(&table, client, server) {
            return Some(user);
        }
        let table = read_to_string("/proc/net/tcp6").await.ok()?;
        find(&table, client, server)
    }

    fn find(table: &str, client: u16, server: u16) -> Option<u32> {
        let is_it = |local: &str, remote: &str| {
            HERE.iter().any(|here| {
                let ends = [client, server].map(|port| format!("{here}:{port:04X}"));
                ends[0].eq_ignore_ascii_case(local) && ends[1].eq_ignore_ascii_case(remote)
            })
        };
        let mut lines = table.lines().skip(1).map(str::split_whitespace);
        let user = lines.find_map(|mut fields| {
            let (local, remote) = (fields.nth(1)?, fields.next()?);
            is_it(local, remote).then(|| fields.nth(4)).flatten()
        });
        user?.parse().ok()
    }

    #[test]
    fn the_user_is_the_one_of_the_browsers_end() {
        let table = "\
  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode
   0: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000     0        0 1 1 0 100 0 0 10 0
   1: 0100007F:1F90 0100007F:C350 01 00000000:00000000 00:00000000 00000000     1        0 2 1 0 20 4 30 10 -1
   2: 0100007F:C350 0100007F:1F90 01 00000000:00000000 00:00000000 00000000  1000        0 3 1 0 20 4 30 10 -1
   3: 0100007F:C351 0100007F:1F91 01 00000000:00000000 00:00000000 00000000  1001        0 4 1 0 20 4 30 10 -1
";
        assert_eq!(find(table, 50000, 8080), Some(1000));
        assert_eq!(find(table, 8080, 50000), Some(1));
        assert_eq!(find(table, 50001, 8080), None);
        assert_eq!(find(table, 50002, 8080), None);
        let six = table.replace("0100007F", "0000000000000000FFFF00000100007F");
        assert_eq!(find(&six, 50000, 8080), Some(1000));
        assert_eq!(find("", 50000, 8080), None);
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::time::Duration;

    use tokio::process::Command;
    use tokio::time::timeout;

    const PATIENCE: Duration = Duration::from_secs(3);

    pub async fn user_of(client: u16, server: u16) -> Option<u32> {
        let mut lsof = Command::new("/usr/sbin/lsof");
        lsof.args(["-nP", "-F", "pun"])
            .arg(format!("-iTCP@127.0.0.1:{client}"))
            .kill_on_drop(true);
        let output = timeout(PATIENCE, lsof.output()).await.ok()?.ok()?;
        if !output.status.success() {
            return None;
        }
        find(str::from_utf8(&output.stdout).ok()?, client, server)
    }

    /// Each line has one letter for what it tells: a program, then its user, then its connections.
    fn find(told: &str, client: u16, server: u16) -> Option<u32> {
        let wanted = format!("127.0.0.1:{client}->127.0.0.1:{server}");
        let mut user = None;
        for line in told.lines() {
            match line.split_at_checked(1) {
                Some(("p", _)) => user = None,
                Some(("u", told)) => user = told.parse().ok(),
                Some(("n", told)) if told == wanted => return user,
                _ => {}
            }
        }
        None
    }

    #[test]
    fn the_user_is_the_one_of_the_browsers_end() {
        let told = "p10\nu0\nf5\nn127.0.0.1:8080->127.0.0.1:50000\n\
            p11\nu501\nf7\nn127.0.0.1:50000->127.0.0.1:8080\np12\nf8\nn127.0.0.1:50001->127.0.0.1:8080\n";
        assert_eq!(find(told, 50000, 8080), Some(501));
        assert_eq!(find(told, 8080, 50000), Some(0));
        assert_eq!(find(told, 50001, 8080), None);
        assert_eq!(find(told, 50002, 8080), None);
    }
}

#[cfg(test)]
mod tests {
    use tokio::net::{TcpListener, TcpStream};

    use super::*;

    #[tokio::test]
    async fn a_connection_of_this_program_is_of_the_same_user() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = listener.local_addr().unwrap();
        let browser = TcpStream::connect(server).await.unwrap();
        let (_kept, client) = listener.accept().await.unwrap();
        assert_eq!(client, browser.local_addr().unwrap());
        assert!(SameUser.may_enter(client, server).await);
        // There is no such connection, so nobody knows whose it is.
        let nowhere = SocketAddr::new(server.ip(), 1);
        assert!(!SameUser.may_enter(client, nowhere).await);
    }
}
