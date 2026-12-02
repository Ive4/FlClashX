use flclash_contracts::model::{AppError, ErrorCode};
use serde_json::Value;
use zeroize::Zeroizing;

const HIDDEN: &str = "<已隐藏>";

pub(crate) fn redacted_yaml(compiled: String) -> Result<String, AppError> {
    let compiled = Zeroizing::new(compiled);
    let invalid = || AppError {
        field: Some("profilePreview".into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    };
    let mut document = serde_json::from_str::<Value>(&compiled).map_err(|_| invalid())?;
    redact(&mut document);
    serde_saphyr::to_string(&document).map_err(|_| invalid())
}

fn redact(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            for (key, value) in fields {
                if sensitive_key(key) {
                    *value = Value::String(HIDDEN.into());
                } else {
                    redact(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        Value::String(text) if text.contains("://") || text.contains("AGE-SECRET-KEY-") => {
            *text = HIDDEN.into();
        }
        _ => {}
    }
}

fn sensitive_key(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|character| character.to_ascii_lowercase())
        .collect();
    key.starts_with("x-")
        || matches!(
            normalized.as_str(),
            "auth"
                | "authentication"
                | "authorization"
                | "proxyauthorization"
                | "headers"
                | "header"
                | "cookie"
                | "username"
                | "uuid"
                | "id"
                | "password"
                | "passwd"
                | "passphrase"
                | "privatekey"
                | "presharedkey"
                | "clientkey"
                | "key"
                | "apikey"
                | "psk"
                | "shortid"
                | "obfsparam"
                | "obfspassword"
                | "email"
                | "url"
                | "path"
        )
        || ["token", "secret", "credential"]
            .iter()
            .any(|word| normalized.contains(word))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn rendered_yaml_retains_rule_structure_and_hides_nested_secrets_and_urls() {
        let compiled = json!({
            "mixed-port":17890, "rules":["MATCH,DIRECT"], "authentication":["private:login"],
            "proxies":[{"name":"Work","password":"proxy-password", "reality-opts":{"short-id":"abcd"}}],
            "rule-providers":{"rules":{"type":"http","url":"https://one.test/private-url","headers":{"Cookie":"private-cookie"}}},
            "dns":{"nameserver":["https://one.test/private-dns","1.1.1.1"]},
            "x-user-option":{"description":"private-extension"},
        });
        let yaml = super::redacted_yaml(compiled.to_string()).unwrap();
        for private in [
            "private:login",
            "proxy-password",
            "abcd",
            "private-url",
            "private-cookie",
            "private-dns",
            "private-extension",
        ] {
            assert!(!yaml.contains(private));
        }
        let visible = flclash_profile_codec::parse(&yaml).unwrap();
        assert_eq!(visible["mixed-port"], 17890);
        assert_eq!(visible["rules"], json!(["MATCH,DIRECT"]));
        assert_eq!(visible["proxies"][0]["name"], "Work");
        assert_eq!(visible["rule-providers"]["rules"]["type"], "http");
        assert_eq!(visible["dns"]["nameserver"][1], "1.1.1.1");
    }
}
