use crate::compile::error;
use flclash_contracts::{
    config::{ApplicationRef, ApplicationRoute, ApplicationRules, GroupRouteTarget},
    model::{AppError, ErrorCode},
};
use serde_json::{Value, json};
use std::collections::HashSet;

fn matcher(application: &ApplicationRef) -> Result<(&str, bool), AppError> {
    let ApplicationRef::DesktopProgram { application_id: id } = application else {
        return Err(error(
            ErrorCode::UnsupportedConfig,
            "applicationRules.application",
        ));
    };
    if id.trim() != id || id.is_empty() || id.len() > 1024 || id.chars().any(char::is_control) {
        return Err(error(
            ErrorCode::ValidationFailed,
            "applicationRules.application",
        ));
    }
    let path = id.contains(['/', '\\']);
    if path && (id.ends_with(['/', '\\']) || !std::path::Path::new(id).is_absolute()) {
        return Err(error(
            ErrorCode::ValidationFailed,
            "applicationRules.application",
        ));
    }
    Ok((id, path))
}

pub fn validate_application_rules(rules: &ApplicationRules) -> Result<(), AppError> {
    if !matches!(rules.default_route, ApplicationRoute::Profile {}) {
        return Err(error(ErrorCode::UnsupportedConfig, "applicationRules"));
    }
    if rules.rules.len() > 512 {
        return Err(error(ErrorCode::ValidationFailed, "applicationRules"));
    }
    let mut applications = HashSet::new();
    for rule in &rules.rules {
        let (id, _) = matcher(&rule.application)?;
        let key = if cfg!(windows) {
            id.to_lowercase().replace('/', "\\")
        } else {
            id.to_owned()
        };
        if !applications.insert(key) {
            return Err(error(
                ErrorCode::ValidationFailed,
                "applicationRules.application",
            ));
        }
        if let ApplicationRoute::Group { target, .. } = &rule.route {
            let candidates = candidates(target);
            let mut sources = HashSet::new();
            if candidates.iter().any(|candidate| {
                candidate.group.name.trim().is_empty()
                    || !sources.insert(&candidate.group.source_id)
            }) {
                return Err(error(ErrorCode::ValidationFailed, "applicationRules.group"));
            }
        }
    }
    Ok(())
}

fn candidates(target: &GroupRouteTarget) -> &[flclash_contracts::config::GroupCandidate] {
    match target {
        GroupRouteTarget::Manual { candidate } => std::slice::from_ref(candidate),
        GroupRouteTarget::Automatic { candidates } => candidates.as_slice(),
    }
}

fn regex_match(id: &str, path: bool) -> String {
    let mut pattern = String::new();
    for character in id.chars() {
        match character {
            '(' => pattern.push_str(r"\x28"),
            ')' => pattern.push_str(r"\x29"),
            ',' => pattern.push_str(r"\x2c"),
            '/' | '\\' if cfg!(windows) && path => pattern.push_str(r"[/\\]"),
            other => {
                if "\\.+*?[^]$|{}".contains(other) {
                    pattern.push('\\');
                }
                pattern.push(other);
            }
        }
    }
    let kind = if path {
        "PROCESS-PATH-REGEX"
    } else {
        "PROCESS-NAME-REGEX"
    };
    let case = if cfg!(windows) { "(?i)" } else { "" };
    format!("{kind},{case}^{pattern}$")
}

pub(crate) fn project(rules: &ApplicationRules) -> Result<Vec<Value>, AppError> {
    validate_application_rules(rules)?;
    let mut output = Vec::new();
    let mut entries = Vec::with_capacity(rules.rules.len());
    for rule in &rules.rules {
        let (id, path) = matcher(&rule.application)?;
        entries.push((id, path, &rule.route));
    }
    // Path rules have precedence over a broader rule for the same executable name.
    for path_only in [true, false] {
        for (index, &(id, path, route)) in entries.iter().enumerate() {
            if path != path_only || matches!(route, ApplicationRoute::Profile {}) {
                continue;
            }
            let condition = regex_match(id, path);
            let exclusions: Vec<_> = entries
                .iter()
                .filter(|(_, excluded_path, route)| {
                    !path && *excluded_path && matches!(route, ApplicationRoute::Profile {})
                })
                .filter_map(|(candidate, _, _)| {
                    let name = candidate.rsplit(['/', '\\']).next()?;
                    let matches = if cfg!(windows) {
                        name.to_lowercase() == id.to_lowercase()
                    } else {
                        name == id
                    };
                    matches.then(|| format!("(NOT,(({})))", regex_match(candidate, true)))
                })
                .collect();
            let condition = if exclusions.is_empty() {
                condition
            } else {
                format!("AND,(({condition}),{})", exclusions.join(","))
            };
            // Both kinds of exception must interleave in the same order.
            let name = format!("flclash-app-{index}");
            let sources = match route {
                ApplicationRoute::Profile {} => unreachable!(),
                ApplicationRoute::Direct {} => {
                    output.push(json!({"name":name,"rule":format!("{condition},{name}"),"builtin":"DIRECT","sources":[]}));
                    continue;
                }
                ApplicationRoute::Reject {} => {
                    output.push(json!({"name":name,"rule":format!("{condition},{name}"),"builtin":"REJECT","sources":[]}));
                    continue;
                }
                ApplicationRoute::Group { target, .. } => candidates(target)
                    .iter()
                    .map(|candidate| {
                        json!({
                            "id":candidate.group.source_id,
                            "group":candidate.group.name,
                            "keyword":candidate.node_name_filter.as_deref().unwrap_or_default(),
                        })
                    })
                    .collect::<Vec<_>>(),
            };
            output.push(
                json!({"name":name, "rule":format!("{condition},{name}"), "sources":sources}),
            );
        }
    }
    Ok(output)
}
