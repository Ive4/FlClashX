use std::{collections::BTreeMap, io::Read};

use flclash_config_data::merge_snippet_backups;
use rusqlite::{Connection, MAIN_DB};
use serde_json::{Value, json};

const SCHEMA: &str = include_str!("../src/flutter_backup_schema.sql");

#[test]
fn merge_keeps_remote_only_data_and_local_rows_win_on_matching_ids() {
    let local = archive(
        23,
        "INSERT INTO profiles (id, type, label, url, extend_type, auto_update_duration_millis, auto_update,
            selected_map, unfold_set) VALUES (1, 'url', 'Local', 'https://example.invalid/new', 'standard', 0, 0, '{}', '[]')",
        json!({"version":1,"themeProps":{"themeMode":"dark"},"profileRouting":{"enabledProfileIds":[1]}}),
        &[],
    );
    let remote = archive(
        23,
        "INSERT INTO profiles (id, type, label, url, extend_type, auto_update_duration_millis, auto_update,
            selected_map, unfold_set) VALUES
            (1, 'url', 'Old', 'https://example.invalid/old', 'standard', 0, 0, '{}', '[]'),
            (2, 'file', 'Remote only', '', 'standard', 0, 0, '{}', '[]');
         INSERT INTO clash_providers (id, kind, label, url) VALUES (3, 'proxy', 'Remote provider', 'https://example.invalid/provider')",
        json!({
            "version":1,"themeProps":{"themeMode":"light","font":"Remote font"},
            "applicationRulesByPlatform":{"android":{"routing":{"applicationRoutes":[]}}}
        }),
        &[
            ("profiles/1.yaml", b"old cache"),
            ("profiles/2.yaml", b"payload from the remote archive"),
            ("providers/proxy/3.yaml", b"remote provider"),
        ],
    );
    let mut result = Vec::new();
    assert_eq!(
        merge_snippet_backups(local.as_slice(), remote.as_slice(), &mut result).unwrap(),
        2
    );

    flclash_config_data::LegacyArchive::read(result.as_slice()).unwrap();
    let entries = entries(&result);
    assert!(!entries.contains_key("profiles/1.yaml"));
    assert_eq!(
        entries["profiles/2.yaml"],
        b"payload from the remote archive"
    );
    assert_eq!(entries["providers/proxy/3.yaml"], b"remote provider");
    let config: Value = serde_json::from_slice(&entries["config.json"]).unwrap();
    assert_eq!(
        config["themeProps"],
        json!({"themeMode":"dark","font":"Remote font"})
    );
    assert!(config["applicationRulesByPlatform"]["android"].is_object());
    assert_eq!(config["profileRouting"]["enabledProfileIds"], json!([1]));

    let mut database = Connection::open_in_memory().unwrap();
    let bytes = &entries["database.sqlite"];
    database
        .deserialize_read_exact(MAIN_DB, bytes.as_slice(), bytes.len(), true)
        .unwrap();
    let label = |id| -> String {
        database
            .query_row("SELECT label FROM profiles WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(label(1), "Local");
    assert_eq!(label(2), "Remote only");
    assert_eq!(
        database
            .query_row(
                "SELECT count(*) FROM clash_providers WHERE id = 3",
                [],
                |row| row.get::<_, u32>(0)
            )
            .unwrap(),
        1,
    );
}

#[test]
fn merge_rejects_unrecognized_tables_without_producing_an_archive() {
    let local = archive(23, "", json!({"version":1}), &[]);
    let remote = archive(
        23,
        "CREATE TABLE additional_data (id INTEGER)",
        json!({"version":1}),
        &[],
    );
    let mut result = Vec::new();
    let error =
        merge_snippet_backups(local.as_slice(), remote.as_slice(), &mut result).unwrap_err();
    assert_eq!(error.field.as_deref(), Some("legacySchema"));
    assert!(result.is_empty());
}

fn archive(version: i64, rows: &str, config: Value, files: &[(&str, &[u8])]) -> Vec<u8> {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db.pragma_update(None, "user_version", version).unwrap();
    db.execute_batch(rows).unwrap();
    let database = db.serialize(MAIN_DB).unwrap();
    let config = serde_json::to_vec(&config).unwrap();
    let mut tar = tar::Builder::new(xz2::write::XzEncoder::new(Vec::new(), 1));
    for (name, bytes) in [("database.sqlite", &database[..]), ("config.json", &config)]
        .into_iter()
        .chain(files.iter().copied())
    {
        let mut header = tar::Header::new_ustar();
        header.set_mode(0o600);
        header.set_size(bytes.len() as u64);
        tar.append_data(&mut header, name, bytes).unwrap();
    }
    tar.into_inner().unwrap().finish().unwrap()
}

fn entries(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut tar = tar::Archive::new(xz2::read::XzDecoder::new(bytes));
    tar.entries()
        .unwrap()
        .map(|file| {
            let mut file = file.unwrap();
            let name = file.path().unwrap().to_str().unwrap().into();
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            (name, bytes)
        })
        .collect()
}
