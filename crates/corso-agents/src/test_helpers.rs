//! What tests of this and other crates share.

use super::*;

impl Agents {
    /// Takes a message of the user.
    pub async fn send(
        &self,
        id: &str,
        words: impl Into<Words>,
        message: Option<&str>,
        when: When,
    ) -> Result<Option<Queued>, AgentError> {
        self.send_from(id, words, None, message, when).await
    }

    /// Takes a message of the user or of an agent.
    pub async fn send_from(
        &self,
        id: &str,
        words: impl Into<Words>,
        sender: Option<Sender>,
        message: Option<&str>,
        when: When,
    ) -> Result<Option<Queued>, AgentError> {
        self.send_in_mode(id, words, sender, message, when, None)
            .await
    }
}
