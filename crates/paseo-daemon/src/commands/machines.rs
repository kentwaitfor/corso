//! Shows and changes which daemons on other machines may use this one.

use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};
use url::form_urlencoded::Serializer;

use super::Outcome;
use super::client::ask_owner;
use super::failure::Failure;
use crate::adapters::listening::Address;
use crate::connections::machine_door::{Answer, Question};

const LIMIT: Duration = Duration::from_secs(15);
const OPEN: &str = "This daemon has no password, so every machine that reaches it can connect.";

pub async fn invite(home: &Path) -> Result<Outcome, Failure> {
    let answer = ask(home, &Question::Invite).await?;
    let Answer::Invitation {
        key,
        code,
        seconds,
        listen,
        host_name,
    } = answer
    else {
        return Err(odd());
    };
    let listen: Address = listen.parse()?;
    let place = place(&listen, &host_name)?;
    let query = Serializer::new(String::new())
        .append_pair("daemonKey", &key)
        .append_pair("daemonCode", &code)
        .finish();
    let address = format!("tcp://{place}?{query}");
    let mut lines = vec![
        format!(
            "Run this on the other machine within {} minutes:",
            seconds / 60
        ),
        String::new(),
        format!("  paseo host add '{address}'"),
        String::new(),
        "The address works once. An earlier one does not work any more.".into(),
    ];
    lines.push(match &listen {
        Address::Network { port, .. } if listen.is_near() => format!(
            "This daemon listens only on this machine, at {listen}. To reach it from another one, change daemon.listen. If the other machine reaches this one over SSH, put ssh://{host_name}?daemonPort={port}& in place of tcp://{place}?."
        ),
        _ => format!("Change {place} if the other machine reaches this one in another way."),
    });
    let data = json!({ "address": address, "expiresInSeconds": seconds });
    Ok(outcome(data, address, lines))
}

pub async fn list(home: &Path) -> Result<Outcome, Failure> {
    let answer = ask(home, &Question::List).await?;
    let Answer::Machines {
        machines,
        has_password,
    } = answer
    else {
        return Err(odd());
    };
    let mut lines: Vec<_> = machines
        .iter()
        .map(|one| format!("{}  {}  last seen {}", one.id, one.name, one.last_seen_at))
        .collect();
    if lines.is_empty() {
        lines.push("No other machine is known.".into());
    }
    if !has_password {
        lines.push(OPEN.into());
    }
    let ids: Vec<_> = machines.iter().map(|one| one.id.clone()).collect();
    let data = json!({ "machines": machines, "hasPassword": has_password });
    Ok(outcome(data, ids.join("\n"), lines))
}

pub async fn forget(home: &Path, id: &str) -> Result<Outcome, Failure> {
    let answer = ask(home, &Question::Remove { id: id.into() }).await?;
    let Answer::Removed {
        was_known,
        has_password,
    } = answer
    else {
        return Err(odd());
    };
    if !was_known {
        let failure = Failure::new("MACHINE_UNKNOWN", format!("No machine has the id {id}."));
        return Err(failure.with_details("See them with: paseo-daemon machines"));
    }
    let mut lines = vec![format!("{id} cannot connect any more.")];
    if !has_password {
        lines = vec![format!("{id} is removed. {OPEN}")];
    }
    let data = json!({ "removed": id, "hasPassword": has_password });
    Ok(outcome(data, id.into(), lines))
}

async fn ask(home: &Path, question: &Question) -> Result<Answer, Failure> {
    match ask_owner(home, question, LIMIT).await? {
        Answer::Failed { error } => Err(Failure::new("REQUEST_FAILED", error)),
        answer => Ok(answer),
    }
}

fn odd() -> Failure {
    Failure::unknown("The daemon gave another kind of answer")
}

fn outcome(data: Value, id: String, lines: Vec<String>) -> Outcome {
    let data = match data {
        Value::Object(data) => data,
        _ => Map::new(),
    };
    Outcome {
        data,
        id,
        text: lines.join("\n"),
    }
}

/// How others most likely reach the daemon.
fn place(listen: &Address, host_name: &str) -> Result<String, Failure> {
    match listen {
        Address::Network { host, port } => {
            let is_everywhere = ["0.0.0.0", "::"].contains(&host.as_str());
            let named = Address::Network {
                host: if is_everywhere { host_name } else { host }.to_owned(),
                port: *port,
            };
            Ok(named.to_string())
        }
        Address::Socket(_) => Err(Failure::new(
            "NO_ADDRESS",
            "This daemon listens only on a socket. Other machines need a network address in daemon.listen.",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invitation_names_a_place_that_others_can_reach() {
        let place = |listen: &str| place(&listen.parse().unwrap(), "studio.local").ok();
        assert_eq!(place("0.0.0.0:1").as_deref(), Some("studio.local:1"));
        assert_eq!(place("[::]:1").as_deref(), Some("studio.local:1"));
        assert_eq!(place("10.0.0.2:1").as_deref(), Some("10.0.0.2:1"));
        assert_eq!(place("[fd00::1]:1").as_deref(), Some("[fd00::1]:1"));
        assert_eq!(place("/tmp/a.sock"), None);
    }
}
