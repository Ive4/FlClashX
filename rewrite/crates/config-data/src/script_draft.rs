use flclash_contracts::{
    config::{ConfigFormat, ConfigSource, ResourceRef},
    model::{AppError, ErrorCode, ProfileId, ProfileRevision},
};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;

use crate::{
    ProfileCounts, ProfileStore, SourceKind,
    drafts::{DRAFT_FIELDS, DRAFT_JOIN, summary_row},
    profile_script::{ScriptError, ScriptLimits, evaluate},
    profiles::{
        PROFILE_JOIN, conflict, db, decode_format, json_column, missing_profile, profile_error,
        profile_number,
    },
    sources::{AGE_ARMOR_HEADER, AGE_BINARY_HEADER, check_size, is_age, serialize_document},
};

impl ProfileStore {
    pub fn ensure_script_draft(
        &self,
        id: &ProfileId,
        expected: &ProfileRevision,
    ) -> Result<(), AppError> {
        let number = profile_number(id).map_err(|error| profile_error(error, id))?;
        self.read(|connection| ensure_script_draft(connection, id, expected, number))
    }

    pub fn transform_script_draft(
        &self,
        id: ProfileId,
        expected: ProfileRevision,
        content: &str,
        script: &str,
    ) -> Result<ConfigSource, AppError> {
        self.ensure_script_draft(&id, &expected)?;
        let input_error = || script_error(&id, "scriptInput", ErrorCode::ValidationFailed);
        check_size(content.len()).map_err(|_| input_error())?;
        if is_age(content.as_bytes()) {
            return Err(input_error());
        }
        let mut document = self.codec.parse_yaml(content).map_err(|_| input_error())?;
        check_document(&document).map_err(|_| input_error())?;
        let mapping = document.as_object_mut().ok_or_else(input_error)?;
        let providers = mapping.entry("proxy-providers").or_insert(Value::Null);
        if providers.is_null() {
            *providers = Value::Object(Default::default());
        }
        let initial = serde_json::to_string(&document).map_err(|_| input_error())?;
        let output =
            evaluate(script, &initial, ScriptLimits::default()).map_err(|err| match err {
                ScriptError::TimedOut(_) | ScriptError::UnsettledPromise => {
                    script_error(&id, "scriptTimeout", ErrorCode::ValidationFailed)
                }
                ScriptError::NonJsonResult => {
                    script_error(&id, "scriptOutput", ErrorCode::ValidationFailed)
                }
                ScriptError::InvalidProfileJson => input_error(),
                ScriptError::Initialization => {
                    script_error(&id, "scriptRuntime", ErrorCode::NetworkUnavailable)
                }
                ScriptError::MissingMain
                | ScriptError::JavaScript(_)
                | ScriptError::Rejected(_) => {
                    script_error(&id, "script", ErrorCode::ValidationFailed)
                }
            })?;

        let output_error = || script_error(&id, "scriptOutput", ErrorCode::ValidationFailed);
        check_size(output.profile_json.len()).map_err(|_| output_error())?;
        let modified =
            serde_json::from_str::<Value>(&output.profile_json).map_err(|_| output_error())?;
        check_document(&modified).map_err(|_| output_error())?;
        let content = serialize_document(&modified).map_err(|_| output_error())?;
        Ok(ConfigSource {
            id,
            revision: expected,
            format: ConfigFormat::Yaml,
            content,
        })
    }
}

pub(crate) fn ensure_script_draft(
    connection: &Connection,
    id: &ProfileId,
    expected: &ProfileRevision,
    number: i64,
) -> Result<(), AppError> {
    let for_profile = |error| profile_error(error, id);
    let (summary, source, cache_format, protected, resources, linked_script) = {
        let sql = format!(
            "SELECT {DRAFT_FIELDS}, p.kind, c.format AS cache_format,
                (p.age_credential IS NOT NULL OR p.basic_credential IS NOT NULL
                 OR c.credential IS NOT NULL OR c.proxy_password IS NOT NULL
                 OR coalesce(substr(c.original, 1, length(?2)) = CAST(?2 AS BLOB), 0)
                 OR coalesce(substr(c.original, 1, length(?3)) = CAST(?3 AS BLOB), 0)) AS protected,
                coalesce(d.resources, c.resources) AS resources,
                EXISTS(SELECT 1 FROM profile_scripts WHERE profile_id = p.id) AS linked_script
             {PROFILE_JOIN} {DRAFT_JOIN} WHERE p.id = ?1"
        );
        db(connection
            .query_row(
                &sql,
                params![number, AGE_ARMOR_HEADER, AGE_BINARY_HEADER],
                |row| {
                    Ok((
                        summary_row(row)?,
                        row.get::<_, i64>("kind")?,
                        row.get::<_, Option<i64>>("cache_format")?
                            .map(decode_format)
                            .transpose()?,
                        row.get::<_, bool>("protected")?,
                        json_column::<Vec<ResourceRef>>(row, "resources")?,
                        row.get::<_, bool>("linked_script")?,
                    ))
                },
            )
            .optional())?
        .ok_or_else(|| missing_profile(id))
    }
    .map_err(for_profile)?;
    if summary.draft_revision != *expected {
        return Err(for_profile(conflict("expected")));
    }
    if protected {
        return Err(script_error(
            id,
            "scriptProtected",
            ErrorCode::UnsupportedConfig,
        ));
    }
    // Only archive restore can attach the first script to a verified local YAML file.
    let supported = source == SourceKind::Remote as i64
        || source == SourceKind::Custom as i64
        || (source == SourceKind::Local as i64 && linked_script);
    if !supported
        || cache_format != Some(ConfigFormat::Yaml)
        || summary.format != ConfigFormat::Yaml
        || resources.is_some_and(|resources| !resources.is_empty())
    {
        return Err(script_error(
            id,
            "scriptSource",
            ErrorCode::UnsupportedConfig,
        ));
    }
    Ok(())
}

fn check_document(document: &Value) -> Result<(), ()> {
    let counts = ProfileCounts::from_document(document, false).map_err(|_| ())?;
    if counts.proxy_providers > 0 || counts.rule_providers > 0 {
        return Err(());
    }
    Ok(())
}

pub(crate) fn script_error(id: &ProfileId, field: &str, code: ErrorCode) -> AppError {
    AppError {
        field: Some(field.into()),
        profile_id: Some(id.clone()),
        ..AppError::new(code)
    }
}
