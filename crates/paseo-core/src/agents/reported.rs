//! Whether an agent told its follower about its work by itself, so that the news that it finished
//! would say the same again.

use std::collections::BTreeSet;

#[derive(Debug, Default)]
pub struct Reported {
    told: bool,
    /// It used tools after it told, so there may be more to say.
    went_on: bool,
    /// Only a start after an end begins a new turn.
    ended: bool,
    tools: BTreeSet<String>,
    /// The agent is on another daemon. What it does and what it writes come in different ways, so
    /// a message can be here before the use of the tool that sent it.
    is_far: bool,
    /// The message is here, but not the use of the tool.
    lacks_tool: bool,
    writes: BTreeSet<String>,
}

impl Reported {
    pub fn far() -> Self {
        Self {
            is_far: true,
            ..Self::default()
        }
    }

    /// The agent wrote to its follower.
    pub fn wrote(&mut self) {
        self.told = true;
        self.went_on = false;
        self.lacks_tool = self.is_far && self.writes.is_empty();
    }

    pub fn starts(&mut self) {
        if self.ended {
            *self = Self {
                is_far: self.is_far,
                ..Self::default()
            };
        }
    }

    pub fn ends(&mut self) {
        self.ended = true;
    }

    pub fn uses_tool(&mut self, call: &str, name: &str, running: bool) {
        if writes_to_agents(name) {
            if running {
                self.writes.insert(call.into());
            } else {
                self.writes.remove(call);
            }
            // What came before belongs to the time before the message.
            if std::mem::take(&mut self.lacks_tool) {
                self.went_on = false;
            }
            return;
        }
        let known = if running {
            self.tools.insert(call.into());
            false
        } else {
            self.tools.remove(call)
        };
        // The end of a tool that ran before says nothing about what came after.
        if !known && self.told {
            self.went_on = true;
        }
    }

    pub fn is_enough(&self) -> bool {
        self.told && !self.went_on
    }
}

/// Whether this is the tool to write to another agent, under any of the names that providers give
/// it.
fn writes_to_agents(name: &str) -> bool {
    const TOOL: &str = "send_agent_prompt";
    let name = name.trim().to_lowercase();
    let Some(start) = name.strip_suffix(TOOL) else {
        return false;
    };
    let plain = matches!(start, "" | "paseo_" | "mcp_paseo_");
    plain || start.ends_with("__") || start.ends_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_work_after_the_report_makes_it_old() {
        let mut reported = Reported::default();
        reported.uses_tool("1", "Bash", true);
        reported.uses_tool("2", "mcp__paseo__send_agent_prompt", true);
        reported.wrote();
        reported.uses_tool("2", "mcp__paseo__send_agent_prompt", false);
        reported.uses_tool("1", "Bash", false);
        // The start of the first turn can come late.
        reported.starts();
        assert!(reported.is_enough());
        reported.uses_tool("3", "Bash", true);
        assert!(!reported.is_enough());
        reported.wrote();
        assert!(reported.is_enough());
        reported.ends();
        assert!(reported.is_enough());
        reported.starts();
        assert!(!reported.is_enough());
    }

    #[test]
    fn a_message_can_come_before_the_tool_that_sent_it() {
        let send = "send_agent_prompt";
        for (mut reported, is_enough) in [(Reported::far(), true), (Reported::default(), false)] {
            reported.wrote();
            reported.uses_tool("1", "Bash", true);
            reported.uses_tool("2", send, true);
            assert_eq!(reported.is_enough(), is_enough);
            // From here on both know when the message was written.
            reported.wrote();
            reported.uses_tool("3", "Bash", true);
            reported.uses_tool("2", send, false);
            assert!(!reported.is_enough());
        }
    }

    #[test]
    fn providers_name_the_tool_in_their_own_way() {
        for name in [
            "send_agent_prompt",
            " Paseo_Send_Agent_Prompt",
            "mcp_paseo_send_agent_prompt",
            "mcp__paseo_x__send_agent_prompt",
            "paseo.send_agent_prompt",
        ] {
            assert!(writes_to_agents(name), "{name}");
        }
        assert!(!writes_to_agents("resend_agent_prompt"));
        assert!(!writes_to_agents("send_agent_prompts"));
    }
}
