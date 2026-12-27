//! The daemons on other machines that the user saved, in `hosts.json`. Addresses can have passwords in them, so only
//! the user can read the file.

use std::path::{Path, PathBuf};

use corso_core::hosts::{Connection, Host, HostId, HostKey, Hosts, Source};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};

use super::files;

pub struct HostFile(PathBuf);

impl HostFile {
    pub fn new(home: &Path) -> Self {
        Self(home.join("hosts.json"))
    }

    pub fn load(&self) -> anyhow::Result<Hosts> {
        let Some(text) = files::read_optional(&self.0)? else {
            return Ok(Hosts::default());
        };
        files::private_file(&self.0)?;
        // An error of the reader can quote the file, and so a password.
        let saved: Vec<Saved> = serde_json::from_str(&text)
            .map_err(|error| anyhow::anyhow!("line {} has a mistake", error.line()))?;
        let hosts: Result<Vec<_>, _> = saved.into_iter().map(Host::try_from).collect();
        Ok(Hosts::new(hosts?))
    }

    pub fn save(&self, hosts: &Hosts) -> anyhow::Result<()> {
        let saved: Vec<_> = hosts.all().iter().map(Saved::from).collect();
        Ok(files::write_private(
            &self.0,
            serde_json::to_string(&saved)?,
        )?)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Saved {
    registration_id: HostId,
    server_id: Option<String>,
    connection: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    daemon_key: Option<HostKey>,
    label: Option<String>,
    metadata: IndexMap<String, String>,
    source: Source,
    enabled: bool,
    last_online_at: Option<String>,
}

impl From<&Host> for Saved {
    fn from(host: &Host) -> Self {
        Self {
            registration_id: host.id.clone(),
            server_id: host.server.clone(),
            connection: host.connection.secret_text().to_owned(),
            daemon_key: host.key.clone(),
            label: host.label.clone(),
            metadata: host.notes.iter().cloned().collect(),
            source: host.source.clone(),
            enabled: host.enabled,
            last_online_at: host.last_online.clone(),
        }
    }
}

impl TryFrom<Saved> for Host {
    type Error = corso_core::hosts::TargetError;

    fn try_from(saved: Saved) -> Result<Self, Self::Error> {
        Ok(Self {
            id: saved.registration_id,
            server: saved.server_id,
            connection: Connection::read(saved.connection)?,
            key: saved.daemon_key,
            label: saved.label,
            notes: saved.metadata.into_iter().collect(),
            source: saved.source,
            enabled: saved.enabled,
            last_online: saved.last_online_at,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use corso_core::hosts::{Actor, NewHost};

    use super::*;
    use crate::adapters::files::TestFolder;

    #[test]
    fn hosts_are_there_again_and_only_the_user_reads_them() {
        let folder = TestFolder::new();
        let file = HostFile::new(&folder.0);
        assert!(file.load().unwrap().all().is_empty());
        let mut hosts = Hosts::default();
        let new = NewHost {
            connection: "tcp://b:1?password=secret".into(),
            label: Some("B".into()),
            notes: vec![("z".into(), "1".into()), ("a".into(), "2".into())],
            key: Some("k".into()),
        };
        let actor = Actor {
            source: "owner".into(),
            manages: true,
        };
        hosts
            .add(new, &actor, HostId("a".into()), "".into())
            .unwrap();
        file.save(&hosts).unwrap();
        let path = folder.0.join("hosts.json");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let again = file.load().unwrap();
        assert_eq!(format!("{again:?}"), format!("{hosts:?}"));

        std::fs::write(&path, r#"[{"connection":"secret","enabled":"secret"}]"#).unwrap();
        let error = file.load().unwrap_err();
        assert!(!format!("{error:?}").contains("secret"));
    }
}
