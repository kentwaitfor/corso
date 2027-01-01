//! Pages of another host, which reach everything through a proxy of the app.

use std::io::{Read, Write, copy};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::num::NonZeroU16;
use std::sync::{Arc, Mutex};
use std::thread::spawn;

use corso_browser_link::{PageId, PageTell, Partition};
use serde_json::json;

use crate::program::{Program, serve};

const ONE: PageId = PageId(1);
const TWO: PageId = PageId(2);
const THREE: PageId = PageId(3);

const WHO: &str = "<!doctype html><title>There</title>";

/// Takes every connection to the same port of this computer, and remembers where it should have gone.
struct Proxy {
    port: NonZeroU16,
    asked: Arc<Mutex<Vec<(String, u16)>>>,
}

impl Proxy {
    fn start(to: u16) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = NonZeroU16::new(listener.local_addr().unwrap().port()).unwrap();
        let asked = Arc::<Mutex<_>>::default();
        let all = Arc::clone(&asked);
        spawn(move || {
            for browser in listener.incoming() {
                let (browser, all) = (browser.unwrap(), Arc::clone(&all));
                // One that ends early is nothing to worry about.
                spawn(move || pass_on(browser, to, &all).ok());
            }
        });
        Self { port, asked }
    }

    fn asked(&self) -> Vec<(String, u16)> {
        self.asked.lock().unwrap().clone()
    }

    fn partition(&self, name: &str) -> Option<Partition> {
        Partition::of_host(name, self.port)
    }
}

fn read<const COUNT: usize>(from: &mut TcpStream) -> std::io::Result<[u8; COUNT]> {
    let mut bytes = [0; COUNT];
    from.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn pass_on(
    mut browser: TcpStream,
    to: u16,
    asked: &Mutex<Vec<(String, u16)>>,
) -> std::io::Result<()> {
    let [_, ways] = read(&mut browser)?;
    browser.read_exact(&mut vec![0; ways.into()])?;
    browser.write_all(&[5, 0])?;
    let [_, _, _, kind] = read(&mut browser)?;
    let host = match kind {
        1 => read::<4>(&mut browser)?
            .map(|part| part.to_string())
            .join("."),
        3 => {
            let [length] = read(&mut browser)?;
            let mut name = vec![0; length.into()];
            browser.read_exact(&mut name)?;
            String::from_utf8(name).unwrap()
        }
        other => panic!("an address of kind {other}"),
    };
    let port = u16::from_be_bytes(read(&mut browser)?);
    asked.lock().unwrap().push((host, port));
    let mut there = TcpStream::connect(("127.0.0.1", to))?;
    browser.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])?;
    let (mut from, mut back) = (browser.try_clone()?, there.try_clone()?);
    spawn(move || {
        let _ = copy(&mut from, &mut back);
        back.shutdown(Shutdown::Write)
    });
    copy(&mut there, &mut browser)?;
    browser.shutdown(Shutdown::Write)
}

fn open(program: &mut Program, partition: Option<Partition>, page: PageId, address: &str) {
    program.open_as(partition, page, address);
    program.loaded(page);
}

#[test]
fn all_that_pages_ask_for_goes_through_the_proxy() {
    let mut program = Program::start(&[]);
    let proxy = Proxy::start(serve(WHO));
    // This computer has nothing of the kind there, and nobody knows the last name.
    for (page, host) in [
        (ONE, "127.0.0.1"),
        (TWO, "localhost"),
        (THREE, "there.test"),
    ] {
        let at = format!("http://{host}:8001/");
        open(&mut program, proxy.partition("a1"), page, &at);
        assert_eq!(program.run(page, "document.title"), Ok("There".into()));
        assert!(proxy.asked().contains(&(host.into(), 8001)), "{host}");
    }
    // Something of another port of the same computer, as development servers often have it.
    let get =
        "fetch('http://localhost:8002/', { mode: 'no-cors' }).then(({ type }) => type, String)";
    for page in [ONE, TWO, THREE] {
        assert_eq!(program.run(page, get), Ok("opaque".into()));
    }
    assert!(proxy.asked().contains(&("localhost".into(), 8002)));

    // The others go their own way.
    let (own, before) = (
        serve("<!doctype html><title>Here</title>"),
        proxy.asked().len(),
    );
    open(
        &mut program,
        None,
        PageId(4),
        &format!("http://127.0.0.1:{own}/"),
    );
    assert_eq!(program.run(PageId(4), "document.title"), Ok("Here".into()));
    assert_eq!(proxy.asked().len(), before);
}

#[test]
fn pages_do_not_go_past_the_proxy() {
    let mut program = Program::start(&[]);
    let site = serve(WHO);
    let proxy = Proxy::start(site);
    let at = format!("http://127.0.0.1:{site}/");
    let ways = "(async () => {
        const connection = new RTCPeerConnection();
        const ways = [];
        connection.onicecandidate = ({ candidate }) => candidate?.candidate && ways.push(candidate.candidate);
        connection.createDataChannel('a');
        await connection.setLocalDescription();
        while (connection.iceGatheringState !== 'complete') await new Promise((done) => setTimeout(done, 20));
        return ways.length;
    })()";
    open(&mut program, None, ONE, &at);
    assert_ne!(program.run(ONE, ways), Ok(json!(0)), "the question works");
    open(&mut program, proxy.partition("a1"), TWO, &at);
    assert_eq!(program.run(TWO, ways), Ok(json!(0)));
}

#[test]
fn the_proxy_can_move() {
    let mut program = Program::start(&[]);
    let (first, second) = (Proxy::start(serve(WHO)), Proxy::start(serve(WHO)));
    open(&mut program, first.partition("a1"), ONE, "http://one.test/");
    open(
        &mut program,
        second.partition("a1"),
        TWO,
        "http://two.test/",
    );
    program
        .run(ONE, "location.href = 'http://three.test/'; 0")
        .unwrap();
    program.becomes(ONE, "location.host", "three.test");
    let names = |proxy: &Proxy| {
        proxy
            .asked()
            .into_iter()
            .map(|(host, _)| host)
            .collect::<Vec<_>>()
    };
    assert!(!names(&first).contains(&"three.test".into()));
    assert!(names(&second).contains(&"three.test".into()));
    assert!(names(&second).contains(&"two.test".into()));
}

#[test]
fn without_the_proxy_nothing_comes() {
    let mut program = Program::start(&[]);
    let site = serve(WHO);
    let nobody = NonZeroU16::new(9).unwrap();
    let at = format!("http://127.0.0.1:{site}/");
    program.open_as(Partition::of_host("a1", nobody), ONE, &at);
    let reason = program.wait_of(ONE, "a failure", |tell| match tell {
        PageTell::LoadFailed { reason, .. } => Some(reason.clone()),
        _ => None,
    });
    assert_eq!(reason, "ERR_PROXY_CONNECTION_FAILED");
}
