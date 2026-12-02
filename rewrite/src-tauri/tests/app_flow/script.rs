use super::*;

#[test]
fn diagnostic_host_refuses_script_picker_and_preview() {
    let home = tempfile::tempdir().unwrap();
    let service = block_on(async {
        DesktopService::open(home.path().join("unused-core"), home.path().into(), true)
    })
    .unwrap();
    let app = register_app_commands(mock_builder(), Arc::new(service.clone()))
        .build(mock_context(noop_assets()))
        .unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    for (request, family, action) in [
        (900, "native", json!({"kind":"selectScriptFile"})),
        (
            901,
            "profiles",
            json!({
                "kind":"previewScript","id":"1","expected":"1","grant":Uuid::new_v4(),"content":"mode: rule",
            }),
        ),
        (
            902,
            "profiles",
            json!({"kind":"saveScript","id":"1","expected":"1","grant":Uuid::new_v4()}),
        ),
        (
            903,
            "profiles",
            json!({"kind":"previewSavedScript","id":"1","expected":"1","scriptRevision":"1","content":"mode: rule"}),
        ),
    ] {
        assert_eq!(
            write(&window, request, family, action).unwrap_err()["field"],
            "diagnosticMode"
        );
    }
    block_on(service.shutdown()).unwrap();
}

#[test]
fn script_snapshot_is_explicit_revision_fenced_and_durable() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("transform.js");
    std::fs::write(&path, "function main() { return [1]; }").unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: path.clone(),
        selections: Default::default(),
    });
    let (app, window, service) = profile_window(home.path(), dialogs.clone());
    let yaml = "mode: rule\nrules: ['MATCH,DIRECT']\n";
    let profile = write(&window, 950, "profiles", json!({
        "kind":"import","items":[{"kind":"draft","draft":{"label":"Editable","format":"yaml","content":yaml,"resources":[]}}],
    })).unwrap();
    let profile = &profile["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    let expected = &profile["draftRevision"];
    let select = |window: &WebviewWindow<MockRuntime>, request, target: Option<Value>| {
        let mut action = json!({"kind":"selectScriptFile"});
        if let Some(target) = target {
            action["saveFor"] = target;
        }
        write(window, request, "native", action).unwrap()["reply"]["grant"].clone()
    };
    let detail = |window: &WebviewWindow<MockRuntime>| {
        read(window, "profiles", json!({"kind":"detail","id":id})).unwrap()["reply"]["detail"]
            .clone()
    };
    let original = detail(&window);
    let save =
        |grant: Value| json!({"kind":"saveScript","id":id,"expected":expected,"grant":grant});
    let one_shot = select(&window, 951, None);
    assert_eq!(
        write(&window, 953, "profiles", save(one_shot.clone())).unwrap_err()["field"],
        "scriptFile"
    );
    assert_eq!(
        write(
            &window,
            952,
            "profiles",
            json!({
                "kind":"previewScript","id":id,"expected":expected,"grant":one_shot,"content":yaml,
            })
        )
        .unwrap_err()["field"],
        "scriptOutput"
    );
    assert_eq!(detail(&window), original);

    let denied = select(&window, 963, Some(json!("999999")));
    assert_eq!(
        write(&window, 964, "profiles", save(denied)).unwrap_err()["field"],
        "scriptFile"
    );
    let request = save(select(&window, 954, Some(id.clone())));
    let saved = write(&window, 955, "profiles", request.clone()).unwrap();
    let script_revision = &saved["reply"]["scriptRevision"];
    assert_eq!(detail(&window)["savedScriptRevision"], *script_revision);
    assert_eq!(detail(&window)["draft"], original["draft"]);
    let resources = |window: &WebviewWindow<MockRuntime>| {
        read(window, "profiles", json!({"kind":"resources","id":id})).unwrap()["reply"]["resources"]
            .clone()
    };
    assert_eq!(resources(&window), json!({
        "id": id, "files": [], "savedScriptRevision": script_revision,
    }));
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    std::fs::remove_file(&path).unwrap();

    let (_app, window, service) = profile_window(home.path(), dialogs);
    assert_eq!(write(&window, 955, "profiles", request).unwrap(), saved);
    assert_eq!(detail(&window)["savedScriptRevision"], *script_revision);
    assert_eq!(resources(&window)["savedScriptRevision"], *script_revision);
    let run = json!({"kind":"previewSavedScript","id":id,"expected":expected,"scriptRevision":script_revision,"content":yaml});
    assert_eq!(
        write(&window, 956, "profiles", run.clone()).unwrap_err()["field"],
        "scriptOutput"
    );

    std::fs::write(&path, "function main( {").unwrap();
    let mut replace = save(select(&window, 957, Some(id.clone())));
    assert_eq!(
        write(&window, 958, "profiles", replace.clone()).unwrap_err()["field"],
        "scriptRevision"
    );
    replace["grant"] = select(&window, 959, Some(id.clone()));
    replace["scriptRevision"] = script_revision.clone();
    let replacement = write(&window, 960, "profiles", replace).unwrap();
    assert_ne!(replacement["reply"]["scriptRevision"], *script_revision);
    assert_eq!(
        write(&window, 961, "profiles", run).unwrap_err()["field"],
        "scriptRevision"
    );
    assert_eq!(detail(&window)["draft"], original["draft"]);
    block_on(service.shutdown()).unwrap();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn script_preview_validates_before_save_and_preserves_the_approved_relay() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("transform.js");
    let dialogs = Arc::new(TestDialogs {
        path: path.clone(),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let first_port = TcpListener::bind("127.0.0.1:0").unwrap();
    let second_port = TcpListener::bind("127.0.0.1:0").unwrap();
    let old = first_port.local_addr().unwrap();
    let next = second_port.local_addr().unwrap();
    let yaml = format!(
        "mode: rule\nmixed-port: {}\nrules: ['MATCH,DIRECT']\n",
        old.port()
    );
    let http = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/profile", http.local_addr().unwrap());
    let source = yaml.clone();
    let serving = std::thread::spawn(move || {
        let (mut stream, _) = http.accept().unwrap();
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut request = [0; 4096];
        assert!(stream.read(&mut request).unwrap() > 0);
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{source}",
            source.len()
        )
        .unwrap();
    });
    let imported = write(
        &window,
        910,
        "profiles",
        json!({"kind":"import","items":[{"kind":"url","url":url}]}),
    )
    .unwrap();
    serving.join().unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    let draft_revision = &profile["draftRevision"];
    let detail = || read(&window, "profiles", json!({"kind":"detail","id":id})).unwrap();
    let original = detail();
    write(
        &window,
        911,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let snapshot = || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let apply = |request| {
        let revision = &snapshot()["state"]["config"]["savedRevision"];
        write(
            &window,
            request,
            "profiles",
            json!({"kind":"apply","expected":revision,"revision":revision}),
        )
        .unwrap()
    };
    let approved = apply(912);
    let prior_apply = &approved["reply"]["receipt"];
    let script = |request: u16, body: &str| {
        std::fs::write(&path, body).unwrap();
        write(
            &window,
            request,
            "native",
            json!({"kind":"selectScriptFile"}),
        )
        .unwrap()["reply"]["grant"]
            .clone()
    };
    let preview = |request, grant: &Value| {
        write(
            &window,
            request,
            "profiles",
            json!({
                "kind":"previewScript","id":id,"expected":draft_revision,"grant":grant,"content":yaml,
            }),
        )
    };
    let local = write(
        &window,
        913,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":"mode: global"}]}),
    )
    .unwrap();
    let local = &local["reply"]["results"][0]["profile"];
    let local_grant = script(914, "function main(profile) { return profile; }");
    assert_eq!(write(&window, 915, "profiles", json!({
        "kind":"previewScript","id":local["id"],"expected":local["draftRevision"],"grant":local_grant,"content":"mode: global",
    })).unwrap_err()["field"], "scriptSource");
    for (index, (body, field)) in [
        ("function main( {", "script"),
        (
            "function main() { console.error('hidden-raw-log'); throw Error('hidden-raw-error'); }",
            "script",
        ),
        ("function main() { return [1,2]; }", "scriptOutput"),
        (
            "function main(config) { config.mode = 'invalid-mode'; return config; }",
            "scriptOutput",
        ),
        ("function main() { while (true) {} }", "scriptTimeout"),
    ]
    .into_iter()
    .enumerate()
    {
        let request = 920 + 2 * index as u16;
        let error = preview(request + 1, &script(request, body)).unwrap_err();
        assert_eq!(error["field"], field);
        assert!(!error.to_string().contains("hidden-raw"));
        assert_eq!(detail(), original);
        assert_eq!(snapshot()["state"]["config"]["latestApply"], *prior_apply);
    }
    let body = format!(
        "async function main(config) {{ if (!config['proxy-providers']) throw Error('legacy input missing'); config['mixed-port'] = {}; return config; }}",
        next.port(),
    );
    let grant = script(940, &body);
    let receipt = preview(941, &grant).unwrap();
    assert_eq!(receipt["reply"]["kind"], "previewScript");
    assert_eq!(preview(941, &grant).unwrap_err()["field"], "scriptFile");
    assert_eq!(detail(), original);

    let grant = write(
        &window,
        948,
        "native",
        json!({"kind":"selectScriptFile","saveFor":id}),
    )
    .unwrap();
    let saved = write(
        &window,
        949,
        "profiles",
        json!({
            "kind":"saveScript","id":id,"expected":draft_revision,"grant":grant["reply"]["grant"],
        }),
    )
    .unwrap();
    std::fs::remove_file(&path).unwrap();
    let rerun = write(&window, 962, "profiles", json!({
        "kind":"previewSavedScript","id":id,"expected":draft_revision,"scriptRevision":saved["reply"]["scriptRevision"],"content":yaml,
    })).unwrap();
    assert_eq!(rerun["reply"]["content"], receipt["reply"]["content"]);
    assert_eq!(
        detail()["reply"]["detail"]["draft"],
        original["reply"]["detail"]["draft"]
    );

    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let connection = |request, running| {
        write(
            &window,
            request,
            "runtime",
            json!({"kind":"setConnection","running":running}),
        )
        .unwrap()
    };
    drop(first_port);
    connection(942, true);
    drop(tunnel(old, target));
    connection(943, false);
    let prior_relay = snapshot()["state"]["config"]["latestApply"].clone();

    let content = &receipt["reply"]["content"];
    let transformed: Value = serde_json::from_str(content.as_str().unwrap()).unwrap();
    assert_eq!(transformed["mixed-port"], next.port());
    write(
        &window,
        944,
        "profiles",
        json!({"kind":"saveDraft","id":id,"expected":draft_revision,
        "draft":{"format":"yaml","label":"Script result","content":content,"resources":[]}}),
    )
    .unwrap();
    assert_eq!(snapshot()["state"]["config"]["latestApply"], prior_relay);
    assert_ne!(
        apply(945)["reply"]["receipt"]["savedRevision"],
        prior_relay["savedRevision"]
    );
    drop(second_port);
    connection(946, true);
    drop(tunnel(next, target));
    assert!(TcpStream::connect(old).is_err());
    connection(947, false);
    block_on(service.shutdown()).unwrap();
    echo.abort();
}
