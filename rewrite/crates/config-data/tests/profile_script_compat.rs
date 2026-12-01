use flclash_config_data::profile_script::{ScriptError, ScriptLimits, evaluate};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const PROFILE: &str = r#"{"mode":"rule","proxy-providers":{}}"#;

#[test]
fn transforms_a_synthetic_profile_with_a_lexical_async_main() {
    let profile = r#"{"mode":"rule","proxy-providers":{},"proxies":[{"name":"東京🚀"},{"name":"台北"},{"name":"東京🚀"}],"rules":["MATCH,DIRECT"]}"#;
    let script = r#"
        const main = async config => {
            const names = await Promise.resolve(
                [...new Set(config.proxies.map(proxy => proxy.name))]
            );
            return {
                ...config,
                mode: 'global',
                'proxy-groups': [{name: 'Synthetic', type: 'select', proxies: names}],
                rules: ['MATCH,Synthetic'],
            };
        };
    "#;
    let result = evaluate(script, profile, ScriptLimits::default()).unwrap();

    assert_eq!(
        result.profile_json,
        r#"{"mode":"global","proxy-providers":{},"proxies":[{"name":"東京🚀"},{"name":"台北"},{"name":"東京🚀"}],"rules":["MATCH,Synthetic"],"proxy-groups":[{"name":"Synthetic","type":"select","proxies":["東京🚀","台北"]}]}"#,
    );
}

#[test]
fn transforms_the_complete_legacy_synthetic_fixture() {
    let result = evaluate(
        include_str!("fixtures/profile_script.js"),
        include_str!("fixtures/profile_config.json"),
        ScriptLimits::default(),
    )
    .unwrap();
    let profile: Value = serde_json::from_str(&result.profile_json).unwrap();
    let proxies = profile["proxies"].as_array().unwrap();
    let groups = profile["proxy-groups"].as_array().unwrap();
    let rules = profile["rules"].as_array().unwrap();
    let named_proxy = |name: &str| proxies.iter().find(|proxy| proxy["name"] == name).unwrap();

    assert_eq!(proxies.len(), 10);
    assert_eq!(groups.len(), 17);
    assert_eq!(rules.len(), 12);
    assert_eq!(rules.last().unwrap(), "MATCH,手动选择");
    assert!(
        proxies
            .iter()
            .all(|proxy| proxy["server"] != "info.example.com")
    );
    assert_eq!(named_proxy("🇬🇧 英国 01")["dialer-proxy"], "🇭🇰 香港 01");
    assert!(named_proxy("🏳️ 其他 02").get("dialer-proxy").is_none());
    assert_eq!(named_proxy("🇭🇰 香港 02 | 2x")["server"], "hk2.example.com");

    let dns = &profile["dns"];
    assert_eq!(dns["enhanced-mode"], "fake-ip");
    assert_eq!(dns["nameserver"], json!(["223.5.5.5", "119.29.29.29"]));
    assert_eq!(dns["nameserver-policy"]["+.example.com"], "223.5.5.5");
    assert_eq!(dns["nameserver-policy"]["+.internal"], "system://");
}

#[test]
fn accepts_sloppy_global_scripts_with_a_function_entry() {
    let script = "mode = 'direct'; function main(config) { config.mode = mode; return config; }";
    let result = evaluate(script, PROFILE, ScriptLimits::default()).unwrap();

    assert_eq!(
        result.profile_json,
        r#"{"mode":"direct","proxy-providers":{}}"#
    );
}

#[test]
fn preserves_original_bytes_when_main_returns_null_or_undefined() {
    let profile = "\r\n{ \"mode\": \"rule\", \"id\": 9007199254740993 }\n";
    let scripts = [
        "function main(config) { config.mode = 'discarded'; }",
        "function main(config) { config.mode = 'discarded'; return null; }",
        "const main = async () => { await 0; return undefined; };",
    ];

    for script in scripts {
        let result = evaluate(script, profile, ScriptLimits::default()).unwrap();
        assert_eq!(result.profile_json, profile);
    }
}

#[test]
fn serializes_results_with_native_json_rules() {
    let profile = r#"{"escaped":"\u0000\ud800","large":1e400,"duplicate":1,"duplicate":2}"#;
    let script = r#"
        JSON.stringify = () => 'tampered';
        const main = config => [config, undefined, {then() { throw Error('unexpected'); }}];
    "#;
    let result = evaluate(script, profile, ScriptLimits::default()).unwrap();

    assert_eq!(
        result.profile_json,
        r#"[{"escaped":"\u0000\ud800","large":null,"duplicate":2},null,{}]"#,
    );
}

#[test]
fn validates_json_before_running_the_script() {
    for profile in ["{", "[1,]", "{} trailing", "{\"x\":NaN}", "\0"] {
        let error = evaluate(
            "throw Error('must not run')",
            profile,
            ScriptLimits::default(),
        )
        .unwrap_err();
        assert_eq!(error, ScriptError::InvalidProfileJson, "{profile:?}");
    }
}

#[test]
fn rejects_json_past_the_legacy_nesting_limit() {
    let profile = format!("{}0{}", "[".repeat(10_001), "]".repeat(10_001));
    let error = evaluate("const main = () => 1;", &profile, ScriptLimits::default()).unwrap_err();

    assert_eq!(error, ScriptError::InvalidProfileJson);
}

#[test]
fn allows_brackets_and_escaped_quotes_inside_json_strings() {
    let profile = format!(r#"{{"text":"\"{}"}}"#, "[".repeat(10_001));
    let result = evaluate(
        "const main = config => config.text.length;",
        &profile,
        ScriptLimits::default(),
    )
    .unwrap();

    assert_eq!(result.profile_json, "10002");
}

#[test]
fn reports_a_missing_or_nonfunction_entry() {
    for script in ["const other = () => null", "const main = {}"] {
        let error = evaluate(script, PROFILE, ScriptLimits::default()).unwrap_err();
        assert_eq!(error, ScriptError::MissingMain);
        assert_eq!(error.to_string(), "script does not define main()");
    }
}

#[test]
fn reports_script_error_details_and_source_location() {
    for (script, detail) in [
        ("function main( {", "SyntaxError"),
        (
            "function main() { throw new TypeError('synthetic failure'); }",
            "TypeError: synthetic failure",
        ),
        (
            "function main() { throw Error('interrupted'); }",
            "Error: interrupted",
        ),
        (
            "async function main() { await 0; throw Error('synthetic rejection'); }",
            "Error: synthetic rejection",
        ),
        (
            "const main = () => { const result = {}; result.loop = result; return result; };",
            "circular",
        ),
    ] {
        let error = evaluate(script, PROFILE, ScriptLimits::default()).unwrap_err();
        assert!(matches!(error, ScriptError::JavaScript(_)), "{error}");
        let message = error.to_string();
        assert!(message.contains(detail), "{message}");
        if detail != "circular" {
            assert!(message.contains("profile.js:1"), "{message}");
        }
    }
}

#[test]
fn reports_values_that_stringify_to_undefined() {
    for script in [
        "const main = () => () => ({})",
        "const main = () => Symbol('synthetic')",
    ] {
        let error = evaluate(script, PROFILE, ScriptLimits::default()).unwrap_err();
        assert_eq!(error, ScriptError::NonJsonResult);
        assert_eq!(
            error.to_string(),
            "main() returned a value that is not JSON"
        );
    }
}

#[test]
fn reports_a_rejection_without_an_error_object() {
    for (reason, expected) in [("'bad input'", "bad input"), ("null", "null")] {
        let script = format!("const main = () => Promise.reject({reason});");
        let error = evaluate(&script, PROFILE, ScriptLimits::default()).unwrap_err();
        assert_eq!(error.to_string(), format!("main() rejected: {expected}"));
    }
}

#[test]
fn drives_promise_jobs_only_until_the_result_settles() {
    let script = r#"
        const main = config => Promise.resolve().then(() => {
            config.mode = 'settled';
            Promise.resolve().then(() => { config.mode = 'too late'; });
            return config;
        });
    "#;
    let result = evaluate(script, PROFILE, ScriptLimits::default()).unwrap();

    assert_eq!(
        result.profile_json,
        r#"{"mode":"settled","proxy-providers":{}}"#
    );
}

#[test]
fn stops_when_a_promise_has_no_remaining_jobs() {
    let started = Instant::now();
    let error = evaluate(
        "const main = () => new Promise(() => {});",
        PROFILE,
        ScriptLimits::default(),
    )
    .unwrap_err();
    assert_eq!(error, ScriptError::UnsettledPromise);
    assert_eq!(
        error.to_string(),
        "main() returned a Promise that did not settle"
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn exposes_no_host_modules_or_timers() {
    let script = r#"
        const main = () => Object.fromEntries([
            'loadScript', 'std', 'os', 'fetch', 'require', 'process', 'setTimeout', 'Worker',
        ].map(name => [name, typeof globalThis[name]]));
    "#;
    let result = evaluate(script, PROFILE, ScriptLimits::default()).unwrap();
    assert_eq!(
        result.profile_json,
        r#"{"loadScript":"undefined","std":"undefined","os":"undefined","fetch":"undefined","require":"undefined","process":"undefined","setTimeout":"undefined","Worker":"undefined"}"#,
    );
    let error = evaluate(
        "const main = () => import('os');",
        PROFILE,
        ScriptLimits::default(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("module"), "{error}");
}

#[test]
fn rejects_blocking_atomics() {
    let script =
        "const main = () => Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 1000);";
    let error = evaluate(script, PROFILE, ScriptLimits::default()).unwrap_err();
    assert!(error.to_string().contains("cannot block"), "{error}");
}

#[test]
fn console_keeps_script_semantics_without_emitting_payloads() {
    let script = r#"
        const main = config => {
            const calls = [];
            JSON.stringify = () => { throw Error('keep using the original'); };
            const data = {toJSON() { calls.push('serialized'); return config; }};
            const circular = {};
            circular.self = circular;
            for (const level of ['log', 'info', 'warn', 'error', 'debug', 'trace']) {
                const result = console[level](config.password, data, undefined, circular);
                if (result !== undefined) throw Error('unexpected console result');
            }
            return {calls, password: config.password};
        };
    "#;
    let profile = r#"{"password":"fixture-credential-G13"}"#;
    let result = evaluate(script, profile, ScriptLimits::default()).unwrap();

    assert_eq!(
        result.profile_json,
        r#"{"calls":["serialized","serialized","serialized","serialized","serialized","serialized"],"password":"fixture-credential-G13"}"#,
    );
    assert!(!format!("{result:?}").contains("fixture-credential-G13"));
}

#[test]
fn interrupts_execution_and_runs_the_next_script_in_fresh_state() {
    let limits = ScriptLimits {
        timeout: Duration::from_millis(80),
    };
    for script in [
        "globalThis.previous = true; const main = () => { for (;;) {} };",
        "globalThis.previous = true; const main = async () => { for (;;) await 0; };",
        "globalThis.previous = true; const main = () => ({toJSON() { for (;;) {} }});",
    ] {
        let started = Instant::now();
        let error = evaluate(script, PROFILE, limits).unwrap_err();
        let elapsed = started.elapsed();
        assert!(matches!(error, ScriptError::TimedOut(_)), "{error}");
        assert!(
            elapsed >= limits.timeout && elapsed < Duration::from_secs(3),
            "{elapsed:?}"
        );
        eprintln!("script deadline {:?}, observed {elapsed:?}", limits.timeout);

        let next = evaluate(
            "const main = () => ({previous: typeof previous});",
            PROFILE,
            ScriptLimits::default(),
        )
        .unwrap();
        assert_eq!(next.profile_json, r#"{"previous":"undefined"}"#);
    }
}

#[test]
fn bounds_the_engine_heap() {
    let below_cap = "const main = () => new ArrayBuffer(255 * 1024 * 1024).byteLength;";
    let result = evaluate(below_cap, PROFILE, ScriptLimits::default()).unwrap();
    assert_eq!(result.profile_json, "267386880");

    let beyond_cap = "const main = () => new ArrayBuffer(256 * 1024 * 1024).byteLength;";
    let error = evaluate(beyond_cap, PROFILE, ScriptLimits::default()).unwrap_err();
    assert!(error.to_string().contains("out of memory"), "{error}");
}

#[test]
fn bounds_the_engine_stack() {
    let script =
        "const main = () => { function recurse() { return 1 + recurse(); } return recurse(); };";
    let error = evaluate(script, PROFILE, ScriptLimits::default()).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Maximum call stack size exceeded"),
        "{error}"
    );
}

#[test]
#[ignore = "measures the production ten-second deadline"]
fn production_deadline_interrupts_a_busy_script() {
    let started = Instant::now();
    let error = evaluate(
        "const main = () => { for (;;) {} };",
        PROFILE,
        ScriptLimits::default(),
    )
    .unwrap_err();
    let elapsed = started.elapsed();
    assert!(matches!(error, ScriptError::TimedOut(_)), "{error}");
    assert!(error.to_string().contains("interrupted"), "{error}");
    assert!(
        elapsed >= Duration::from_secs(10) && elapsed < Duration::from_secs(13),
        "{elapsed:?}"
    );
    eprintln!("production deadline observed {elapsed:?}");
}
