//! Paseo's messages between the daemon and a plugin. This has those that every plugin needs. Each kind of thing that a
//! plugin can bring adds its own.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::parcels::{Bytes, Parcel};

/// A value of a plugin's own. Bytes are always the whole of it.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// `None` is JavaScript's `undefined`.
    Json(Option<Value>),
    Bytes(Vec<u8>),
}

/// A piece of the connection that the plugin has as a client of the daemon.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Frame {
    Text(String),
    Binary(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Initialize {
    pub plugin_id: String,
    /// The version of the daemon.
    pub app_version: String,
    pub plugin_directory: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub settings_directory: Option<String>,
}

/// What the daemon tells a plugin.
#[derive(Debug, Clone, PartialEq)]
pub enum ToPlugin {
    /// Always the first one.
    Initialize(Initialize),
    Invoke {
        request: String,
        method: String,
        input: Content,
    },
    Frame(Frame),
    /// The plugin's connection as a client is over.
    CloseConnection,
    Shutdown,
}

/// What a plugin brings, by name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Ready {
    pub methods: Vec<String>,
    pub subscriptions: Vec<String>,
    pub hooks: Vec<String>,
}

/// What a plugin tells the daemon.
#[derive(Debug, Clone, PartialEq)]
pub enum FromPlugin {
    Ready(Ready),
    /// It cannot start.
    Fatal(String),
    Answer {
        request: String,
        answer: Result<Content, String>,
    },
    Frame(Frame),
    CloseConnection,
}

/// Why a message cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Unreadable(pub(crate) String);

#[derive(Deserialize)]
#[serde(tag = "type")]
enum Raw {
    #[serde(rename = "ready")]
    Ready(Ready),
    #[serde(rename = "fatal")]
    Fatal { error: String },
    #[serde(rename = "result", rename_all = "camelCase")]
    Result { request_id: String },
    #[serde(rename = "error", rename_all = "camelCase")]
    Error { request_id: String, error: String },
    #[serde(rename = "paseo_frame", rename_all = "camelCase")]
    Frame { is_binary: bool },
    #[serde(rename = "paseo_close")]
    Close,
}

impl From<ToPlugin> for Parcel {
    fn from(message: ToPlugin) -> Self {
        let named = |kind: &str| Parcel {
            message: Map::from_iter([("type".into(), kind.into())]),
            bytes: None,
        };
        match message {
            ToPlugin::Initialize(it) => {
                let mut parcel = named("initialize");
                if let Ok(Value::Object(fields)) = serde_json::to_value(it) {
                    parcel.message.extend(fields);
                }
                parcel
            }
            ToPlugin::Invoke {
                request,
                method,
                input,
            } => {
                let mut parcel = named("invoke");
                parcel.message.insert("requestId".into(), request.into());
                parcel.message.insert("method".into(), method.into());
                parcel.put("input", input);
                parcel
            }
            ToPlugin::Frame(frame) => {
                let mut parcel = named("paseo_frame");
                let is_binary = matches!(frame, Frame::Binary(_));
                parcel.message.insert("isBinary".into(), is_binary.into());
                parcel.put("data", frame.into());
                parcel
            }
            ToPlugin::CloseConnection => named("paseo_close"),
            ToPlugin::Shutdown => named("shutdown"),
        }
    }
}

impl From<Frame> for Content {
    fn from(frame: Frame) -> Self {
        match frame {
            Frame::Text(text) => Self::Json(Some(text.into())),
            Frame::Binary(bytes) => Self::Bytes(bytes),
        }
    }
}

impl Parcel {
    fn put(&mut self, field: &str, content: Content) {
        match content {
            Content::Json(Some(value)) => {
                self.message.insert(field.into(), value);
            }
            Content::Json(None) => {}
            Content::Bytes(content) => {
                self.bytes = Some(Bytes {
                    field: field.into(),
                    content,
                });
            }
        }
    }

    fn take(&mut self, field: &str) -> Content {
        match self.bytes.take_if(|bytes| bytes.field == field) {
            Some(bytes) => Content::Bytes(bytes.content),
            None => Content::Json(self.message.remove(field)),
        }
    }
}

impl TryFrom<Parcel> for FromPlugin {
    type Error = Unreadable;

    fn try_from(mut parcel: Parcel) -> Result<Self, Unreadable> {
        let (output, data) = (parcel.take("output"), parcel.take("data"));
        if let Some(bytes) = parcel.bytes {
            return Err(Unreadable(format!("no bytes belong in {}", bytes.field)));
        }
        let raw = serde_json::from_value(Value::Object(parcel.message));
        Ok(match raw.map_err(|error| Unreadable(error.to_string()))? {
            Raw::Ready(ready) => Self::Ready(ready),
            Raw::Fatal { error } => Self::Fatal(error),
            Raw::Result { request_id } => Self::Answer {
                request: request_id,
                answer: Ok(output),
            },
            Raw::Error { request_id, error } => Self::Answer {
                request: request_id,
                answer: Err(error),
            },
            Raw::Frame { is_binary } => Self::Frame(match (is_binary, data) {
                (true, Content::Bytes(bytes)) => Frame::Binary(bytes),
                (false, Content::Json(Some(Value::String(text)))) => Frame::Text(text),
                _ => return Err(Unreadable("a frame without its data".into())),
            }),
            Raw::Close => Self::CloseConnection,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(message: &Value, bytes: Option<(&str, &[u8])>) -> Result<FromPlugin, Unreadable> {
        let bytes = bytes.map(|(field, content)| Bytes {
            field: field.into(),
            content: content.into(),
        });
        let message = message.as_object().unwrap().clone();
        Parcel { message, bytes }.try_into()
    }

    #[test]
    fn an_answer_can_be_a_value_bytes_or_nothing() {
        let done = json!({"type": "result", "requestId": "1"});
        let answer = |content| {
            Ok(FromPlugin::Answer {
                request: "1".into(),
                answer: Ok(content),
            })
        };
        assert_eq!(read(&done, None), answer(Content::Json(None)));
        let bytes = Some(("output", &[1, 2][..]));
        assert_eq!(read(&done, bytes), answer(Content::Bytes(vec![1, 2])));
        let null = json!({"type": "result", "requestId": "1", "output": null});
        assert_eq!(read(&null, None), answer(Content::Json(Some(Value::Null))));
    }

    #[test]
    fn a_message_that_does_not_fit_is_refused() {
        for (message, bytes) in [
            (json!({"type": "unknown"}), None),
            (json!({"type": "result"}), None),
            (
                json!({"type": "paseo_frame", "isBinary": true, "data": "a"}),
                None,
            ),
            (
                json!({"type": "paseo_frame", "isBinary": false}),
                Some(("data", &[1][..])),
            ),
            (json!({"type": "paseo_close"}), Some(("other", &[1][..]))),
        ] {
            assert!(read(&message, bytes).is_err(), "{message}");
        }
    }
}
