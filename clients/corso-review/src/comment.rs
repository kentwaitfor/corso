//! One comment.

use corso_content::diff::Spot;
use jiff::Timestamp;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct CommentId(pub(crate) String);

impl CommentId {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Comment {
    pub id: CommentId,
    pub spot: Spot,
    pub text: String,
    pub created: Timestamp,
    pub updated: Timestamp,
}
