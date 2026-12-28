//! What goes over the pipe to a plugin, in both directions. A parcel is a message in JSON and maybe raw bytes, with the
//! length of each in front, as `plugin-host/host.mjs` describes. Nothing in it is special to Node.

use std::io;

use serde_json::{Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt};

/// Names the field that the raw bytes belong in.
const FIELD: &str = "$bytes";
/// A plugin that asks for more has lost its way. Paseo's largest value is far below this.
const LARGEST: usize = 1 << 28;

/// One message. By Paseo's rule, bytes are the whole value of a field and never inside one.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Parcel {
    pub message: Map<String, Value>,
    pub bytes: Option<Bytes>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bytes {
    pub field: String,
    pub content: Vec<u8>,
}

impl Parcel {
    pub fn pack(self) -> io::Result<Vec<u8>> {
        let mut message = self.message;
        let mut content = Vec::new();
        if let Some(bytes) = self.bytes {
            message.insert(FIELD.into(), bytes.field.into());
            content = bytes.content;
        }
        let json = serde_json::to_vec(&message)?;
        let mut packed = Vec::with_capacity(8 + json.len() + content.len());
        for part in [&json, &content] {
            packed.extend(length(part.len())?.to_be_bytes());
        }
        packed.extend(json);
        packed.extend(content);
        Ok(packed)
    }

    /// The next one. `None` if the other side closed the pipe between two of them.
    pub async fn read(pipe: &mut (impl AsyncRead + Unpin)) -> io::Result<Option<Self>> {
        let json = match pipe.read_u32().await {
            Ok(length) => length,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            Err(error) => return Err(error),
        };
        let content = pipe.read_u32().await?;
        let json = exactly(pipe, json).await?;
        let content = exactly(pipe, content).await?;
        let mut message: Map<String, Value> = serde_json::from_slice(&json)?;
        let bytes = match message.remove(FIELD) {
            Some(Value::String(field)) => Some(Bytes { field, content }),
            None if content.is_empty() => None,
            _ => return Err(wrong("raw bytes without the name of their field")),
        };
        Ok(Some(Self { message, bytes }))
    }
}

fn length(of: usize) -> io::Result<u32> {
    let fits = u32::try_from(of).ok().filter(|_| of <= LARGEST);
    fits.ok_or_else(|| wrong("a message that is too large"))
}

async fn exactly(pipe: &mut (impl AsyncRead + Unpin), length: u32) -> io::Result<Vec<u8>> {
    let length = usize::try_from(length).ok().filter(|it| *it <= LARGEST);
    let length = length.ok_or_else(|| wrong("a message that is too large"))?;
    let mut read = vec![0; length];
    pipe.read_exact(&mut read).await?;
    Ok(read)
}

fn wrong(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("The pipe has {what}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn parcel(message: &Value, bytes: Option<(&str, &[u8])>) -> Parcel {
        let bytes = bytes.map(|(field, content)| Bytes {
            field: field.into(),
            content: content.into(),
        });
        Parcel {
            message: message.as_object().unwrap().clone(),
            bytes,
        }
    }

    #[tokio::test]
    async fn parcels_come_out_as_they_went_in() {
        let all = [
            parcel(&json!({"type": "shutdown"}), None),
            parcel(
                &json!({"type": "result", "requestId": "é"}),
                Some(("output", &[0, 255, 10])),
            ),
            // No bytes are still bytes, and not a field that is missing.
            parcel(&json!({"type": "result"}), Some(("output", &[]))),
        ];
        let packed: Vec<u8> = all
            .iter()
            .flat_map(|it| it.clone().pack().unwrap())
            .collect();
        let mut pipe = &packed[..];
        for expected in all {
            assert_eq!(Parcel::read(&mut pipe).await.unwrap(), Some(expected));
        }
        assert_eq!(Parcel::read(&mut pipe).await.unwrap(), None);
    }

    #[tokio::test]
    async fn what_is_no_parcel_is_an_error() {
        let cut = &Parcel::default().pack().unwrap()[..9];
        let nameless = [&[0, 0, 0, 2, 0, 0, 0, 1][..], b"{}x"].concat();
        let list = [&[0, 0, 0, 2, 0, 0, 0, 0][..], b"[]"].concat();
        let huge = [255; 8];
        for bad in [cut, &nameless, &list, &huge] {
            assert!(Parcel::read(&mut &*bad).await.is_err(), "{bad:?}");
        }
    }
}
