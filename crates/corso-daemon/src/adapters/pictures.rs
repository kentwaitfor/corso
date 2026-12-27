//! Pictures that a tool gave back. They go into files, so that the conversation stays small. The conversation gets a
//! message with a link to each.

use std::path::{Path, PathBuf};

use base64::Engine;
use base64::alphabet::STANDARD;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use corso_core::timeline::Item;
use corso_system::files::{private_folder, write_private};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

/// Where Paseo keeps the pictures, inside of its home.
const FOLDER: &str = "corso-attachments";
const LIMIT: usize = 128 * 1024 * 1024;

const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &STANDARD,
    GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent)
        .with_decode_allow_trailing_bits(true),
);

/// A picture as a provider tells of it. The first of these that is there counts.
#[derive(Default)]
pub struct Picture {
    pub path: Option<String>,
    pub url: Option<String>,
    /// In Base64, or as a `data:` address.
    pub data: Option<String>,
    pub mime: Option<String>,
}

/// The folder for pictures that did not come as files.
#[derive(Clone, Debug)]
pub struct Album(PathBuf);

impl Album {
    /// `home` is the daemon's folder.
    pub fn new(home: &Path) -> Self {
        Self(home.join(FOLDER))
    }

    /// The message that shows a picture after its tool call. `None` if there is no picture.
    pub async fn shown(&self, picture: Picture, call: &str, index: usize) -> Option<Item> {
        let album = self.clone();
        let text = apart(move || album.text(picture)).await.flatten()?;
        Some(message(text, call, index))
    }

    /// Notes in what a provider said how its pictures are shown. See [`noted`].
    pub fn note(&self, said: &mut Value, pictures: Vec<Picture>) {
        if !pictures.is_empty() {
            let texts = pictures.into_iter().map(|picture| self.text(picture));
            said[NOTE] = texts.collect();
        }
    }

    /// Paseo shows a picture as text in Markdown.
    fn text(&self, picture: Picture) -> Option<String> {
        let full = |text: Option<String>| text.filter(|text| !text.trim().is_empty());
        let is_data = |source: &String| {
            let start = source.trim_start().get(..11);
            start.is_some_and(|start| start.eq_ignore_ascii_case("data:image/"))
        };
        let source = full(picture.path).or_else(|| full(picture.url));
        let (inside, source) = match source {
            Some(source) if is_data(&source) => (Some(source), None),
            source => (None, source),
        };
        if let Some(link) = source.as_deref().and_then(link) {
            return Some(format!("\n\n![Image]({link})\n\n"));
        }
        let Some(data) = full(picture.data).or(inside) else {
            return source.map(|_| OMITTED.into());
        };
        let mime = full(picture.mime);
        let mime = mime.as_deref().map_or("image/png", str::trim);
        Some(match keep(&self.0, data.trim(), mime) {
            Ok(path) => format!("\n\n![Image](file://{})\n\n", encoded(&path)),
            Err(error) => {
                tracing::warn!(error, "a picture of a tool was not kept");
                OMITTED.into()
            }
        })
    }
}

/// Where [`Album::note`] writes. No provider has such a field.
const NOTE: &str = "corsoPictures";

/// The messages for the pictures of a tool call, if there are any.
pub fn noted(said: &Value, call: &str) -> Vec<Item> {
    let texts = said[NOTE].as_array().into_iter().flatten().enumerate();
    let shown = texts.filter_map(|(index, text)| Some(message(text.as_str()?.into(), call, index)));
    shown.collect()
}

/// What the provider said, without the note.
pub fn without_note(said: &Value) -> Value {
    let mut said = said.clone();
    if let Some(fields) = said.as_object_mut() {
        fields.remove(NOTE);
    }
    said
}

/// Moves a text out, because it can be huge. An empty one stays.
pub fn taken(value: &mut Value) -> Option<String> {
    match value {
        Value::String(text) => Some(std::mem::take(text)),
        _ => None,
    }
}

/// Whether a message only says that there was a picture.
pub fn is_omitted(item: &Item) -> bool {
    matches!(item, Item::AssistantMessage { text, .. } if text == OMITTED)
}

/// Does work with pictures where it holds up nothing else. `None` if it failed.
pub async fn apart<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let done = tokio::task::spawn_blocking(work).await;
    done.inspect_err(|error| tracing::error!(%error, "a picture of a tool was not kept"))
        .ok()
}

fn message(text: String, call: &str, index: usize) -> Item {
    let call = Some(call.trim()).filter(|call| !call.is_empty());
    Item::AssistantMessage {
        text,
        message_id: call.map(|call| format!("tool-image:{call}:{index}")),
    }
}

const OMITTED: &str =
    "Image output was omitted because it was not available as a file path or URL.";

/// The place of a picture as a part of a link in Markdown. `None` if it is no place.
fn link(source: &str) -> Option<String> {
    let begins = |start: &str| {
        let head = source.get(..start.len());
        head.is_some_and(|head| head.eq_ignore_ascii_case(start))
    };
    let source = source.trim();
    let written = |source: &str| source.replace('\\', "\\\\").replace(')', "\\)");
    if ["http:", "https:", "blob:"].into_iter().any(begins) {
        return Some(written(source));
    }
    if begins("file:") {
        let path = Url::parse(source).ok()?.to_file_path().ok()?;
        return Some(format!("file://{}", encoded(&path)));
    }
    Some(match source.starts_with('/') {
        true => format!("file://{}", encoded(Path::new(source))),
        false => written(source),
    })
}

/// Writes the picture down under a name that depends on its content.
fn keep(folder: &Path, uri: &str, mime: &str) -> Result<PathBuf, String> {
    let head = uri.strip_prefix("data:").and_then(|uri| {
        let (mime, data) = uri.split_once(";base64,")?;
        (mime.len() < 251).then_some((mime, data))
    });
    let (mime, data) = head.unwrap_or((mime, uri));
    if data.len() > LIMIT.div_ceil(3) * 4 {
        return Err("too large".into());
    }
    let letters = data.bytes().take_while(|byte| *byte != b'=');
    let mut letters: Vec<_> = letters
        .filter_map(|byte| match byte {
            b'-' => Some(b'+'),
            b'_' => Some(b'/'),
            byte if byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/') => Some(byte),
            _ => None,
        })
        .collect();
    if letters.len() % 4 == 1 {
        letters.pop();
    }
    let bytes = LENIENT.decode(letters).map_err(|error| error.to_string())?;
    let name = Sha256::digest(&bytes);
    let name: String = name.iter().map(|byte| format!("{byte:02x}")).collect();
    let extension = match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/webp" => "webp",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        _ => "bin",
    };
    let path = folder.join(format!("{name}.{extension}"));
    if !path.exists() {
        private_folder(folder).map_err(|error| error.to_string())?;
        write_private(&path, bytes).map_err(|error| error.to_string())?;
    }
    Ok(path)
}

/// The path as a part of a link in Markdown, like JavaScript's `encodeURIComponent` with a
/// backslash before each closing bracket.
fn encoded(path: &Path) -> String {
    let mut text = String::new();
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b')' => text.push_str("\\)"),
            b'/' | b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' => {
                text.push(byte.into());
            }
            byte if byte.is_ascii_alphanumeric() => text.push(byte.into()),
            byte => text.push_str(&format!("%{byte:02X}")),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use corso_system::files::TestFolder;

    use super::*;

    fn data(data: &str, mime: Option<&str>) -> Picture {
        Picture {
            data: Some(data.into()),
            mime: mime.map(str::to_owned),
            ..Picture::default()
        }
    }

    fn at(path: &str) -> Picture {
        Picture {
            path: Some(path.into()),
            ..Picture::default()
        }
    }

    #[tokio::test]
    async fn a_picture_becomes_a_link_to_a_file() {
        let home = TestFolder::new();
        // The line break and the missing padding are fine.
        let picture = Picture {
            url: Some("data:image/png;base64,aGV\nsbG8".into()),
            ..Picture::default()
        };
        let item = Album::new(&home.0).shown(picture, " c1 ", 2).await;
        let Some(Item::AssistantMessage { text, message_id }) = item else {
            panic!("not a message");
        };
        assert_eq!(message_id.as_deref(), Some("tool-image:c1:2"));
        let name = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824.png";
        assert!(text.starts_with("\n\n![Image](file:///") && text.contains(name));
        let kept = std::fs::read(home.0.join(FOLDER).join(name)).unwrap();
        assert_eq!(kept, b"hello");
    }

    #[test]
    fn a_picture_with_a_place_stays_there() {
        let album = Album::new(Path::new("/nowhere"));
        for (place, link) in [
            ("/tmp/a b.png", "file:///tmp/a%20b.png"),
            ("file:///tmp/a%20b.png?x#y", "file:///tmp/a%20b.png"),
            ("shots/a b.png", "shots/a b.png"),
            ("HTTPS://a.test/a(1).png", "HTTPS://a.test/a(1\\).png"),
        ] {
            let shown = format!("\n\n![Image]({link})\n\n");
            assert_eq!(album.text(at(place)), Some(shown));
        }
        assert_eq!(album.text(at(" ")), None);
        assert_eq!(album.text(at("file://host/a.png")).unwrap(), OMITTED);
    }

    #[test]
    fn a_note_tells_of_each_picture_in_turn() {
        let home = TestFolder::new();
        let album = Album::new(&home.0);
        let mut said = serde_json::json!({ "id": "c" });
        album.note(
            &mut said,
            vec![data("aGk=", None), at(""), data("aGk=", Some("image/gif"))],
        );
        let shown = noted(&said, "c");
        let id = |item: &Item| match item {
            Item::AssistantMessage { text, message_id } => (
                text.contains(".png)"),
                text.contains(".gif)"),
                message_id.clone().unwrap(),
            ),
            _ => panic!("not a message"),
        };
        let ids: Vec<_> = shown.iter().map(id).collect();
        let first = (true, false, "tool-image:c:0".to_owned());
        assert_eq!(ids, [first, (false, true, "tool-image:c:2".to_owned())]);
        assert_eq!(without_note(&said), serde_json::json!({ "id": "c" }));
    }

    #[test]
    fn a_picture_that_cannot_be_kept_is_told_of() {
        let folder = TestFolder::new();
        let file = folder.0.join("file");
        std::fs::write(&file, "").unwrap();
        let mut said = Value::Object(Default::default());
        Album::new(&file).note(&mut said, vec![data("aGk=", None)]);
        assert!(is_omitted(&noted(&said, "c")[0]));
    }

    #[test]
    fn a_link_survives_odd_names() {
        let path = Path::new("/top/a b/(ü)");
        assert_eq!(encoded(path), "/top/a%20b/(%C3%BC\\)");
    }
}
