//! Short names for long texts.

use sha2::{Digest, Sha256};

/// As Paseo makes it, in hexadecimal.
pub fn text_digest(text: &str) -> String {
    let hash = Sha256::digest(text);
    hash.iter().map(|byte| format!("{byte:02x}")).collect()
}
