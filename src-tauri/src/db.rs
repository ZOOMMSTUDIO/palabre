//! Ce que le serveur garde sur le disque : comptes, amis et messages.
use rusqlite::{Connection, OptionalExtension, Result, params};
use serde_json::{Value, json};
use std::path::Path;

pub struct Db(Connection);

const PAGE: i64 = 40;
/// Une connexion gardée s'oublie après 90 jours sans servir.
const SESSION: i64 = 90 * 24 * 3600 * 1000;

#[derive(Debug, PartialEq)]
pub enum Asked {
    Sent,
    Accepted,
    Already,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self> {
        let db = Connection::open(path)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "foreign_keys", true)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS settings (key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY, name TEXT NOT NULL, name_key TEXT NOT NULL UNIQUE, pass TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS sessions (
                token BLOB PRIMARY KEY, user INTEGER NOT NULL REFERENCES users(id));
             CREATE TABLE IF NOT EXISTS friends (
                asker INTEGER NOT NULL REFERENCES users(id), other INTEGER NOT NULL REFERENCES users(id),
                accepted INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (asker, other));
             CREATE TABLE IF NOT EXISTS messages (
                id INTEGER PRIMARY KEY AUTOINCREMENT, sender INTEGER NOT NULL REFERENCES users(id),
                receiver INTEGER NOT NULL REFERENCES users(id), text TEXT NOT NULL, at INTEGER NOT NULL,
                nonce TEXT NOT NULL, UNIQUE (sender, nonce));
             CREATE INDEX IF NOT EXISTS talk ON messages (min(sender, receiver), max(sender, receiver), id);
             CREATE TABLE IF NOT EXISTS reads (
                user INTEGER NOT NULL, friend INTEGER NOT NULL, last INTEGER NOT NULL, PRIMARY KEY (user, friend));",
        )?;
        // Les profils sont arrivés après : on complète les bases déjà créées, en une seule fois.
        if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 1 {
            db.execute_batch(
                "BEGIN;
                 ALTER TABLE users ADD COLUMN bio TEXT NOT NULL DEFAULT '';
                 ALTER TABLE users ADD COLUMN avatar TEXT;
                 ALTER TABLE users ADD COLUMN banner TEXT;
                 ALTER TABLE users ADD COLUMN created INTEGER NOT NULL DEFAULT 0;
                 CREATE TABLE images (id TEXT PRIMARY KEY, data BLOB NOT NULL);
                 PRAGMA user_version = 1;
                 COMMIT;",
            )?;
        }
        // Comptes bloqués et date des connexions gardées.
        if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 2 {
            db.execute_batch(
                "BEGIN;
                 ALTER TABLE users ADD COLUMN blocked INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE sessions ADD COLUMN used INTEGER NOT NULL DEFAULT 0;
                 UPDATE sessions SET used = CAST(strftime('%s', 'now') AS INTEGER) * 1000;
                 PRAGMA user_version = 2;
                 COMMIT;",
            )?;
        }
        Ok(Self(db))
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.0.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()
    }
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.0.execute("INSERT OR REPLACE INTO settings VALUES (?1, ?2)", [key, value])?;
        Ok(())
    }

    pub fn forget_setting(&self, key: &str) -> Result<()> {
        self.0.execute("DELETE FROM settings WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn count_users(&self) -> Result<i64> {
        self.0.query_row("SELECT count(*) FROM users", [], |r| r.get(0))
    }
    pub fn accounts(&self) -> Result<Value> {
        self.0
            .prepare_cached("SELECT id, name, blocked FROM users ORDER BY name_key")?
            .query_map([], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "blocked": r.get::<_, bool>(2)?,
                }))
            })?
            .collect::<Result<Vec<_>>>()
            .map(Value::from)
    }
    pub fn is_blocked(&self, user: i64) -> Result<bool> {
        self.0.query_row("SELECT blocked FROM users WHERE id = ?1", [user], |r| r.get(0))
    }
    pub fn block(&self, user: i64, blocked: bool) -> Result<()> {
        self.0.execute("UPDATE users SET blocked = ?2 WHERE id = ?1", params![user, blocked])?;
        if blocked {
            self.0.execute("DELETE FROM sessions WHERE user = ?1", [user])?;
        }
        Ok(())
    }

    /// Rend `None` si le pseudo est déjà pris.
    pub fn add_user(&self, name: &str, pass: &str, now: i64) -> Result<Option<i64>> {
        let added = self.0.execute(
            "INSERT OR IGNORE INTO users (name, name_key, pass, created) VALUES (?1, ?2, ?3, ?4)",
            params![name, name.to_lowercase(), pass, now],
        )?;
        Ok((added == 1).then(|| self.0.last_insert_rowid()))
    }
    pub fn user_by_name(&self, name: &str) -> Result<Option<(i64, String)>> {
        self.0
            .query_row("SELECT id, pass FROM users WHERE name_key = ?1", [name.to_lowercase()], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
    }

    /// Garde les 10 connexions les plus récentes de chaque compte.
    pub fn add_session(&self, token: &[u8; 32], user: i64, now: i64) -> Result<()> {
        self.0.execute(
            "INSERT INTO sessions (token, user, used) VALUES (?1, ?2, ?3)",
            params![token.as_slice(), user, now],
        )?;
        self.0.execute(
            "DELETE FROM sessions WHERE user = ?1 AND token NOT IN
                (SELECT token FROM sessions WHERE user = ?1 ORDER BY used DESC, rowid DESC LIMIT 10)",
            [user],
        )?;
        Ok(())
    }
    pub fn session(&self, token: &[u8; 32], now: i64) -> Result<Option<i64>> {
        self.0
            .query_row(
                "UPDATE sessions SET used = ?2 WHERE token = ?1 AND used > ?2 - ?3 RETURNING user",
                params![token.as_slice(), now, SESSION],
                |r| r.get(0),
            )
            .optional()
    }
    pub fn end_old_sessions(&self, now: i64) -> Result<()> {
        self.0.execute("DELETE FROM sessions WHERE used <= ?1 - ?2", [now, SESSION])?;
        Ok(())
    }
    pub fn end_session(&self, token: &[u8; 32]) -> Result<()> {
        self.0.execute("DELETE FROM sessions WHERE token = ?1", [token.as_slice()])?;
        Ok(())
    }

    pub fn ask_friend(&self, me: i64, other: i64) -> Result<Asked> {
        // L'autre avait déjà demandé : les deux sont d'accord.
        if self.accept_friend(me, other)? {
            return Ok(Asked::Accepted);
        }
        let known: bool = self.0.query_row(
            "SELECT EXISTS (SELECT 1 FROM friends WHERE (asker = ?1 AND other = ?2) OR (asker = ?2 AND other = ?1))",
            [me, other],
            |r| r.get(0),
        )?;
        if known {
            return Ok(Asked::Already);
        }
        self.0.execute("INSERT INTO friends (asker, other) VALUES (?1, ?2)", [me, other])?;
        Ok(Asked::Sent)
    }
    pub fn accept_friend(&self, me: i64, asker: i64) -> Result<bool> {
        let changed = self.0.execute(
            "UPDATE friends SET accepted = 1 WHERE asker = ?2 AND other = ?1 AND accepted = 0",
            [me, asker],
        )?;
        Ok(changed == 1)
    }
    /// Refuser, annuler ou retirer. Les messages déjà échangés sont gardés.
    pub fn remove_friend(&self, me: i64, other: i64) -> Result<bool> {
        let changed = self.0.execute(
            "DELETE FROM friends WHERE (asker = ?1 AND other = ?2) OR (asker = ?2 AND other = ?1)",
            [me, other],
        )?;
        Ok(changed == 1)
    }
    pub fn are_friends(&self, me: i64, other: i64) -> Result<bool> {
        self.0.query_row(
            "SELECT EXISTS (SELECT 1 FROM friends WHERE accepted = 1
                AND ((asker = ?1 AND other = ?2) OR (asker = ?2 AND other = ?1)))",
            [me, other],
            |r| r.get(0),
        )
    }
    pub fn friend_ids(&self, me: i64) -> Result<Vec<i64>> {
        self.0
            .prepare_cached(
                "SELECT CASE asker WHEN ?1 THEN other ELSE asker END FROM friends
                 WHERE accepted = 1 AND ?1 IN (asker, other)",
            )?
            .query_map([me], |r| r.get(0))?
            .collect()
    }

    /// Tout ce que l'appli doit afficher pour cette personne, sauf les messages eux-mêmes.
    pub fn state(&self, me: i64, online: impl Fn(i64) -> bool) -> Result<Value> {
        let myself = self.0.query_row(&format!("SELECT {PERSON} FROM users u WHERE u.id = ?1"), [me], person)?;
        let (mut friends, mut incoming, mut outgoing) = (vec![], vec![], vec![]);
        let mut query = self.0.prepare_cached(&format!(
            "SELECT {PERSON}, f.accepted, f.asker = ?1,
                (SELECT count(*) FROM (SELECT 1 FROM messages m WHERE m.sender = u.id AND m.receiver = ?1
                    AND min(m.sender, m.receiver) = min(?1, u.id) AND max(m.sender, m.receiver) = max(?1, u.id)
                    AND m.id > coalesce((SELECT last FROM reads WHERE user = ?1 AND friend = u.id), 0)
                    LIMIT 100)),
                (SELECT coalesce(max(m.id), 0) FROM messages m
                    WHERE min(m.sender, m.receiver) = min(?1, u.id) AND max(m.sender, m.receiver) = max(?1, u.id))
             FROM friends f JOIN users u ON u.id = CASE f.asker WHEN ?1 THEN f.other ELSE f.asker END
             WHERE ?1 IN (f.asker, f.other) ORDER BY 10 DESC, u.name_key",
        ))?;
        let mut rows = query.query([me])?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let mut someone = person(row)?;
            if row.get(6)? {
                someone["online"] = online(id).into();
                someone["unread"] = row.get::<_, i64>(8)?.into();
                friends.push(someone);
                continue;
            }
            // Pas encore amis : seulement de quoi reconnaître la personne.
            let someone = json!({ "id": id, "name": someone["name"], "avatar": someone["avatar"] });
            if row.get(7)? { outgoing.push(someone) } else { incoming.push(someone) }
        }
        Ok(json!({
            "me": myself,
            "friends": friends, "incoming": incoming, "outgoing": outgoing,
        }))
    }

    /// Pour chaque image : `None` n'y touche pas, `Some(None)` l'enlève.
    pub fn set_profile(&self, me: i64, bio: &str, avatar: Change, banner: Change) -> Result<()> {
        let all = self.0.unchecked_transaction()?;
        all.execute("UPDATE users SET bio = ?2 WHERE id = ?1", params![me, bio])?;
        for (column, change) in [("avatar", avatar), ("banner", banner)] {
            let Some(image) = change else { continue };
            if let Some((id, data)) = &image {
                all.execute("INSERT OR IGNORE INTO images VALUES (?1, ?2)", params![id, data])?;
            }
            all.execute(
                &format!("UPDATE users SET {column} = ?2 WHERE id = ?1"),
                params![me, image.map(|(id, _)| id)],
            )?;
        }
        all.execute(
            "DELETE FROM images WHERE NOT EXISTS (SELECT 1 FROM users WHERE images.id IN (avatar, banner))",
            [],
        )?;
        all.commit()
    }
    /// Seulement les images de `me`, de ses amis et de ses demandes en cours.
    pub fn image(&self, me: i64, id: &str) -> Result<Option<Vec<u8>>> {
        self.0
            .query_row(
                "SELECT data FROM images WHERE id = ?2 AND EXISTS (
                    SELECT 1 FROM users u WHERE ?2 IN (u.avatar, u.banner) AND (u.id = ?1 OR EXISTS (
                        SELECT 1 FROM friends WHERE (asker = ?1 AND other = u.id) OR (asker = u.id AND other = ?1))))",
                params![me, id],
                |r| r.get(0),
            )
            .optional()
    }

    /// Le `nonce` évite un doublon si l'appli renvoie un message après une coupure.
    /// Rend aussi `true` si le message est nouveau.
    pub fn add_message(&self, from: i64, to: i64, text: &str, at: i64, nonce: &str) -> Result<(Value, bool)> {
        let added = self.0.execute(
            "INSERT OR IGNORE INTO messages (sender, receiver, text, at, nonce) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![from, to, text, at, nonce],
        )?;
        let message = self.0.query_row(
            "SELECT id, sender, receiver, text, at FROM messages WHERE sender = ?1 AND nonce = ?2",
            params![from, nonce],
            message,
        )?;
        Ok((message, added == 1))
    }
    /// Les messages d'une discussion, du plus ancien au plus récent, par pages.
    pub fn history(&self, me: i64, friend: i64, before: i64) -> Result<Value> {
        let mut messages = self
            .0
            .prepare_cached(
                "SELECT id, sender, receiver, text, at FROM messages
                 WHERE min(sender, receiver) = min(?1, ?2) AND max(sender, receiver) = max(?1, ?2) AND id < ?3
                 ORDER BY id DESC LIMIT ?4",
            )?
            .query_map([me, friend, before, PAGE + 1], message)?
            .collect::<Result<Vec<_>>>()?;
        let more = messages.len() as i64 > PAGE;
        messages.truncate(PAGE as usize);
        messages.reverse();
        Ok(json!({ "messages": messages, "more": more }))
    }
    pub fn mark_read(&self, me: i64, friend: i64, last: i64) -> Result<()> {
        self.0.execute(
            "INSERT INTO reads VALUES (?1, ?2, ?3)
             ON CONFLICT (user, friend) DO UPDATE SET last = max(last, excluded.last)",
            [me, friend, last],
        )?;
        Ok(())
    }
}

/// Une nouvelle image et son nom, qui est l'empreinte de son contenu.
pub type Change = Option<Option<(String, Vec<u8>)>>;

const PERSON: &str = "u.id, u.name, u.bio, u.avatar, u.banner, u.created";
fn person(row: &rusqlite::Row) -> Result<Value> {
    Ok(json!({
        "id": row.get::<_, i64>(0)?, "name": row.get::<_, String>(1)?, "bio": row.get::<_, String>(2)?,
        "avatar": row.get::<_, Option<String>>(3)?, "banner": row.get::<_, Option<String>>(4)?,
        "since": row.get::<_, i64>(5)?,
    }))
}

fn message(row: &rusqlite::Row) -> Result<Value> {
    Ok(json!({
        "id": row.get::<_, i64>(0)?, "from": row.get::<_, i64>(1)?, "to": row.get::<_, i64>(2)?,
        "text": row.get::<_, String>(3)?, "at": row.get::<_, i64>(4)?,
    }))
}
