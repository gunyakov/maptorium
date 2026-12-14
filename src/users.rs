//! Users of the server and their login sessions. Each user has an own POI set.
//!
//! Passwords are kept as Argon2id hashes; a session token is shown to the
//! browser once, as a cookie, and kept only as its SHA-256.
//!
//! Hashing is slow on purpose: call `setup`, `add`, `login` and
//! `change_password` off the async runtime (spawn_blocking).

use crate::app_database::{AppDatabase, unix_now};
use crate::db::queries::{
    COUNT_USERS, DELETE_SESSION, DELETE_USER, DELETE_USER_POI, DELETE_USER_SESSIONS,
    INSERT_FIRST_USER, INSERT_SESSION, INSERT_USER, SELECT_ALL_USERS, SELECT_SESSION_USER,
    SELECT_USER_BY_ID, SELECT_USER_BY_NAME, UPDATE_USER_PASSWORD,
};
use argon2::Argon2;
use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use rusqlite::{OptionalExtension, Row, params};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;

const NAME_MAX: usize = 64;
const PASSWORD_MIN: usize = 4;
const PASSWORD_MAX: usize = 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct User {
    #[serde(rename = "ID")]
    pub id: i64,
    pub name: String,
    pub admin: bool,
}

/// A user name as typed, trimmed: 1..=64 characters, no control characters.
#[derive(Debug, Clone, PartialEq)]
pub struct UserName(String);

impl UserName {
    pub fn parse(text: &str) -> Option<Self> {
        let name = text.trim();
        let fits = (1..=NAME_MAX).contains(&name.chars().count());
        (fits && !name.chars().any(char::is_control)).then(|| Self(name.into()))
    }
}

/// A password of 4..=1024 characters, taken as typed.
pub struct Password(String);

impl Password {
    pub fn parse(text: &str) -> Option<Self> {
        (PASSWORD_MIN..=PASSWORD_MAX)
            .contains(&text.chars().count())
            .then(|| Self(text.into()))
    }
}

#[derive(Debug, PartialEq)]
pub enum UserError {
    NameTaken,
    Failed(String),
}

impl From<rusqlite::Error> for UserError {
    fn from(e: rusqlite::Error) -> Self {
        match e {
            rusqlite::Error::SqliteFailure(f, _)
                if f.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                Self::NameTaken
            }
            e => Self::Failed(e.to_string()),
        }
    }
}

pub struct UsersHandler {
    db: Arc<AppDatabase>,
}

impl UsersHandler {
    pub fn new(db: Arc<AppDatabase>) -> Self {
        Self { db }
    }

    /// `true` until the first user is made.
    pub fn needs_setup(&self) -> Result<bool, String> {
        let count: i64 = self
            .db
            .lock()
            .query_row(COUNT_USERS, [], |row| row.get(0))
            .map_err(|e| e.to_string())?;
        Ok(count == 0)
    }

    /// Makes the first user, an admin. `None` when users already exist.
    pub fn setup(&self, name: &UserName, password: &Password) -> Result<Option<User>, UserError> {
        let hash = hash(password)?;
        let db = self.db.lock();
        let made = db.execute(INSERT_FIRST_USER, params![name.0, hash, unix_now()])?;
        if made == 0 {
            return Ok(None);
        }
        Ok(Some(User {
            id: db.last_insert_rowid(),
            name: name.0.clone(),
            admin: true,
        }))
    }

    pub fn add(
        &self,
        name: &UserName,
        password: &Password,
        admin: bool,
    ) -> Result<User, UserError> {
        let hash = hash(password)?;
        let db = self.db.lock();
        db.execute(INSERT_USER, params![name.0, hash, admin, unix_now()])?;
        Ok(User {
            id: db.last_insert_rowid(),
            name: name.0.clone(),
            admin,
        })
    }

    /// The user when the name and password match.
    pub fn login(&self, name: &str, password: &str) -> Result<Option<User>, String> {
        let found = self.find(SELECT_USER_BY_NAME, name.trim())?;
        Ok(found
            .filter(|(_, stored)| verify(password, stored))
            .map(|(user, _)| user))
    }

    /// Sets a new password after checking the current one; `false` when it does not match.
    pub fn change_password(
        &self,
        id: i64,
        current: &str,
        next: &Password,
    ) -> Result<bool, UserError> {
        let found = self
            .find(SELECT_USER_BY_ID, id)
            .map_err(UserError::Failed)?;
        if !found.is_some_and(|(_, stored)| verify(current, &stored)) {
            return Ok(false);
        }
        let hash = hash(next)?;
        self.db
            .lock()
            .execute(UPDATE_USER_PASSWORD, params![hash, id])?;
        Ok(true)
    }

    pub fn list(&self) -> Result<Vec<User>, String> {
        let db = self.db.lock();
        let mut query = db.prepare(SELECT_ALL_USERS).map_err(|e| e.to_string())?;
        let users = query.query_map([], user_of).map_err(|e| e.to_string())?;
        users.collect::<Result<_, _>>().map_err(|e| e.to_string())
    }

    /// Removes the user with their sessions and POI; `false` when there was none.
    pub fn delete(&self, id: i64) -> Result<bool, String> {
        let mut db = self.db.lock();
        let tx = db.transaction().map_err(|e| e.to_string())?;
        let removed = tx.execute(DELETE_USER, [id]).map_err(|e| e.to_string())?;
        tx.execute(DELETE_USER_SESSIONS, [id])
            .map_err(|e| e.to_string())?;
        for delete in DELETE_USER_POI {
            tx.execute(delete, [id]).map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(removed > 0)
    }

    /// Starts a session; the returned token goes to the browser.
    pub fn open_session(&self, user_id: i64) -> Result<String, String> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        let token = hex(&bytes);
        self.db
            .lock()
            .execute(
                INSERT_SESSION,
                params![token_key(&token), user_id, unix_now()],
            )
            .map_err(|e| e.to_string())?;
        Ok(token)
    }

    pub fn session_user(&self, token: &str) -> Option<User> {
        self.db
            .lock()
            .query_row(SELECT_SESSION_USER, [token_key(token)], user_of)
            .optional()
            .unwrap_or_else(|e| {
                log::warn!("session lookup: {e}");
                None
            })
    }

    pub fn close_session(&self, token: &str) {
        if let Err(e) = self.db.lock().execute(DELETE_SESSION, [token_key(token)]) {
            log::warn!("logout: {e}");
        }
    }

    fn find(
        &self,
        query: &str,
        key: impl rusqlite::ToSql,
    ) -> Result<Option<(User, String)>, String> {
        self.db
            .lock()
            .query_row(query, [key], |row| Ok((user_of(row)?, row.get(3)?)))
            .optional()
            .map_err(|e| e.to_string())
    }
}

fn user_of(row: &Row) -> rusqlite::Result<User> {
    Ok(User {
        id: row.get(0)?,
        name: row.get(1)?,
        admin: row.get(2)?,
    })
}

fn hash(password: &Password) -> Result<String, UserError> {
    Argon2::default()
        .hash_password(password.0.as_bytes())
        .map(|hash| hash.to_string())
        .map_err(|e| UserError::Failed(e.to_string()))
}

fn verify(password: &str, stored: &str) -> bool {
    PasswordHash::new(stored).is_ok_and(|hash| {
        Argon2::default()
            .verify_password(password.as_bytes(), &hash)
            .is_ok()
    })
}

/// What the database keeps of a session token.
fn token_key(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users() -> UsersHandler {
        UsersHandler::new(Arc::new(AppDatabase::in_memory()))
    }

    fn name(text: &str) -> UserName {
        UserName::parse(text).unwrap()
    }

    fn password(text: &str) -> Password {
        Password::parse(text).unwrap()
    }

    #[test]
    fn names_and_passwords_are_checked_where_they_come_in() {
        assert_eq!(UserName::parse("  oleg "), Some(UserName("oleg".into())));
        assert!(UserName::parse("   ").is_none());
        assert!(UserName::parse("a\nb").is_none());
        assert!(UserName::parse(&"x".repeat(65)).is_none());
        assert!(Password::parse("abc").is_none());
        assert!(Password::parse("abcd").is_some());
    }

    #[test]
    fn only_the_first_setup_makes_an_admin() {
        let users = users();
        assert!(users.needs_setup().unwrap());
        let admin = users
            .setup(&name("oleg"), &password("secret"))
            .unwrap()
            .unwrap();
        assert!(admin.admin);
        assert!(!users.needs_setup().unwrap());
        assert_eq!(
            users.setup(&name("eve"), &password("secret")).unwrap(),
            None
        );
    }

    #[test]
    fn login_checks_the_password_and_names_ignore_case() {
        let users = users();
        let anna = users.add(&name("Anna"), &password("pass1"), false).unwrap();
        assert_eq!(users.login(" anna ", "pass1").unwrap(), Some(anna));
        assert_eq!(users.login("anna", "wrong").unwrap(), None);
        assert_eq!(users.login("nobody", "pass1").unwrap(), None);
        assert_eq!(
            users.add(&name("ANNA"), &password("pass2"), false),
            Err(UserError::NameTaken)
        );
    }

    #[test]
    fn sessions_follow_the_user() {
        let users = users();
        let anna = users.add(&name("anna"), &password("pass1"), false).unwrap();
        let token = users.open_session(anna.id).unwrap();
        assert_eq!(token.len(), 64);
        assert_eq!(users.session_user(&token), Some(anna.clone()));
        assert_eq!(users.session_user("forged"), None);
        users.close_session(&token);
        assert_eq!(users.session_user(&token), None);

        let token = users.open_session(anna.id).unwrap();
        assert!(users.delete(anna.id).unwrap());
        assert_eq!(users.session_user(&token), None);
        assert!(!users.delete(anna.id).unwrap());
    }

    #[test]
    fn password_changes_only_with_the_current_one() {
        let users = users();
        let anna = users.add(&name("anna"), &password("pass1"), false).unwrap();
        assert!(
            !users
                .change_password(anna.id, "wrong", &password("pass2"))
                .unwrap()
        );
        assert!(
            users
                .change_password(anna.id, "pass1", &password("pass2"))
                .unwrap()
        );
        assert!(users.login("anna", "pass2").unwrap().is_some());
        assert_eq!(users.list().unwrap(), [anna]);
    }
}
