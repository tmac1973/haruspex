use std::collections::HashMap;

use haruspex_core::db::InstanceDb;
use haruspex_core::settings::{
    get_section_value, load_all_frontend, load_owner_tls_bytes, load_typed, migrate_legacy_files,
    put_section_value, reset_frontend_defaults, BackgroundPrefs, CreatedFilesRecord,
    InstanceIdentityRecord, SettingsSection, CURRENT_SCHEMA_VERSION,
};
use serde_json::json;

#[test]
fn fresh_install_records_schema_version_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let db = InstanceDb::open_in_memory();

    let first = migrate_legacy_files(dir.path(), &db).unwrap();
    assert!(!first.already_migrated);
    assert!(first.backups_created.is_empty());
    assert_eq!(first.migrated_sections, vec!["ui"]);

    let second = migrate_legacy_files(dir.path(), &db).unwrap();
    assert!(second.already_migrated);
    assert!(second.migrated_sections.is_empty());
    assert!(second.backups_created.is_empty());
}

#[test]
fn migrates_full_v02_webview_store_and_all_five_legacy_files_with_backups() {
    let dir = tempfile::tempdir().unwrap();
    let db = InstanceDb::open_in_memory();

    // Realistic anonymized 0.2.x webview-store.json spanning all 8 frontend sections
    // including OS keyring API key references.
    let legacy_settings = json!({
        "theme": "dark",
        "accentColor": "amber",
        "leanMode": true,
        "contextSize": 65536,
        "kvCacheQuant": "q8_0",
        "reasoningEffort": "medium",
        "activeLocalModelFilename": "Qwen3.5-27B-Q4_K_M.gguf",
        "apiKeys": [
            { "id": "key-openrouter-1", "name": "OpenRouter" },
            { "id": "key-brave-2", "name": "Brave Search" }
        ],
        "searchProvider": "brave",
        "ttsVoice": "af_sky",
        "videoEditingEnabled": true,
        "cameras": [{ "id": "cam-1", "name": "Front Porch" }],
        "ownerApiEnabled": true,
        "ownerApiPort": 8769,
        "codeAutoApprove": false,
        "codeMaxIterations": 45,
        "shellFullAccessDefault": true
    });
    let webview_store = json!({
        "version": 1,
        "items": {
            "haruspex-settings": legacy_settings.to_string(),
            "haruspex-active-tab": "code"
        }
    });
    std::fs::write(
        dir.path().join("webview-store.json"),
        serde_json::to_string_pretty(&webview_store).unwrap(),
    )
    .unwrap();

    // 5 standalone legacy Rust files
    std::fs::write(dir.path().join("background.json"), r#"{"tray":true}"#).unwrap();
    std::fs::write(
        dir.path().join("owner-clients.json"),
        r#"{"clients":[{"id":"dev-1","name":"Phone","tokenHash":"abc","scopes":["read"]}]}"#,
    )
    .unwrap();
    let tls_bytes = b"{\"cert_pem\":\"CERT\",\"key_pem\":\"KEY\",\"names\":[\"host.local\"],\"not_after\":9999999999,\"fingerprint\":\"AA:BB\"}";
    std::fs::write(dir.path().join("owner-tls.json"), tls_bytes).unwrap();
    let inst_uuid = "11111111-2222-4333-8444-555555555555";
    std::fs::write(dir.path().join("instance-id"), format!("{inst_uuid}\n")).unwrap();
    let mut created_map: HashMap<String, HashMap<String, String>> = HashMap::new();
    created_map.insert(
        "chat:c1".into(),
        HashMap::from([("/tmp/a.txt".into(), "deadbeef".into())]),
    );
    std::fs::write(
        dir.path().join("created_files.json"),
        serde_json::to_string(&created_map).unwrap(),
    )
    .unwrap();

    let report = migrate_legacy_files(dir.path(), &db).unwrap();
    assert!(!report.already_migrated);
    assert_eq!(report.backups_created.len(), 6);
    for bak in &report.backups_created {
        assert!(bak.is_file(), "backup missing: {}", bak.display());
        assert!(bak
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(".pre-v03."));
    }

    // Verify all 8 frontend sections migrated with 100% parity + OS keyring IDs intact
    let snap = load_all_frontend(&db).unwrap();
    assert_eq!(snap.schema_version, CURRENT_SCHEMA_VERSION);
    assert_eq!(snap.sections["ui"]["theme"], "dark");
    assert_eq!(snap.sections["ui"]["accentColor"], "amber");
    assert_eq!(snap.sections["inference"]["contextSize"], 65536);
    assert_eq!(snap.sections["inference"]["kvCacheQuant"], "q8_0");
    assert_eq!(
        snap.sections["integrations"]["apiKeys"][0]["id"],
        "key-openrouter-1"
    );
    assert_eq!(
        snap.sections["integrations"]["apiKeys"][1]["id"],
        "key-brave-2"
    );
    assert_eq!(snap.sections["media"]["ttsVoice"], "af_sky");
    assert_eq!(snap.sections["cameras"]["cameras"][0]["id"], "cam-1");
    assert_eq!(snap.sections["remote"]["ownerApiPort"], 8769);
    assert_eq!(snap.sections["code"]["codeMaxIterations"], 45);
    assert_eq!(snap.sections["shell"]["shellFullAccessDefault"], true);

    // Verify all 5 operational Rust sections migrated
    let bg: BackgroundPrefs = load_typed(&db, SettingsSection::Background).unwrap();
    assert!(bg.tray);
    let clients = get_section_value(&db, SettingsSection::OwnerClients)
        .unwrap()
        .unwrap();
    assert_eq!(clients["clients"][0]["id"], "dev-1");
    assert_eq!(load_owner_tls_bytes(&db).unwrap(), tls_bytes);
    let id: InstanceIdentityRecord = load_typed(&db, SettingsSection::InstanceIdentity).unwrap();
    assert_eq!(id.id, inst_uuid);
    let created: CreatedFilesRecord = load_typed(&db, SettingsSection::CreatedFiles).unwrap();
    assert_eq!(created.scopes["chat:c1"]["/tmp/a.txt"], "deadbeef");

    // Second boot is a clean no-op
    let second = migrate_legacy_files(dir.path(), &db).unwrap();
    assert!(second.already_migrated);
    assert!(second.backups_created.is_empty());

    // Resetting frontend defaults clears frontend sections but preserves Rust operational sections
    reset_frontend_defaults(&db).unwrap();
    let after_reset = load_all_frontend(&db).unwrap();
    assert_eq!(after_reset.sections.get("inference"), None);
    let id_after: InstanceIdentityRecord =
        load_typed(&db, SettingsSection::InstanceIdentity).unwrap();
    assert_eq!(id_after.id, inst_uuid);
    let bg_after: BackgroundPrefs = load_typed(&db, SettingsSection::Background).unwrap();
    assert!(bg_after.tray);
}

#[test]
fn corrupt_legacy_files_fall_back_gracefully_without_failing_boot() {
    let dir = tempfile::tempdir().unwrap();
    let db = InstanceDb::open_in_memory();

    std::fs::write(dir.path().join("webview-store.json"), "{not valid json").unwrap();
    std::fs::write(dir.path().join("background.json"), "corrupt").unwrap();
    std::fs::write(dir.path().join("instance-id"), "not-a-uuid").unwrap();
    std::fs::write(dir.path().join("created_files.json"), "[]").unwrap();

    let report = migrate_legacy_files(dir.path(), &db).unwrap();
    assert!(!report.already_migrated);
    assert_eq!(report.backups_created.len(), 4);

    // Subsequent per-section writes work cleanly
    put_section_value(&db, SettingsSection::Ui, &json!({ "theme": "light" })).unwrap();
    let snap = load_all_frontend(&db).unwrap();
    assert_eq!(snap.sections["ui"]["theme"], "light");
}
