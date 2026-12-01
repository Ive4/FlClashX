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
    ] {
        assert_eq!(
            write(&window, request, family, action).unwrap_err()["field"],
            "diagnosticMode"
        );
    }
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
    let grant = script(
        940,
        &format!(
            "async function main(config) {{ if (!config['proxy-providers']) throw Error('legacy input missing'); config['mixed-port'] = {}; return config; }}",
            next.port(),
        ),
    );
    let receipt = preview(941, &grant).unwrap();
    assert_eq!(receipt["reply"]["kind"], "previewScript");
    assert_eq!(preview(941, &grant).unwrap_err()["field"], "scriptFile");
    assert_eq!(detail(), original);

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
