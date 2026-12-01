use std::collections::{HashMap, HashSet};

use flclash_contracts::model::AppError;
use rusqlite::Transaction;

use crate::{
    profiles::{all_rows, db},
    sources::{MAX_PROFILE_BYTES, invalid},
};

fn columns(tx: &Transaction<'_>, table: &str) -> Result<Vec<String>, AppError> {
    let tables = all_rows(tx, &format!("PRAGMA main.table_list('{table}')"), [], |r| {
        Ok(r.get::<_, String>(0)? == "main" && r.get::<_, String>(2)? == "table")
    })?;
    if tables != [true] {
        return Ok(Vec::new());
    }
    all_rows(
        tx,
        &format!("PRAGMA main.table_xinfo('{table}')"),
        [],
        |r| {
            if r.get::<_, i64>(6)? == 0 {
                r.get(1)
            } else {
                Ok(String::new())
            }
        },
    )
}

const PROFILE_COLUMNS: &str = "id type label current_group_name url age_secret_key last_update_date extend_type script_id match_target exit_targets auto_update_duration_millis subscription_info auto_update selected_map unfold_set order overrides";
const RULE_COLUMNS: &str = "id profile_id rule_action content rule_target custom_exit rule_provider sub_rule no_resolve src application_proxy_rule order";

fn matches_columns(actual: &[String], expected: &str) -> bool {
    actual.len() == expected.split_whitespace().count()
        && expected
            .split_whitespace()
            .all(|field| actual.iter().any(|name| name == field))
}

pub(super) fn rule_profiles(tx: &Transaction<'_>) -> Result<HashMap<i64, Vec<u8>>, AppError> {
    if !matches_columns(&columns(tx, "profiles")?, PROFILE_COLUMNS)
        || !matches_columns(&columns(tx, "rules")?, RULE_COLUMNS)
    {
        return Ok(HashMap::new());
    }
    for table in ["proxy_groups", "proxy_dialers", "disabled_rules"] {
        let fields = columns(tx, table)?;
        if fields.iter().any(String::is_empty) || !fields.iter().any(|field| field == "profile_id")
        {
            return Ok(HashMap::new());
        }
    }
    let mut query = db(tx.prepare(
        r#"SELECT r.profile_id, r."order", r.rule_action, r.content, r.rule_target,
            r.custom_exit = 0 AND r.rule_provider IS NULL AND r.sub_rule IS NULL AND r.no_resolve = 0
            AND r.src = 0 AND r.application_proxy_rule = 0 AS simple
        FROM rules r JOIN profiles p ON p.id = r.profile_id
        WHERE p.type = 'custom' AND p.id >= 0 AND typeof(p.label)='text' AND length(p.label)>0
        AND typeof(p.auto_update_duration_millis)='integer' AND p.auto_update_duration_millis >= 0 AND p.auto_update_duration_millis % 1000 = 0
        AND (p.last_update_date IS NULL OR typeof(p.last_update_date)='integer')
        AND p.url = '' AND coalesce(p.age_secret_key, '') = ''
        AND p.current_group_name IS NULL AND p.extend_type = 'standard' AND p.script_id IS NULL
        AND p.match_target IS NULL AND p.exit_targets='{}' AND p.subscription_info IS NULL
        AND p.auto_update=0 AND p.selected_map='{}' AND p.unfold_set='[]' AND coalesce(p.overrides, '{}')='{}'
        AND p.id NOT IN (SELECT profile_id FROM proxy_groups)
        AND p.id NOT IN (SELECT profile_id FROM proxy_dialers)
        AND p.id NOT IN (SELECT profile_id FROM disabled_rules)
        ORDER BY r.profile_id, r."order" IS NULL, r."order", r.id"#))?;
    let mut rows = db(query.query([]))?;
    let mut profiles = HashMap::new();
    let mut skipped = HashSet::new();
    let mut previous = None;
    let mut total_bytes = 0;
    while let Some(row) = db(rows.next())? {
        let id: i64 = db(row.get(0))?;
        if skipped.contains(&id) {
            continue;
        }
        let order = row.get::<_, String>(1).ok().filter(|v| !v.is_empty());
        let line = row.get::<_, bool>(5).ok().filter(|v| *v).and_then(|_| {
            rule_line(
                row.get_ref(2).ok()?.as_str().ok()?,
                row.get(3).ok()?,
                row.get_ref(4).ok()?.as_str().ok()?,
            )
        });
        let (Some(order), Some(line)) = (order, line) else {
            skipped.insert(id);
            continue;
        };
        if previous
            .as_ref()
            .is_some_and(|(last, key)| *last == id && *key == order)
        {
            skipped.insert(id);
            continue;
        }
        previous = Some((id, order));
        let yaml = profiles.entry(id).or_insert_with(|| b"rules:\n".to_vec());
        total_bytes += line.len() + 5;
        if total_bytes > MAX_PROFILE_BYTES {
            return Err(invalid("legacySize"));
        }
        yaml.extend_from_slice(b"  - ");
        yaml.extend_from_slice(line.as_bytes());
        yaml.push(b'\n');
    }
    profiles.retain(|id, _| !skipped.contains(id));
    Ok(profiles)
}

fn rule_line(action: &str, content: Option<String>, target: &str) -> Option<String> {
    if !matches!(target, "DIRECT" | "REJECT") {
        return None;
    }
    if action == "MATCH" {
        return content.is_none().then(|| format!("MATCH,{target}"));
    }
    let keyword = match action {
        "DOMAIN" => "DOMAIN",
        "DOMAIN_SUFFIX" => "DOMAIN-SUFFIX",
        _ => return None,
    };
    let domain = content?;
    if domain.len() > 253
        || !domain.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    Some(format!("{keyword},{domain},{target}"))
}
