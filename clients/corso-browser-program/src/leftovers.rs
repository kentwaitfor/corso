//! What is left in the folder of the program of profiles that are gone.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::Path;
use std::thread::{self, JoinHandle};

use corso_browser_link::PartitionName;

/// What a folder is called until it is deleted.
const OLD: &str = "old-";

/// Deletes what pages have kept in profiles that `is_there` does not know. Call this before the program starts.
///
/// Such a folder is left if the app ends while it removes a profile. It has another name at once, so that a new profile
/// does not find it. The rest may take long and is done in the background.
pub fn clean(data: &Path, is_there: impl Fn(&str) -> bool) -> io::Result<JoinHandle<()>> {
    let mut old = Vec::new();
    let folders = match fs::read_dir(data) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        folders => Some(folders?),
    };
    for folder in folders.into_iter().flatten() {
        let name = folder?.file_name();
        let is_old = name.to_str().is_some_and(|name| name.starts_with(OLD));
        if is_old {
            old.push(data.join(name));
        } else if is_gone(&name, &is_there) {
            let mut aside = OsString::from(OLD);
            aside.push(&name);
            let aside = data.join(aside);
            if aside.exists() {
                fs::remove_dir_all(&aside)?;
            }
            fs::rename(data.join(name), &aside)?;
            old.push(aside);
        }
    }
    Ok(thread::spawn(move || {
        for folder in old {
            // The next start tries it again.
            let _ = fs::remove_dir_all(folder);
        }
    }))
}

fn is_gone(name: &OsString, is_there: &impl Fn(&str) -> bool) -> bool {
    let partition = name.to_str().and_then(PartitionName::of_folder);
    let profile = partition.as_ref().and_then(PartitionName::profile);
    profile.is_some_and(|profile| !is_there(profile))
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::env;

    use super::*;

    #[test]
    fn only_what_is_left_of_profiles_goes() {
        let data = env::temp_dir().join(format!("corso-leftovers-{}", std::process::id()));
        let stays = [
            "Default",
            "host-a1",
            "host-a1-profile-work",
            "hyphen-data",
            "profile-work",
        ];
        let goes = [
            "host-a1-profile-gone",
            "old-profile-gone",
            "old-profile-gone-2",
            "profile-gone",
        ];
        for folder in stays.iter().chain(&goes) {
            fs::create_dir_all(data.join(folder).join("Cache")).unwrap();
        }
        let cleaned = clean(&data, |profile| profile == "work").unwrap();
        assert!(!data.join("profile-gone").exists());
        cleaned.join().unwrap();
        let left = fs::read_dir(&data).unwrap();
        let left: BTreeSet<_> = left.map(|left| left.unwrap().file_name()).collect();
        fs::remove_dir_all(&data).unwrap();
        assert_eq!(left, stays.map(OsString::from).into());
        // There is nothing before the first start.
        assert!(clean(&data, |_| false).is_ok());
    }
}
