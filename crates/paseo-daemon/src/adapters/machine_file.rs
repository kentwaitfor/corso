//! The daemons on other machines that this one knows, in `machines.json`, and its own key for them in
//! `machine-key.json`.

use std::path::{Path, PathBuf};

use anyhow::{Context, ensure};
use paseo_core::machines::{Machine, MachineId, MachineKey, Machines, Mark};
use paseo_relay::MachineKeys;
use serde::{Deserialize, Serialize};

use super::files;

const VERSION: u8 = 1;

/// Makes the key if there is none. One that cannot be read is replaced, and then this daemon has to be added again
/// everywhere. One of a later version stays, and is an error.
pub fn own_keys(home: &Path) -> anyhow::Result<MachineKeys> {
    let path = home.join("machine-key.json");
    if let Some(text) = files::read_optional(&path)? {
        files::private_file(&path)?;
        let version = serde_json::from_str(&text)
            .ok()
            .map(|saved: AnyKey| saved.v);
        ensure!(
            version.is_none_or(|version| version == VERSION),
            "machine-key.json has an unknown version"
        );
        match read_keys(&text) {
            Some(keys) => return Ok(keys),
            None => tracing::warn!("this machine's key is broken and is replaced"),
        }
    }
    let keys = MachineKeys::make(rand::fill);
    let saved = SavedKey {
        v: VERSION,
        secret_key: keys.write_secret(),
    };
    let text = format!("{}\n", serde_json::to_string_pretty(&saved)?);
    files::write_private(&path, text)?;
    Ok(keys)
}

fn read_keys(text: &str) -> Option<MachineKeys> {
    let saved: SavedKey = serde_json::from_str(text).ok()?;
    MachineKeys::read(&saved.secret_key).ok()
}

/// A key of any version.
#[derive(Deserialize)]
struct AnyKey {
    v: serde_json::Value,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedKey {
    v: u8,
    secret_key: String,
}

pub struct MachineFile(PathBuf);

impl MachineFile {
    pub fn new(home: &Path) -> Self {
        Self(home.join("machines.json"))
    }

    pub fn exists(&self) -> bool {
        self.0.exists()
    }

    pub fn load(&self) -> anyhow::Result<Machines> {
        let Some(text) = files::read_optional(&self.0)? else {
            return Ok(Machines::default());
        };
        files::private_file(&self.0)?;
        let saved: Saved = serde_json::from_str(&text).context("machines.json")?;
        ensure!(saved.v == VERSION, "machines.json has an unknown version");
        let known = saved.machines.into_iter().map(Machine::from).collect();
        Ok(Machines::new(known, saved.password))
    }

    pub fn save(&self, machines: &Machines) -> anyhow::Result<()> {
        let saved = Saved {
            v: VERSION,
            password: machines.mark().clone(),
            machines: machines.all().iter().map(SavedMachine::from).collect(),
        };
        let text = serde_json::to_string_pretty(&saved)?;
        Ok(files::write_private(&self.0, format!("{text}\n"))?)
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    v: u8,
    /// The hash of the password for which the list counts.
    password: Mark,
    machines: Vec<SavedMachine>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SavedMachine {
    id: String,
    public_key: String,
    name: String,
    added_at: String,
    last_seen_at: String,
}

impl From<&Machine> for SavedMachine {
    fn from(machine: &Machine) -> Self {
        let machine = machine.clone();
        Self {
            id: machine.id.0,
            public_key: machine.key.0,
            name: machine.name,
            added_at: machine.added,
            last_seen_at: machine.last_seen,
        }
    }
}

impl From<SavedMachine> for Machine {
    fn from(saved: SavedMachine) -> Self {
        Self {
            id: MachineId(saved.id),
            key: MachineKey(saved.public_key),
            name: saved.name,
            added: saved.added_at,
            last_seen: saved.last_seen_at,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use paseo_core::machines::Reason;

    use super::*;
    use crate::adapters::files::TestFolder;

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn the_own_key_lasts_and_only_a_broken_one_is_replaced() {
        let folder = TestFolder::new();
        let path = folder.0.join("machine-key.json");
        let first = own_keys(&folder.0).unwrap().public();
        assert_eq!(mode(&path), 0o600);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(own_keys(&folder.0).unwrap().public(), first);
        assert_eq!(mode(&path), 0o600);
        std::fs::write(&path, "{}").unwrap();
        let second = own_keys(&folder.0).unwrap().public();
        assert!(second != first);
        assert_eq!(own_keys(&folder.0).unwrap().public(), second);
        for other in [r#"{"v":2,"secretKey":"s"}"#, r#"{"v":"next"}"#] {
            std::fs::write(&path, other).unwrap();
            assert!(own_keys(&folder.0).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), other);
        }
    }

    #[test]
    fn known_machines_are_there_again() {
        let folder = TestFolder::new();
        let file = MachineFile::new(&folder.0);
        assert!(file.load().unwrap().all().is_empty());
        let mut machines = Machines::new(vec![], Some("hash".into()));
        let machine = Machine {
            id: MachineId("m".into()),
            key: MachineKey("k".into()),
            name: "n".into(),
            added: "1".into(),
            last_seen: "2".into(),
        };
        machines.add(machine, Reason::Password).unwrap();
        file.save(&machines).unwrap();
        let path = folder.0.join("machines.json");
        assert_eq!(mode(&path), 0o600);
        let again = file.load().unwrap();
        assert_eq!(
            (again.all(), again.mark()),
            (machines.all(), machines.mark())
        );
        std::fs::write(&path, r#"{"v":2,"password":null,"machines":[]}"#).unwrap();
        assert!(file.load().is_err());
    }
}
