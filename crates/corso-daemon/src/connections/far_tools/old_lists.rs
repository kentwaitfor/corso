//! Lists of daemons from before Paseo 0.20. They cannot search, so everything is fetched and searched here.

use corso_core::search::{Closeness, Search as Words};
use corso_protocol::{
    AgentSnapshotPayload, CreationSnapshotWorkspace as Workspace,
    FetchAgentsResponseMessagePayloadEntriesItem as Entry,
};
use serde_json::{Value, json};

use super::super::order::Rank;
use super::super::tool_requests::row as agent_row;
use super::super::workspace_tools::{branch, folder, row as workspace_row};
use super::{Done, PAGE, Search, Setback, Visit};
use crate::workspaces::facts;

const RELATIVE: &str = "Home-relative or relative cwd filters require a destination daemon with discoveryQuery \
                        support; pass an absolute path on the target host.";

pub async fn agents(there: &mut Visit, search: Search) -> Done {
    check_folder(&search)?;
    let mut wide = Search {
        filter: search.filter.clone(),
        ..search
    };
    wide.filter
        .retain(|name, _| !["query", "workspaceId", "cwd"].contains(&&**name));
    let mut found: Vec<Entry> = vec![];
    let mut page = json!({ "limit": PAGE });
    loop {
        let part = there.agents(&wide, json!({ "page": page })).await?;
        found.extend(part.entries);
        match part
            .page_info
            .next_cursor
            .filter(|_| part.page_info.has_more)
        {
            Some(cursor) => page["cursor"] = cursor.into(),
            None => break,
        }
    }
    let style = Style::of(found.iter().map(|entry| &*entry.agent.cwd), &search);
    let words = search.text("query").and_then(Words::new);
    let archived = search.filter.get("includeArchived") == Some(&Value::Bool(true));
    let labels = search.filter.get("labels").and_then(Value::as_object);
    let statuses = search.filter.get("statuses").and_then(Value::as_array);
    let mut rows = vec![];
    for entry in &found {
        let agent = &entry.agent;
        let has = |(name, value): (&String, &Value)| {
            let known = agent.labels.as_ref().and_then(|labels| labels.get(name));
            known.map(String::as_str) == value.as_str()
        };
        let place = search.text("workspaceId");
        let wanted = (archived || agent.archived_at.as_ref().is_none())
            && (search.background || agent.background != Some(true))
            && place.is_none_or(|id| agent.workspace_id.as_deref() == Some(id))
            && labels.is_none_or(|labels| labels.iter().all(has))
            && statuses.is_none_or(|known| known.contains(&json!(agent.status)))
            && style.holds(search.text("cwd"), &agent.cwd);
        if !wanted {
            continue;
        }
        let how = words.as_ref().map(|words| closeness(words, entry));
        if how != Some(None) {
            rows.push((Rank::of_far_agent(agent, how.flatten()), agent));
        }
    }
    rows.sort_by(|(a, _), (b, _)| a.cmp(b));
    let total = rows.len();
    rows.truncate(search.limit);
    let rows: Vec<_> = rows
        .into_iter()
        .map(|(_, agent)| agent_row(agent))
        .collect();
    Ok(json!({ "hasMore": rows.len() < total, "agents": rows, "totalCount": total }))
}

fn closeness(words: &Words, entry: &Entry) -> Option<Closeness> {
    let AgentSnapshotPayload {
        id,
        cwd,
        title,
        provider,
        ..
    } = &entry.agent;
    let running = entry.agent.runtime_info.as_ref();
    let running = running.and_then(|info| info.model.clone().flatten());
    let model = running.or(entry.agent.model.clone()).unwrap_or_default();
    let whole = match model.is_empty() {
        true => String::new(),
        false => format!("{provider}/{model}"),
    };
    let project = json!(entry.project);
    let of = |path: &str| {
        project
            .pointer(path)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    words.closeness(&[
        title.as_deref().unwrap_or_default(),
        id,
        cwd,
        of("/workspaceName"),
        of("/checkout/currentBranch"),
        of("/projectName"),
        provider,
        &model,
        &whole,
    ])
}

pub async fn workspaces(there: &mut Visit, search: Search) -> Done {
    check_folder(&search)?;
    let words = search.text("query").and_then(Words::new);
    let mut wide = Search {
        filter: search.filter.clone(),
        ..search
    };
    wide.filter
        .retain(|name, _| !["query", "cwd"].contains(&&**name));
    // A hidden workspace is found by its whole name.
    if words.is_some() && there.offers("backgroundWorkspaces") {
        wide.background = true;
        wide.filter.insert("includeBackground".into(), true.into());
    }
    let mut found: Vec<Workspace> = vec![];
    let mut page = json!({ "limit": PAGE });
    loop {
        let part = there.workspaces(&wide, json!({ "page": page })).await?;
        found.extend(part.entries);
        match part
            .page_info
            .next_cursor
            .filter(|_| part.page_info.has_more)
        {
            Some(cursor) => page["cursor"] = cursor.into(),
            None => break,
        }
    }
    let style = Style::of(found.iter().map(folder), &search);
    let mut rows = vec![];
    for workspace in &found {
        let project = search.text("projectId");
        let hidden = workspace.background == Some(true);
        let wanted = (!hidden || search.background || search.text("query") == Some(&workspace.id))
            && project.is_none_or(|id| workspace.project_id.as_deref() == Some(id))
            && style.holds(search.text("cwd"), folder(workspace));
        let closeness = match &words {
            _ if !wanted => None,
            None => Some(Closeness::Word),
            Some(words) => {
                let title = workspace.title.clone().flatten().unwrap_or_default();
                let notes = workspace.metadata.clone().unwrap_or_default();
                let notes = facts(&notes.into_iter().collect());
                let mut names = vec![
                    &*workspace.name,
                    &title,
                    branch(workspace).unwrap_or_default(),
                    workspace
                        .project_display_name
                        .as_deref()
                        .unwrap_or_default(),
                    workspace.project_id.as_deref().unwrap_or_default(),
                    folder(workspace),
                    &workspace.id,
                ];
                let labels = workspace.labels.iter().flatten();
                names.extend(labels.map(String::as_str));
                names.extend(notes.iter().map(String::as_str));
                words.closeness(&names)
            }
        };
        if let Some(closeness) = closeness {
            rows.push((Rank::of_workspace(workspace, closeness), workspace));
        }
    }
    rows.sort_by(|(a, _), (b, _)| a.cmp(b));
    let total = rows.len();
    rows.truncate(search.limit);
    let rows: Vec<_> = rows
        .into_iter()
        .map(|(_, one)| workspace_row(one))
        .collect();
    Ok(json!({ "hasMore": rows.len() < total, "workspaces": rows, "totalCount": total }))
}

fn check_folder(search: &Search) -> Result<(), Setback> {
    let folder = search.text("cwd");
    match folder.is_none_or(|folder| folder.starts_with(['/', '\\']) || has_drive(folder)) {
        true => Ok(()),
        false => Err(Setback::new(RELATIVE)),
    }
}

/// `C:\` or `C:/`
fn has_drive(path: &str) -> bool {
    matches!(path.as_bytes(), [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic())
}

/// How the other machine writes its folders.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    Unix,
    Windows,
}

impl Style {
    fn of<'a>(mut folders: impl Iterator<Item = &'a str>, search: &'a Search) -> Self {
        let style = |path: &str| match path.trim() {
            path if has_drive(path) || path.starts_with("\\\\") => Some(Self::Windows),
            path if path.starts_with('/') && !path.starts_with("//") => Some(Self::Unix),
            _ => None,
        };
        let known = folders.find_map(style);
        let known = known.or_else(|| style(search.text("cwd")?));
        known.unwrap_or(Self::Unix)
    }

    /// Whether `path` is the folder or something in it.
    fn holds(self, folder: Option<&str>, path: &str) -> bool {
        let Some(folder) = folder else {
            return true;
        };
        self.parts(path).starts_with(&self.parts(folder))
    }

    fn parts(self, path: &str) -> Vec<String> {
        let path = match self {
            Self::Unix => path.trim().to_owned(),
            Self::Windows => path.trim().replace('\\', "/").to_lowercase(),
        };
        let mut parts = vec![];
        for part in path.split('/') {
            match part {
                "" | "." => {}
                ".." => drop(parts.pop()),
                part => parts.push(part.to_owned()),
            }
        }
        parts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_holds_what_is_in_it() {
        let unix = |folder, path| Style::Unix.holds(Some(folder), path);
        assert!(unix("/a/b/", "/a/b") && unix("/a/x/../b", "/a/b/c") && unix("/", "/a"));
        assert!(!unix("/a/b", "/a/bc") && !unix("/a/b", "/a") && !unix("/a", "/A"));
        let windows = |folder, path| Style::Windows.holds(Some(folder), path);
        assert!(windows("C:\\Code", "c:/code/x") && !windows("C:\\Code", "D:\\Code"));
        assert!(Style::Unix.holds(None, "/a"));
    }

    #[test]
    fn a_folder_has_to_be_a_whole_one() {
        let search = |folder: &str| Search {
            filter: [("cwd".to_owned(), folder.into())].into_iter().collect(),
            background: false,
            limit: 1,
        };
        assert!(check_folder(&search("/a")).is_ok() && check_folder(&search("C:/a")).is_ok());
        assert!(check_folder(&search("~/a")).is_err() && check_folder(&search("a")).is_err());
        let folders = ["", "D:\\x"].into_iter();
        assert_eq!(Style::of(folders, &search("/a")), Style::Windows);
        assert_eq!(Style::of([].into_iter(), &search("/a")), Style::Unix);
    }
}
