use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::{Read, Write},
};

use flclash_contracts::model::AppError;
use rusqlite::{Connection, MAIN_DB, OptionalExtension, limits::Limit};
use serde_json::Value;
use url::Url;

use crate::{
    LegacyArchive,
    backup_export::{BackupTar, SCHEMA},
    legacy_archive::MAX_CONFIG,
    profiles::{db, storage_error},
    sources::invalid,
};

const DATABASE: &str = "database.sqlite";
const CONFIG: &str = "config.json";
const MAX_ROW_BYTES: i32 = 1024 * 1024;

pub fn merge_snippet_backups(
    local: impl Read,
    remote: impl Read,
    output: impl Write,
) -> Result<u32, AppError> {
    let local = LegacyArchive::read_for_merge(local)?;
    let remote = LegacyArchive::read_for_merge(remote)?;
    let mut config = read_config(&remote)?;
    overlay(&mut config, read_config(&local)?);
    let config = serde_json::to_vec(&config).map_err(|_| storage_error())?;
    if config.len() as u64 > MAX_CONFIG {
        return Err(invalid("backupSize"));
    }
    let database = db(Connection::open_in_memory())?;
    db(database.execute_batch(
        "PRAGMA trusted_schema = OFF; PRAGMA foreign_keys = OFF; PRAGMA temp_store = MEMORY;",
    ))?;
    db(database.set_limit(Limit::SQLITE_LIMIT_LENGTH, MAX_ROW_BYTES))?;
    db(database.execute_batch(SCHEMA))?;
    let tables = tables_at(&database, "main")?;
    let expected_schema = schema_version(&database, "main")?;
    for (schema, archive) in [("cloud", &remote), ("device", &local)] {
        let mut uri =
            Url::from_file_path(&archive.retained[DATABASE].path).map_err(|_| storage_error())?;
        uri.query_pairs_mut()
            .append_pair("mode", "ro")
            .append_pair("immutable", "1");
        db(database.execute(&format!("ATTACH DATABASE ?1 AS {schema}"), [uri.as_str()]))?;
        if schema_version(&database, schema)? != expected_schema
            || tables_at(&database, schema)? != tables
        {
            return Err(invalid("legacySchema"));
        }
        let triggers: bool = db(database.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM {schema}.sqlite_schema WHERE type = 'trigger')"),
            [],
            |row| row.get(0),
        ))?;
        if triggers {
            return Err(invalid("legacySchema"));
        }
        for table in &tables {
            let expected = columns(&database, "main", table)?;
            if columns(&database, schema, table)? != expected {
                return Err(invalid("legacySchema"));
            }
            let list = expected
                .keys()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ");
            db(database.execute(
                &format!("INSERT OR REPLACE INTO main.\"{table}\" ({list}) SELECT {list} FROM {schema}.\"{table}\""),
                [],
            ))?;
        }
    }
    let inconsistent = db(database
        .query_row("PRAGMA main.foreign_key_check", [], |_| Ok(()))
        .optional())?
    .is_some();
    if inconsistent {
        return Err(invalid("legacyDatabase"));
    }
    let count = db(database.query_row("SELECT count(*) FROM main.profiles", [], |row| row.get(0)))?;
    let authored = local_assets(&database)?;
    let snapshot = db(database.serialize(MAIN_DB))?;
    let mut tar = BackupTar::new(output);
    for (name, bytes) in [(CONFIG, config.as_slice()), (DATABASE, &snapshot[..])] {
        tar.entry(name, bytes.len() as u64, bytes)?;
    }
    for (key, file) in remote
        .retained
        .iter()
        .filter(|(key, _)| !local.retained.contains_key(*key) && !authored.contains(*key))
        .chain(local.retained.iter())
    {
        if key != CONFIG && key != DATABASE {
            let data = File::open(&file.path).map_err(|_| storage_error())?;
            tar.entry(&file.name, file.size, data)?;
        }
    }
    tar.finish()?;
    Ok(count)
}

fn schema_version(db_conn: &Connection, schema: &str) -> Result<i64, AppError> {
    db(
        db_conn.query_row(&format!("PRAGMA {schema}.user_version"), [], |row| {
            row.get(0)
        }),
    )
}

fn tables_at(db_conn: &Connection, schema: &str) -> Result<Vec<String>, AppError> {
    let mut statement = db(db_conn.prepare(
        "SELECT name, type FROM pragma_table_list WHERE \"schema\" = ?1
         AND substr(name, 1, 7) <> 'sqlite_' ORDER BY name",
    ))?;
    let mut rows = db(statement.query([schema]))?;
    let mut tables = Vec::new();
    while let Some(row) = db(rows.next())? {
        if db(row.get::<_, String>("type"))? != "table" {
            return Err(invalid("legacySchema"));
        }
        tables.push(db(row.get("name"))?);
    }
    Ok(tables)
}

fn columns(
    db_conn: &Connection,
    schema: &str,
    table: &str,
) -> Result<BTreeMap<String, (String, i64)>, AppError> {
    let mut statement = db(db_conn.prepare(&format!("PRAGMA {schema}.table_xinfo('{table}')")))?;
    let mut rows = db(statement.query([]))?;
    let mut columns = BTreeMap::new();
    while let Some(row) = db(rows.next())? {
        if db(row.get::<_, i64>("hidden"))? != 0 {
            return Err(invalid("legacySchema"));
        }
        columns.insert(
            db(row.get("name"))?,
            (db(row.get("type"))?, db(row.get("pk"))?),
        );
    }
    Ok(columns)
}

fn local_assets(database: &Connection) -> Result<HashSet<String>, AppError> {
    let mut files = HashSet::new();
    for (table, extension) in [("profiles", "yaml"), ("scripts", "js")] {
        let mut statement = db(database.prepare(&format!("SELECT id FROM device.{table}")))?;
        let mut rows = db(statement.query([]))?;
        while let Some(row) = db(rows.next())? {
            let id: i64 = db(row.get(0))?;
            files.insert(format!("{table}/{id}.{extension}"));
        }
    }
    Ok(files)
}

fn read_config(archive: &LegacyArchive) -> Result<Value, AppError> {
    let bytes = fs::read(&archive.retained[CONFIG].path).map_err(|_| storage_error())?;
    let config: Value = serde_json::from_slice(&bytes).map_err(|_| invalid("legacyArchive"))?;
    if config["version"] != 1 {
        return Err(invalid("legacyBackupVersion"));
    }
    Ok(config)
}

fn overlay(destination: &mut Value, source: Value) {
    match (destination, source) {
        (Value::Object(destination), Value::Object(source)) => {
            for (key, value) in source {
                overlay(destination.entry(key).or_insert(Value::Null), value);
            }
        }
        (destination, source) => *destination = source,
    }
}
