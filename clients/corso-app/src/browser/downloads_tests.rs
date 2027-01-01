use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use super::*;

/// A folder for what is downloaded, and a server with these answers.
struct Place {
    folder: PathBuf,
    from: Downloads,
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.folder);
    }
}

/// The name of a folder that nobody else has.
fn fresh(what: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let own = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
    std::env::temp_dir().join(format!("corso-{what}-{}-{}", own.0, own.1))
}

fn pair() -> Ed25519KeyPair {
    Ed25519KeyPair::from_seed_unchecked(&[5; 32]).expect("a key")
}

impl Place {
    async fn new(answers: Vec<Vec<u8>>) -> Self {
        let folder = fresh("downloads");
        fs::create_dir_all(&folder).expect("a folder");
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let place = listener.local_addr().expect("an address");
        tokio::spawn(async move {
            for answer in answers {
                let (mut client, _) = listener.accept().await.expect("a client");
                let _ = client.read(&mut [0; 4096]).await;
                let _ = client.write_all(&answer).await;
            }
        });
        let key = pair().public_key().as_ref().try_into().expect("32 bytes");
        Self {
            from: Downloads {
                store: Store::new(folder.join("store")),
                release: format!("http://{place}/"),
                keys: vec![Key::new(key)],
                system: System::LinuxX64,
            },
            folder,
        }
    }

    async fn look(&self) -> Result<Option<Build>, String> {
        let list = stream(&format!("{}{LIST}", self.from.release));
        self.from.clone().newest(list).await
    }

    async fn fetch(&self, build: &Build) -> (Result<Option<Installed>, String>, Vec<Arrives>) {
        let (tells, arrives) = unbounded();
        let pieces = stream(&format!("{}{}", self.from.release, build.file()));
        let done = fetch(self.from.store.clone(), build.clone(), pieces, &tells).await;
        let told = std::iter::from_fn(|| arrives.try_recv().ok()).collect();
        (done, told)
    }
}

fn answer(status: &str, body: &[u8]) -> Vec<u8> {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
        body.len()
    );
    [head.as_bytes(), body].concat()
}

/// A list with this archive, signed with the key of these tests.
fn list(archive: &[u8]) -> Vec<u8> {
    let sum = digest(&SHA256, archive);
    let sum = sum.as_ref().iter().map(|byte| format!("{byte:02x}"));
    let build = json!({
        "system": "linux-x64", "speaks": SPEAKS, "version": "156.0.8078.149", "file": "browser.tar.gz",
        "size": archive.len(), "sha256": sum.collect::<String>(),
    });
    let list = json!({ "number": 1, "builds": [build] }).to_string();
    let signature = pair().sign(format!("corso-browser-list/1\n{list}").as_bytes());
    let signed = json!({ "list": list, "signature": STANDARD.encode(signature) });
    answer("200 OK", signed.to_string().as_bytes())
}

/// An archive that is larger than one step, whatever the computer makes of it.
fn archive() -> Vec<u8> {
    let folder = fresh("archive");
    fs::create_dir_all(&folder).expect("a folder");
    let mut next = 1_u32;
    let noise = std::iter::repeat_with(|| {
        next = next.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        next.to_be_bytes()[0]
    });
    let noise: Vec<u8> = noise.take(2_500_000).collect();
    fs::write(folder.join("program"), noise).expect("a file");
    let packed = Command::new("tar")
        .args(["-czf", "-", "-C"])
        .arg(&folder)
        .arg("program")
        .output();
    fs::remove_dir_all(&folder).expect("it goes");
    packed.expect("tar").stdout
}

#[tokio::test]
async fn a_browser_is_found_loaded_and_installed() {
    let archive = archive();
    let place = Place::new(vec![
        list(&archive),
        answer("200 OK", &archive),
        list(&archive),
    ])
    .await;
    let build = place.look().await.expect("a list").expect("a browser");
    let (installed, told) = place.fetch(&build).await;
    let installed = installed.expect("it works").expect("it was not cancelled");
    assert!(installed.folder.join("program").is_file());
    assert_eq!(place.from.store.installed(SPEAKS), Some(installed));
    let steps: Vec<_> = told
        .iter()
        .map(|step| matches!(step, Arrives::Bytes(_)))
        .collect();
    assert_eq!(steps, [true, true, false], "{told:?}");
    assert_eq!(told.last(), Some(&Arrives::Unpacks));
    // The same one is not offered again.
    assert_eq!(place.look().await, Ok(None));
}

#[tokio::test]
async fn a_browser_that_is_not_the_signed_one_is_thrown_away() {
    let archive = archive();
    let mut other = archive.clone();
    *other.last_mut().expect("a byte") ^= 1;
    let place = Place::new(vec![list(&archive), answer("200 OK", &other)]).await;
    let build = place.look().await.expect("a list").expect("a browser");
    let (installed, _) = place.fetch(&build).await;
    assert!(installed.is_err());
    assert_eq!(place.from.store.installed(SPEAKS), None);
}

#[tokio::test]
async fn nothing_is_offered_while_nothing_is_published() {
    let place = Place::new(vec![answer("404 Not Found", b"Not Found")]).await;
    assert_eq!(place.look().await, Ok(None));
}

#[tokio::test]
async fn a_list_that_nobody_signed_offers_nothing() {
    let place = Place::new(vec![answer("200 OK", b"{}")]).await;
    assert!(place.look().await.is_err());
}

#[tokio::test]
async fn a_cancelled_download_leaves_nothing() {
    let archive = archive();
    let place = Place::new(vec![list(&archive), answer("200 OK", &archive)]).await;
    let build = place.look().await.expect("a list").expect("a browser");
    let (tells, arrives) = unbounded();
    drop(arrives);
    let pieces = stream(&format!("{}{}", place.from.release, build.file()));
    let done = fetch(place.from.store.clone(), build, pieces, &tells).await;
    assert_eq!(done, Ok(None));
    let left = fs::read_dir(place.folder.join("store")).expect("the folder");
    let left: Vec<_> = left
        .map(|entry| entry.expect("a file").file_name())
        .collect();
    assert_eq!(left, ["installed.json"]);
}
