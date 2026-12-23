//! Signing in to a server with a name and a password (core's `db::users`
//! keeps the users).
//!
//! A password is kept as an argon2id hash. A sign-in gives the browser a
//! token in its cookie, kept as a SHA-256 hash; it lasts [`LOGIN_LIFETIME`]
//! from its last use, and a new password or removing the user ends it.

use std::sync::OnceLock;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use haruspex_core::access;
use sha2::{Digest, Sha256};

use crate::db::{InstanceDb, User};
use crate::hash_util::{hex, random_hex};
use crate::time_util::now_secs;

/// A signed-in browser's token starts with this; a device's starts with
/// `hsx_` (`clients.rs`).
pub const LOGIN_PREFIX: &str = haruspex_core::http_api::auth::LOGIN_TOKEN_PREFIX;
/// How long a sign-in lasts after it was last used: 30 days.
pub const LOGIN_LIFETIME: i64 = haruspex_core::http_api::LOGIN_LIFETIME_SECS;
/// How often a sign-in in use is extended. More often would write to the
/// database on every request.
const REFRESH_AFTER: i64 = 3_600;
/// The shortest password a user may have.
pub const MIN_PASSWORD_CHARS: usize = 8;

/// A password as it is kept: argon2id with its own salt and parameters.
pub fn hash_password(password: &str) -> Result<String, String> {
    let bytes = random_bytes(16)?;
    let salt = SaltString::encode_b64(&bytes).map_err(|e| e.to_string())?;
    Argon2::default()
        .hash_password(password.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("Hashing the password failed: {e}"))
}

/// Whether `password` is the one `hash` was made from.
pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|parsed| {
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
}

/// Refuse a password too short to keep anyone out.
pub fn check_password(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Err(format!(
            "A password needs at least {MIN_PASSWORD_CHARS} characters"
        ));
    }
    Ok(())
}

fn random_bytes(n: usize) -> Result<Vec<u8>, String> {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut buf = vec![0u8; n];
    SystemRandom::new()
        .fill(&mut buf)
        .map_err(|_| "the system random number generator failed".to_string())?;
    Ok(buf)
}

fn token_hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// A hash to check a password against when the name is nobody's, so a
/// wrong name takes as long as a wrong password.
fn decoy_hash() -> &'static str {
    static DECOY: OnceLock<String> = OnceLock::new();
    DECOY.get_or_init(|| hash_password("not anyone's password").unwrap_or_default())
}

/// A server's users, over its database.
#[derive(Clone)]
pub struct Users {
    db: InstanceDb,
}

impl Users {
    pub fn new(db: InstanceDb) -> Self {
        Users { db }
    }

    /// Whether the server has users, which makes it multi-user.
    pub fn any(&self) -> bool {
        self.db.has_users().unwrap_or(false)
    }

    pub fn list(&self) -> Result<Vec<User>, String> {
        self.db.list_users()
    }

    pub fn get(&self, id: &str) -> Option<User> {
        self.db.get_user(id).ok().flatten()
    }

    /// The oldest admin: who owns a device paired before there were users.
    pub fn first_admin(&self) -> Option<User> {
        self.db.list_users().ok()?.into_iter().find(|u| u.admin)
    }

    /// Add a user. The first one is always an admin: somebody has to be.
    pub fn add(&self, name: &str, password: &str, admin: bool) -> Result<User, String> {
        check_password(password)?;
        let admin = admin || !self.any();
        let user = self
            .db
            .create_user(name, &hash_password(password)?, admin, now_secs())?;
        // The first user ends what a trusted computer may do.
        access::changed();
        Ok(user)
    }

    /// Give a user a new password, signing out every browser they had.
    pub fn set_password(&self, id: &str, password: &str) -> Result<(), String> {
        check_password(password)?;
        self.db
            .set_user_password(id, &hash_password(password)?, now_secs())?;
        access::changed();
        Ok(())
    }

    /// Make a user an admin or not. Refused when it would leave no admin.
    pub fn set_admin(&self, id: &str, admin: bool) -> Result<User, String> {
        let patch = haruspex_core::db::UserPatch {
            admin: Some(admin),
            ..Default::default()
        };
        let user = self.db.update_user(id, &patch)?;
        access::changed();
        Ok(user)
    }

    /// Remove a user, signing out their browsers. Refused for the last
    /// admin. Their devices are the caller's to revoke.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        if !self.db.delete_user(id)? {
            return Err("No such user".into());
        }
        access::changed();
        Ok(())
    }

    /// A user by name, ignoring case.
    pub fn by_name(&self, name: &str) -> Option<User> {
        self.db.user_for_login(name).ok().flatten().map(|(u, _)| u)
    }

    /// Check a name and password. On a match, the token for the browser's
    /// cookie and who signed in.
    pub fn sign_in(&self, name: &str, password: &str) -> Option<(String, User)> {
        let found = self.db.user_for_login(name).ok().flatten();
        let hash = found
            .as_ref()
            .map_or(decoy_hash(), |(_, hash)| hash.as_str());
        let matches = verify_password(password, hash);
        let (user, _) = found.filter(|_| matches)?;
        let token = format!("{LOGIN_PREFIX}{}", random_hex(32).ok()?);
        let now = now_secs();
        self.db
            .create_user_login(&token_hash(&token), &user.id, now, now + LOGIN_LIFETIME)
            .ok()?;
        Some((token, user))
    }

    /// Who a signed-in browser's token belongs to, while it lasts. Counts as
    /// a use of it, which extends it.
    pub fn signed_in(&self, token: &str) -> Option<User> {
        self.token_user(token, REFRESH_AFTER)
    }

    /// [`Self::signed_in`] without extending the sign-in: for a stream that
    /// stays open, which nobody may be looking at.
    pub fn still_signed_in(&self, token: &str) -> Option<User> {
        self.token_user(token, i64::MAX)
    }

    fn token_user(&self, token: &str, refresh_after: i64) -> Option<User> {
        if !token.starts_with(LOGIN_PREFIX) {
            return None;
        }
        self.db
            .user_for_login_token(
                &token_hash(token),
                now_secs(),
                LOGIN_LIFETIME,
                refresh_after,
            )
            .ok()
            .flatten()
    }

    /// Sign one browser out.
    pub fn sign_out(&self, token: &str) {
        if token.starts_with(LOGIN_PREFIX) {
            let _ = self.db.delete_user_login(&token_hash(token));
            access::changed();
        }
    }
}

/// What a signed-in user may do: what a device with every permission may,
/// but Settings only as an admin. Until settings are split into the
/// instance's and each user's, a change there would be everyone's.
pub fn user_scopes(user: &User, administers: bool) -> haruspex_core::http_api::OwnerScopes {
    haruspex_core::http_api::OwnerScopes {
        read: true,
        drive: true,
        approve: true,
        settings: user.admin,
        admin: user.admin && administers,
    }
}

/// A device's permissions on a server with users: its own, without
/// Settings unless the user it belongs to is an admin. `None` when it
/// belongs to nobody, or to a user who is gone.
pub fn device_scopes(
    device: &[super::clients::Scope],
    user: Option<&User>,
) -> Option<Vec<super::clients::Scope>> {
    let user = user?;
    Some(
        device
            .iter()
            .copied()
            .filter(|s| user.admin || *s != super::clients::Scope::Settings)
            .collect(),
    )
}

/// The role a signed-in user's browser has.
pub fn user_role(user: &User, administers: bool) -> haruspex_core::http_api::Role {
    haruspex_core::http_api::Role::owner_with_scopes(user_scopes(user, administers))
        .for_user(Some(user.id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn users() -> Users {
        Users::new(InstanceDb::open_in_memory())
    }

    #[test]
    fn a_password_hash_checks_only_its_password() {
        let hash = hash_password("correct horse").unwrap();
        assert!(hash.starts_with("$argon2id$"));
        assert!(verify_password("correct horse", &hash));
        assert!(!verify_password("correct horsE", &hash));
        assert!(!verify_password("correct horse", "not a hash"));
        assert_ne!(hash, hash_password("correct horse").unwrap(), "salted");
    }

    #[test]
    fn the_first_user_is_an_admin_and_passwords_have_a_floor() {
        let u = users();
        assert!(!u.any());
        assert!(u.add("ann", "short", true).is_err());
        let ann = u.add("ann", "long enough", false).unwrap();
        assert!(ann.admin, "the first user administers the server");
        let bob = u.add("bob", "long enough", false).unwrap();
        assert!(!bob.admin);
        assert_eq!(u.first_admin().unwrap().id, ann.id);
    }

    #[test]
    fn signing_in_gives_a_token_until_sign_out_or_a_new_password() {
        let u = users();
        let ann = u.add("Ann", "long enough", true).unwrap();
        assert!(u.sign_in("ann", "wrong password").is_none());
        assert!(u.sign_in("nobody", "long enough").is_none());

        let (token, who) = u.sign_in("ANN", "long enough").unwrap();
        assert!(token.starts_with(LOGIN_PREFIX));
        assert_eq!(who.id, ann.id);
        assert_eq!(u.signed_in(&token).unwrap().id, ann.id);
        assert!(u.signed_in("hsx_not_a_sign_in").is_none());
        u.sign_out(&token);
        assert!(u.signed_in(&token).is_none());

        let (token, _) = u.sign_in("ann", "long enough").unwrap();
        u.set_password(&ann.id, "another one").unwrap();
        assert!(u.signed_in(&token).is_none());
        assert!(u.sign_in("ann", "long enough").is_none());
        assert!(u.sign_in("ann", "another one").is_some());
    }

    #[test]
    fn an_open_stream_does_not_keep_a_sign_in_going() {
        let u = users();
        let ann = u.add("ann", "long enough", true).unwrap();
        let ends = now_secs() + 60;
        // Last used long ago, and about to run out.
        u.db.create_user_login(&token_hash("hsu_t"), &ann.id, 0, ends)
            .unwrap();
        let expires_after = |at| {
            u.db.user_for_login_token(&token_hash("hsu_t"), at, 0, i64::MAX)
                .unwrap()
                .is_none()
        };
        assert_eq!(u.still_signed_in("hsu_t").unwrap().id, ann.id);
        assert!(expires_after(ends));
        // A request does.
        assert!(u.signed_in("hsu_t").is_some());
        assert!(!expires_after(ends));
    }

    #[test]
    fn only_an_admin_changes_settings() {
        use super::super::clients::Scope;
        let u = users();
        let ann = u.add("ann", "long enough", true).unwrap();
        let bob = u.add("bob", "long enough", false).unwrap();
        assert!(user_scopes(&ann, true).admin);
        assert!(!user_scopes(&ann, false).admin, "the desktop has no admin");
        let b = user_scopes(&bob, true);
        assert!(b.drive && b.approve && !b.settings && !b.admin);
        assert_eq!(user_role(&bob, true).user_id(), Some(bob.id.as_str()));

        let all = Scope::ALL.to_vec();
        assert_eq!(device_scopes(&all, Some(&ann)).unwrap(), all);
        assert!(!device_scopes(&all, Some(&bob))
            .unwrap()
            .contains(&Scope::Settings));
        assert!(device_scopes(&all, None).is_none());
    }
}
