//! The options that Paseo lets a user set for Codex, and what may be in each of them.

use serde_json::{Map, Value};

use super::ID;
use super::setup::PLAN;
use crate::adapters::shapes::Shape::{
    self, Either, Fields, Flag, Named, Needs, OneOf, Text, Texts,
};
use crate::providers::ProviderError;
use crate::providers::speed::SPEED;

const RULE: Shape = OneOf(&["allow", "deny"]);

const OPTIONS: Shape = Fields(&[
    (SPEED, Text),
    (PLAN, Flag),
    (
        "approval_policy",
        Either(
            &OneOf(&["untrusted", "on-request", "never"]),
            &Needs(
                "granular",
                &[(
                    "granular",
                    Fields(&[
                        ("sandbox_approval", Flag),
                        ("rules", Flag),
                        ("mcp_elicitations", Flag),
                        ("request_permissions", Flag),
                        ("skill_approval", Flag),
                    ]),
                )],
            ),
        ),
    ),
    (
        "sandbox_mode",
        OneOf(&["read-only", "workspace-write", "danger-full-access"]),
    ),
    (
        "sandbox_workspace_write",
        Fields(&[
            ("writable_roots", Texts),
            ("network_access", Flag),
            ("exclude_slash_tmp", Flag),
            ("exclude_tmpdir_env_var", Flag),
        ]),
    ),
    (
        "web_search",
        OneOf(&["disabled", "cached", "indexed", "live"]),
    ),
    (
        "features",
        Fields(&[
            (
                "network_proxy",
                Either(
                    &Flag,
                    &Fields(&[
                        ("enabled", Flag),
                        ("proxy_url", Text),
                        ("socks_url", Text),
                        ("enable_socks5", Flag),
                        ("enable_socks5_udp", Flag),
                        ("allow_local_binding", Flag),
                        ("allow_upstream_proxy", Flag),
                        ("dangerously_allow_all_unix_sockets", Flag),
                        ("dangerously_allow_non_loopback_proxy", Flag),
                        ("domains", Named(&RULE)),
                        ("unix_sockets", Named(&RULE)),
                    ]),
                ),
            ),
            ("multi_agent_v2", Flag),
        ]),
    ),
]);

/// Refuses options that Codex does not have, or not with such a value, in Paseo's words.
pub fn check(options: &Map<String, Value>) -> Result<(), ProviderError> {
    OPTIONS.check_all(ID, options)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn issues(options: Value) -> String {
        let checked = check(options.as_object().unwrap());
        let error = checked.err().map(|error| error.0).unwrap_or_default();
        error.replace("Invalid providerOptions for 'codex': ", "")
    }

    #[test]
    fn options_that_codex_has_are_fine() {
        let options = json!({
            "service_tier": "fast",
            "plan_mode": true,
            "approval_policy": { "granular": { "rules": true } },
            "sandbox_workspace_write": { "writable_roots": ["/a"], "network_access": true },
            "features": { "network_proxy": { "domains": { "a.example": "allow" } } },
        });
        assert_eq!(issues(options), "");
        let options = json!({ "approval_policy": "never", "features": { "network_proxy": true } });
        assert_eq!(issues(options), "");
    }

    /// The expected texts are what Paseo's own check says.
    #[test]
    fn others_are_refused_in_paseos_words() {
        let cases = [
            (
                json!({ "effort": "unknown" }),
                r#"providerOptions: Unrecognized key: "effort""#,
            ),
            (
                json!({ "effort": 1, "a-b": 2 }),
                r#"providerOptions: Unrecognized keys: "effort", "a-b""#,
            ),
            (
                json!({ "service_tier": null }),
                "providerOptions.service_tier: Invalid input: expected string, received null",
            ),
            (
                json!({ "approval_policy": { "x": 2 } }),
                "providerOptions.approval_policy: Invalid option: expected one of \
                 \"untrusted\"|\"on-request\"|\"never\"; \
                 providerOptions.approval_policy.granular: Invalid input: expected object, \
                 received undefined; providerOptions.approval_policy: Unrecognized key: \"x\"",
            ),
            (
                json!({ "sandbox_workspace_write": { "writable_roots": ["a", 3], "zip": 1 } }),
                "providerOptions.sandbox_workspace_write.writable_roots[1]: Invalid input: \
                 expected string, received number; providerOptions.sandbox_workspace_write: \
                 Unrecognized key: \"zip\"",
            ),
            (
                json!({ "features": { "network_proxy": {
                    "domains": { "a.b": "x" }, "unix_sockets": [],
                } } }),
                "providerOptions.features.network_proxy: Invalid input: expected boolean, \
                 received object; providerOptions.features.network_proxy.domains[\"a.b\"]: \
                 Invalid option: expected one of \"allow\"|\"deny\"; \
                 providerOptions.features.network_proxy.unix_sockets: Invalid input: expected \
                 record, received array",
            ),
        ];
        for (options, expected) in cases {
            assert_eq!(issues(options), expected);
        }
    }
}
