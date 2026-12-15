//! The audit log's writer: core says who asked and what for
//! (`haruspex_core::http_api::audit`); this adds the device's and user's
//! names as they are now, so a row still says who it was after the device
//! is revoked or the user removed, and stores it (`db::audit`).

use std::sync::Arc;

use haruspex_core::db::{AuditActor, NewAuditEntry};
use haruspex_core::http_api::{AuditEvent, AuditSink, Role};

use super::clients::Clients;
use super::users::Users;
use crate::db::InstanceDb;

pub struct OwnerAudit {
    db: InstanceDb,
    clients: Arc<Clients>,
    users: Option<Arc<Users>>,
}

impl OwnerAudit {
    pub fn new(db: InstanceDb, clients: Arc<Clients>, users: Option<Arc<Users>>) -> Self {
        Self { db, clients, users }
    }

    /// The row `event` makes.
    pub fn entry(&self, event: AuditEvent) -> NewAuditEntry {
        let actor = match &event.role {
            None => AuditActor::Anonymous,
            Some(Role::Guest { .. }) => AuditActor::Guest,
            Some(role) if role.device_id().is_some() => AuditActor::Device,
            Some(role) if role.user_id().is_some() => AuditActor::User,
            Some(_) => AuditActor::Trusted,
        };
        let mut e = NewAuditEntry::new(actor, event.action, event.outcome);
        e.at = chrono::Utc::now().timestamp_millis();
        e.peer = event.peer.map(|ip| ip.to_canonical().to_string());
        e.target = event.target;
        if let Some(role) = &event.role {
            if let Some(id) = role.device_id() {
                e.device_name = self
                    .clients
                    .list()
                    .into_iter()
                    .find(|c| c.id == id)
                    .map(|c| c.name);
                e.device_id = Some(id.to_string());
            }
            if let Some(id) = role.user_id() {
                e.user_name = self.users.as_ref().and_then(|u| u.get(id)).map(|u| u.name);
                e.user_id = Some(id.to_string());
            }
            if let Role::Guest { name, .. } = role {
                e.user_name = name.clone();
            }
        }
        e
    }
}

impl AuditSink for OwnerAudit {
    fn record(&self, event: AuditEvent) {
        let entry = self.entry(event);
        let db = self.db.clone();
        let write = move || {
            if let Err(e) = db.audit_add(&entry) {
                log::warn!("[audit] {e}");
            }
        };
        // A write takes the database's lock: off the async workers.
        match tokio::runtime::Handle::try_current() {
            Ok(rt) => drop(rt.spawn_blocking(write)),
            Err(_) => write(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use haruspex_core::db::{AuditOutcome, AuditQuery};
    use haruspex_core::http_api::OwnerScopes;
    use std::net::IpAddr;

    fn audit() -> (OwnerAudit, Arc<Clients>, Arc<Users>) {
        let db = InstanceDb::open_in_memory();
        let clients = Arc::new(Clients::in_memory());
        let users = Arc::new(Users::new(db.clone()));
        (
            OwnerAudit::new(db, clients.clone(), Some(users.clone())),
            clients,
            users,
        )
    }

    #[test]
    fn a_device_row_names_the_device_and_its_user() {
        let (audit, clients, users) = audit();
        let ann = users.add("ann", "a long password", true).unwrap();
        let (client, _token) = clients
            .create("laptop", &[super::super::clients::Scope::Read], None)
            .unwrap();
        let role =
            Role::owner_device(OwnerScopes::ALL, client.id.clone()).for_user(Some(ann.id.clone()));
        let ip: IpAddr = "::ffff:192.0.2.7".parse().unwrap();
        let e = audit.entry(
            AuditEvent::new(Some(&role), Some(ip), "secret_set", AuditOutcome::Ok)
                .with_target(Some("mcp.github".into())),
        );
        assert_eq!(e.actor, AuditActor::Device);
        assert_eq!(e.device_id.as_deref(), Some(client.id.as_str()));
        assert_eq!(e.device_name.as_deref(), Some("laptop"));
        assert_eq!(e.user_id.as_deref(), Some(ann.id.as_str()));
        assert_eq!(e.user_name.as_deref(), Some("ann"));
        // A v4-mapped address reads as the v4 one.
        assert_eq!(e.peer.as_deref(), Some("192.0.2.7"));
        assert_eq!(e.target.as_deref(), Some("mcp.github"));
    }

    #[test]
    fn who_is_named_by_how_they_came_in() {
        let (audit, _, users) = audit();
        let bob = users.add("bob", "a long password", false).unwrap();
        let user = Role::owner_all().for_user(Some(bob.id));
        let actor = |role: Option<&Role>| {
            audit
                .entry(AuditEvent::new(role, None, "x", AuditOutcome::Ok))
                .actor
        };
        assert_eq!(actor(Some(&user)), AuditActor::User);
        assert_eq!(actor(Some(&Role::owner_all())), AuditActor::Trusted);
        assert_eq!(actor(None), AuditActor::Anonymous);
        let guest = Role::Guest {
            conversation_id: "c".into(),
            allowed_tools: vec![],
            guest_id: None,
            name: Some("Sam".into()),
        };
        assert_eq!(actor(Some(&guest)), AuditActor::Guest);
    }

    #[test]
    fn a_row_is_written_without_a_runtime() {
        let (audit, _, _) = audit();
        audit.record(AuditEvent::new(
            None,
            None,
            "throttled",
            AuditOutcome::Refused,
        ));
        let rows = audit.db.audit_list(&AuditQuery::default()).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].action, "throttled");
    }
}
