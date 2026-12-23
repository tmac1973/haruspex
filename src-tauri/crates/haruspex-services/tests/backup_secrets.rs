//! A backup and a restore on a computer whose keychain can't be reached.
//! Linux only: there an address that leads nowhere is enough to make sure
//! no real keychain is touched. One test, in a process of its own, since the
//! secret store's folder is the process's.
#![cfg(target_os = "linux")]

use haruspex_services::db::InstanceDb;
use haruspex_services::{backup, secrets};
use std::collections::BTreeMap;
use std::path::Path;

fn conversations(data: &Path) -> usize {
    let db = InstanceDb::open(&data.join(backup::DATABASE)).unwrap();
    db.user().list_conversations().unwrap().len()
}

fn add_conversation(data: &Path, id: &str) {
    let db = InstanceDb::open(&data.join(backup::DATABASE)).unwrap();
    db.user().create_conversation(id, id).unwrap();
}

#[test]
fn secrets_that_cant_be_read_or_saved_fail_a_backup_and_a_restore() {
    std::env::set_var("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent/bus");
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    secrets::init(data.to_path_buf());
    assert!(!secrets::keychain_available());
    add_conversation(data, "in the backup");
    let out = tempfile::tempdir().unwrap();
    let file = out.path().join("b.tar.gz");

    // One saved while there was a keychain: only its name is known here.
    std::fs::write(data.join("secret-keys.json"), r#"["apikey:chain"]"#).unwrap();
    let err = backup::backup(data, &file, false, Some("pw"))
        .err()
        .expect("the backup would lack a secret");
    assert!(err.contains("apikey:chain"), "{err}");
    assert!(!file.exists());
    // Without the secrets there is nothing to miss.
    backup::backup(data, &file, false, None).unwrap();

    // Entered again, it goes in.
    secrets::import_all(&BTreeMap::from([("apikey:chain".into(), "k".into())])).unwrap();
    let made = backup::backup(data, &file, false, Some("pw")).unwrap();
    assert_eq!(made.manifest.secrets, Some(1));

    // A restore that can't save the secrets puts the data back.
    add_conversation(data, "made since");
    let sealed = std::fs::read(data.join("secrets.bin")).unwrap();
    std::fs::write(data.join("secrets.bin"), "damaged, so nothing opens it").unwrap();
    let err = backup::restore(data, &file, Some("pw"))
        .err()
        .expect("the secrets can't be saved");
    assert!(err.ends_with("Nothing was changed."), "{err}");
    assert_eq!(conversations(data), 2);

    std::fs::write(data.join("secrets.bin"), sealed).unwrap();
    let restored = backup::restore(data, &file, Some("pw")).unwrap();
    assert_eq!(restored.secrets, Some(1));
    assert_eq!(conversations(data), 1);
}
