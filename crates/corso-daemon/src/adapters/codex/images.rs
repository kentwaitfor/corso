//! The pictures of Codex: those that a tool gave back, that Codex made, and that it looked at.

use corso_core::timeline::{ToolCall, ToolStatus};
use serde_json::{Value, json};

use super::conversation::text;
use crate::adapters::pictures::{self, Album, Picture, taken};

/// Keeps the pictures of a finished item, and notes in it how they are shown.
pub async fn keep(album: &Album, item: &mut Value) {
    if !has_pictures(item) {
        return;
    }
    let (album, mut kept) = (album.clone(), item.take());
    let kept = pictures::apart(move || {
        note(&album, &mut kept);
        kept
    });
    *item = kept.await.unwrap_or_default();
}

fn has_pictures(item: &Value) -> bool {
    match item["type"].as_str() {
        Some("imageView" | "imageGeneration") => true,
        Some("mcpToolCall") => {
            let mut blocks = item["result"]["content"].as_array().into_iter().flatten();
            blocks.any(is_picture)
        }
        _ => false,
    }
}

fn note(album: &Album, item: &mut Value) {
    let found = match item["type"].as_str() {
        Some("imageView") => vec![Picture {
            path: first(item, &["path"]),
            ..Picture::default()
        }],
        Some("imageGeneration") if item["status"] == "failed" => vec![],
        Some("imageGeneration") => vec![made(item)],
        _ => {
            let blocks = item["result"]["content"].as_array_mut();
            let blocks = blocks.into_iter().flatten();
            let blocks = blocks.filter(|block| is_picture(block));
            let taken = blocks.map(|block| Picture {
                data: taken(&mut block["data"]),
                mime: text(&block["mimeType"]),
                ..Picture::default()
            });
            taken.collect()
        }
    };
    album.note(item, found);
}

/// Whether a tool's result has a picture here.
pub fn is_picture(block: &Value) -> bool {
    block["type"] == "image" && block["data"].is_string() && block["mimeType"].is_string()
}

/// A picture that Codex made. Versions of Codex differ in how they pass it on.
fn made(item: &mut Value) -> Picture {
    let saved = first(item, &["savedPath", "saved_path"]);
    let result = &mut item["result"];
    let mut picture = match taken(result) {
        Some(result) => {
            let result = result.trim();
            let start = result.get(..11).unwrap_or_default();
            let is_data = start.eq_ignore_ascii_case("data:image/") || is_base64(result);
            let result = Some(result.to_owned());
            match is_data {
                true => Picture {
                    data: result,
                    ..Picture::default()
                },
                false => Picture {
                    url: result,
                    ..Picture::default()
                },
            }
        }
        None => Picture {
            path: first(result, &["path", "savedPath", "saved_path"]),
            url: first(result, &["url"]),
            data: first(result, &["data"]),
            mime: first(result, &["mimeType", "mime_type"]),
        },
    };
    picture.path = saved.or(picture.path);
    picture
}

/// Short texts are not taken for a picture, because they can be a name.
fn is_base64(text: &str) -> bool {
    let is_digit = |byte: &u8| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/');
    let digits = text.bytes().take_while(|byte| is_digit(byte)).count();
    text.len() > 64 && matches!(&text[digits..], "" | "=" | "==")
}

fn first(fields: &Value, names: &[&str]) -> Option<String> {
    let found = names.iter().find_map(|name| fields[*name].as_str());
    found.map(str::to_owned)
}

/// The row for a picture that Codex could not make.
pub fn failed(item: &Value) -> Option<ToolCall> {
    if item["type"] != "imageGeneration" || item["status"] != "failed" {
        return None;
    }
    let why = Some(&item["failure"]).filter(|why| !why.is_null()).cloned();
    let prompt = first(item, &["revisedPrompt", "revised_prompt"]);
    Some(ToolCall {
        call_id: text(&item["id"])?,
        agent_message: None,
        name: "image_generation".into(),
        mcp: None,
        status: ToolStatus::Failed,
        error: Some(why.unwrap_or_else(|| json!({ "message": "Image generation failed" }))),
        detail: json!({ "type": "unknown", "input": { "prompt": prompt }, "output": null }),
        metadata: None,
    })
}

#[cfg(test)]
mod tests {
    use corso_core::timeline::Item;

    use super::*;
    use crate::adapters::files::TestFolder;

    /// The texts of the messages that show an item's pictures.
    async fn shown(home: &TestFolder, mut item: Value) -> Vec<String> {
        item["id"] = "c".into();
        keep(&Album::new(&home.0), &mut item).await;
        let shown = pictures::noted(&item, "c").into_iter();
        let texts = shown.map(|item| match item {
            Item::AssistantMessage { text, .. } => text.trim().to_owned(),
            _ => panic!("not a message"),
        });
        texts.collect()
    }

    #[tokio::test]
    async fn a_picture_that_codex_made_is_shown_from_where_it_is() {
        let home = TestFolder::new();
        let made = |more: Value| {
            let mut item = json!({ "type": "imageGeneration", "status": "completed" });
            for (name, value) in more.as_object().unwrap() {
                item[name] = value.clone();
            }
            item
        };
        let data = "QUJD".repeat(30);
        let saved = made(json!({ "savedPath": "/tmp/a.png", "result": data }));
        assert_eq!(shown(&home, saved).await, ["![Image](file:///tmp/a.png)"]);
        let named = made(json!({ "result": { "url": "https://a.test/a.png" } }));
        assert_eq!(
            shown(&home, named).await,
            ["![Image](https://a.test/a.png)"]
        );
        // This is too short to be a picture.
        let short = made(json!({ "result": "QUJD" }));
        assert_eq!(shown(&home, short).await, ["![Image](QUJD)"]);
        let given = shown(&home, made(json!({ "result": data }))).await;
        assert!(given[0].starts_with("![Image](file:///") && given[0].ends_with(".png)"));
        assert!(shown(&home, made(json!({ "result": "" }))).await.is_empty());
    }

    #[tokio::test]
    async fn a_picture_that_codex_looked_at_is_shown() {
        let home = TestFolder::new();
        let item = json!({ "type": "imageView", "path": "/tmp/a b.png" });
        assert_eq!(
            shown(&home, item).await,
            ["![Image](file:///tmp/a%20b.png)"]
        );
    }

    #[test]
    fn a_failure_says_why() {
        let mut item = json!({
            "type": "imageGeneration", "id": "c", "status": "failed", "revisedPrompt": "a dog",
        });
        let call = failed(&item).unwrap();
        assert_eq!(
            call.error,
            Some(json!({ "message": "Image generation failed" }))
        );
        assert_eq!(call.detail["input"], json!({ "prompt": "a dog" }));
        item["failure"] = json!({ "message": "No" });
        assert_eq!(
            failed(&item).unwrap().error,
            Some(json!({ "message": "No" }))
        );
        item["status"] = "completed".into();
        assert!(failed(&item).is_none());
    }
}
