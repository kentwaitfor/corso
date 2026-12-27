//! Which agent follows which, so that a restart loses no news.

use std::sync::Arc;

use paseo_core::agents::following::Following;
use rusqlite::{OptionalExtension, Row, params};
use uuid::Uuid;

use super::Database;

pub struct Subscriptions {
    database: Arc<Database>,
}

const COLUMNS: &str = "id, subscriber_agent_id, target_agent_id, target_server_id, \
                       bound_to_parent, last_notified_turn_id, created_at";

impl Subscriptions {
    pub fn new(database: Arc<Database>) -> Self {
        Self { database }
    }

    /// The oldest first.
    pub fn all(&self) -> rusqlite::Result<Vec<Following>> {
        self.database.read(|sql| {
            let mut rows = sql.prepare(&format!(
                "SELECT {COLUMNS} FROM agent_subscriptions ORDER BY created_at, id"
            ))?;
            rows.query_map([], following)?.collect()
        })
    }

    /// Lets an agent follow another one. If it does already, only what is given here changes.
    pub fn add(
        &self,
        follower: &str,
        followed: &str,
        server: Option<&str>,
        by_birth: Option<bool>,
        last: Option<&str>,
        now: &str,
    ) -> rusqlite::Result<Following> {
        self.database.write(|sql| {
            let known: Option<String> = sql
                .query_row(
                    "SELECT id FROM agent_subscriptions WHERE subscriber_agent_id = ? \
                     AND target_agent_id = ? AND target_server_id IS ?",
                    params![follower, followed, server],
                    |row| row.get(0),
                )
                .optional()?;
            let id = known.unwrap_or_else(|| Uuid::new_v4().to_string());
            sql.query_row(
                &format!(
                    "INSERT INTO agent_subscriptions ({COLUMNS}, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, COALESCE(?5, 0), ?6, ?7, ?7) \
                     ON CONFLICT (id) DO UPDATE SET updated_at = ?7, \
                     bound_to_parent = COALESCE(?5, bound_to_parent), \
                     last_notified_turn_id = COALESCE(?6, last_notified_turn_id) \
                     RETURNING {COLUMNS}"
                ),
                params![id, follower, followed, server, by_birth, last, now],
                following,
            )
        })
    }

    /// The follower knows about this turn.
    pub fn note(&self, id: &str, turn: &str, now: &str) -> rusqlite::Result<()> {
        self.database.write(|sql| {
            sql.execute(
                "UPDATE agent_subscriptions SET last_notified_turn_id = ?2, updated_at = ?3 \
                 WHERE id = ?1",
                [id, turn, now],
            )
            .map(drop)
        })
    }

    pub fn remove(&self, id: &str) -> rusqlite::Result<()> {
        let one = "DELETE FROM agent_subscriptions WHERE id = ?";
        self.database.write(|sql| sql.execute(one, [id]).map(drop))
    }

    /// Forgets everything that an agent follows, also on other computers.
    pub fn remove_follower(&self, agent: &str) -> rusqlite::Result<()> {
        let all = "DELETE FROM agent_subscriptions WHERE subscriber_agent_id = ?";
        self.database
            .write(|sql| sql.execute(all, [agent]).map(drop))
    }
}

fn following(row: &Row) -> rusqlite::Result<Following> {
    Ok(Following {
        id: row.get(0)?,
        follower: row.get(1)?,
        followed: row.get(2)?,
        server: row.get(3)?,
        by_birth: row.get(4)?,
        last: row.get(5)?,
        since: row.get(6)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::files::TestFolder;

    #[test]
    fn an_agent_follows_another_one_only_once() {
        let folder = TestFolder::new();
        let database = Arc::new(Database::open(&folder.0.join("paseo.db")).unwrap());
        let subscriptions = Subscriptions::new(database);
        let far = || subscriptions.add("a", "b", Some("s"), None, None, "0");
        let elsewhere = far().unwrap();
        assert_eq!(elsewhere.server.as_deref(), Some("s"));
        assert_eq!(far().unwrap(), elsewhere);
        let first = subscriptions
            .add("a", "b", None, Some(true), None, "1")
            .unwrap();
        assert_eq!((first.by_birth, first.last.as_deref()), (true, None));
        subscriptions.note(&first.id, "t", "2").unwrap();
        let again = subscriptions.add("a", "b", None, None, None, "3").unwrap();
        let last = Some("t".into());
        assert_eq!(again, Following { last, ..first });
        let other = subscriptions
            .add("c", "b", None, None, Some("u"), "2")
            .unwrap();
        assert_eq!((other.by_birth, other.last.as_deref()), (false, Some("u")));
        let all = [elsewhere.clone(), again.clone(), other.clone()];
        assert_eq!(subscriptions.all().unwrap(), all);

        subscriptions.remove(&again.id).unwrap();
        // The one on another computer is still there.
        assert_eq!(subscriptions.all().unwrap(), [elsewhere, other.clone()]);
        subscriptions.remove_follower("a").unwrap();
        assert_eq!(subscriptions.all().unwrap(), [other]);
    }
}
