//! Files from the web, all of them from a server on this machine.
#![cfg(not(target_family = "wasm"))]

use corso_network::{LoadError, load, stream};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::task::JoinHandle;

/// Gives these answers, one to each connection, and tells what it was asked.
async fn server(answers: Vec<String>) -> (String, JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = listener.local_addr().unwrap().to_string();
    let asked = tokio::spawn(async move {
        let mut asked = Vec::new();
        for answer in answers {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            stream.write_all(answer.as_bytes()).await.unwrap();
            asked.push(String::from_utf8(request).unwrap());
        }
        asked
    });
    (place, asked)
}

fn answer(status: &str, body: &str) -> String {
    let length = body.len();
    format!("HTTP/1.1 {status}\r\nContent-Length: {length}\r\n\r\n{body}")
}

fn redirect(to: &str) -> String {
    format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\n\r\n")
}

#[tokio::test]
async fn a_file_is_asked_for_without_telling_more_than_needed() {
    let (place, asked) = server(vec![answer("200 OK", "picture")]).await;
    let loaded = load(&format!("HTTP://{place}/a%20b.png?size=2#part")).await;
    assert_eq!(loaded.unwrap(), b"picture");
    let asked = &asked.await.unwrap()[0];
    let mut lines: Vec<_> = asked.trim_end().lines().collect();
    assert_eq!(lines.remove(0), "GET /a%20b.png?size=2 HTTP/1.1");
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        lines,
        [
            format!("host: {place}"),
            format!("user-agent: Corso/{version}"),
            "accept: image/*,*/*;q=0.8".into(),
        ]
    );
}

#[tokio::test]
async fn a_file_in_pieces_is_put_together() {
    let pieces =
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\npic\r\n4\r\nture\r\n0\r\n\r\n";
    let (place, _) = server(vec![pieces.into()]).await;
    let loaded = load(&format!("http://{place}/")).await;
    assert_eq!(loaded.unwrap(), b"picture");
}

#[tokio::test]
async fn a_page_that_says_it_is_an_error_can_still_be_a_picture() {
    let (place, _) = server(vec![answer("404 Not Found", "picture")]).await;
    let loaded = load(&format!("http://{place}/")).await;
    assert_eq!(loaded.unwrap(), b"picture");
}

#[tokio::test]
async fn it_goes_where_the_server_sends_it() {
    let (place, asked) = server(vec![redirect("../b.png"), answer("200 OK", "b")]).await;
    let loaded = load(&format!("http://{place}/one/a.png")).await;
    assert_eq!(loaded.unwrap(), b"b");
    assert!(asked.await.unwrap()[1].starts_with("GET /b.png HTTP/1.1"));
}

#[tokio::test]
async fn it_does_not_go_round_for_ever() {
    let (place, _) = server(vec![redirect("/"); 21]).await;
    let loaded = load(&format!("http://{place}/")).await;
    assert_eq!(loaded, Err(LoadError::Redirects));
}

#[tokio::test]
async fn it_leaves_the_web_for_nothing_else() {
    let (place, _) = server(vec![redirect("file:///etc/hostname")]).await;
    for address in [
        format!("http://{place}/"),
        "file:///etc/hostname".into(),
        "http://name:word@127.0.0.1:1/".into(),
        "a.png".into(),
    ] {
        assert_eq!(load(&address).await, Err(LoadError::Address), "{address}");
    }
}

#[tokio::test]
async fn half_a_file_is_none() {
    let half = "HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\npic";
    let (place, _) = server(vec![half.into()]).await;
    let loaded = load(&format!("http://{place}/")).await;
    assert!(matches!(loaded, Err(LoadError::Failed(_))), "{loaded:?}");
}

#[tokio::test]
async fn a_large_file_comes_in_pieces() {
    let pieces =
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\npic\r\n4\r\nture\r\n0\r\n\r\n";
    let (place, _) = server(vec![redirect("/there"), pieces.into()]).await;
    let mut pieces = stream(&format!("http://{place}/"));
    let mut all = Vec::new();
    while let Some(piece) = pieces.next().await.unwrap() {
        all.extend(piece);
    }
    assert_eq!(all, b"picture");
}

#[tokio::test]
async fn a_large_file_is_nothing_that_the_server_calls_an_error() {
    let (place, _) = server(vec![answer("404 Not Found", "sorry")]).await;
    let mut pieces = stream(&format!("http://{place}/"));
    assert_eq!(pieces.next().await, Err(LoadError::Status(404)));
    assert_eq!(pieces.next().await, Ok(None));
}

#[tokio::test]
async fn a_large_file_that_ends_early_is_an_error() {
    let cut = "HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\npic";
    let (place, _) = server(vec![cut.into()]).await;
    let mut pieces = stream(&format!("http://{place}/"));
    assert_eq!(pieces.next().await, Ok(Some(b"pic".to_vec())));
    assert!(matches!(pieces.next().await, Err(LoadError::Failed(_))));
}

#[tokio::test]
async fn a_large_file_stops_when_nobody_wants_it_any_more() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let place = listener.local_addr().unwrap();
    let mut pieces = stream(&format!("http://{place}/"));
    let (mut server, _) = listener.accept().await.unwrap();
    server
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\npic")
        .await
        .unwrap();
    assert_eq!(pieces.next().await, Ok(Some(b"pic".to_vec())));
    drop(pieces);
    // The connection ends, though the server waits.
    let mut rest = Vec::new();
    server.read_to_end(&mut rest).await.unwrap();
}
