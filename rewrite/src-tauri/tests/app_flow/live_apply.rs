use super::*;
use flclash_config_data::rule_provider_file::MAX_RULE_PROVIDER_FILE_BYTES;
use std::path::Path;

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn authorized_local_rule_provider_is_revision_bound_and_survives_reopen() {
    authorized_rule_provider_case(false);
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn authorized_encrypted_rule_provider_rotates_and_survives_reopen() {
    authorized_rule_provider_case(true);
}

#[test]
fn pending_provider_identity_allows_writes_and_rechecks_the_approval() {
    struct Modal {
        path: PathBuf,
        entered: tokio::sync::mpsc::UnboundedSender<mpsc::Sender<()>>,
    }
    impl flclash_tauri::ProfileDialogs for Modal {
        fn select_profile_file(&self) -> Option<PathBuf> {
            Some(self.path.clone())
        }

        fn select_identity(&self, _: usize) -> Result<ImportIdentity, SourceAccessError> {
            let (resume, paused) = mpsc::channel();
            self.entered.send(resume).unwrap();
            paused
                .recv_timeout(Duration::from_secs(20))
                .map_err(|_| SourceAccessError::PermissionDenied)?;
            Ok(ImportIdentity::New(zeroize::Zeroizing::new(
                HYBRID_IDENTITY.into(),
            )))
        }
    }
    async fn submit(
        service: &DesktopService,
        viewer: AttachmentCredential,
        id: Uuid,
        domain: &str,
        action: Value,
    ) -> Result<Value, AppError> {
        let request = serde_json::from_value(
            json!({"requestId": id, "action":{"kind":domain,"action":action}}),
        )
        .unwrap();
        service
            .write_attached(request, viewer)
            .await
            .map(|reply| serde_json::to_value(reply).unwrap()["reply"].clone())
    }

    block_on(async {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("provider.age");
        std::fs::write(&path, include_bytes!("hybrid-rules.age")).unwrap();
        let (entered, mut dialogs) = tokio::sync::mpsc::unbounded_channel();
        let service = DesktopService::open_with_dialogs(
            home.path().join("unused-core"),
            home.path().into(),
            false,
            Arc::new(Modal { path, entered }),
        )
        .unwrap();
        let background = service.background();
        let session = background
            .attach(AttachRequest {
                expected: background.status().window,
                client_id: Uuid::new_v4(),
            })
            .unwrap();
        let viewer = session.credential;
        let imported = submit(&service, viewer, Uuid::new_v4(), "profiles", json!({"kind":"import","items":[{"kind":"text","content":"rules: ['MATCH,REJECT']"},{"kind":"text","content":"rules: ['MATCH,DIRECT']"}]})).await.unwrap();
        let first = &imported["results"][0]["profile"];
        let second = &imported["results"][1]["profile"];
        assert_ne!(first["id"], second["id"]);
        let draft = json!({"format":"yaml","label":"Rules","resources":[],"content":"rule-providers:\n  local: {type: file, format: text, behavior: ipcidr, path: rules.txt}\nrules: ['RULE-SET,local,DIRECT','MATCH,REJECT']"});
        let save = |profile: &Value, revision: &Value| json!({"kind":"saveDraft","id":profile["id"],"expected":revision,"draft":draft});
        let mut current = submit(
            &service,
            viewer,
            Uuid::new_v4(),
            "profiles",
            save(first, &first["draftRevision"]),
        )
        .await
        .unwrap()["profile"]["draftRevision"]
            .clone();

        let begin_approval = async |revision: &Value| {
            let target = json!({"id":first["id"],"expected":revision,"provider":"local"});
            let grant = submit(
                &service,
                viewer,
                Uuid::new_v4(),
                "native",
                json!({"kind":"selectRuleProviderFile","target":target}),
            )
            .await
            .unwrap()["grant"]
                .clone();
            let action = json!({"kind":"saveRuleProviderFile","target":target,"grant":grant});
            let request = Uuid::new_v4();
            let owner = service.clone();
            let approval = action.clone();
            let pending =
                tokio::spawn(
                    async move { submit(&owner, viewer, request, "profiles", approval).await },
                );
            (request, action, pending)
        };
        let (_, _, pending) = begin_approval(&current).await;
        let resume = tokio::time::timeout(WAIT, dialogs.recv())
            .await
            .unwrap()
            .unwrap();
        tokio::time::timeout(
            WAIT,
            submit(
                &service,
                viewer,
                Uuid::new_v4(),
                "profiles",
                save(second, &second["draftRevision"]),
            ),
        )
        .await
        .expect("unrelated profile save blocked by identity picker")
        .unwrap();
        let edited = tokio::time::timeout(
            WAIT,
            submit(
                &service,
                viewer,
                Uuid::new_v4(),
                "profiles",
                save(first, &current),
            ),
        )
        .await
        .unwrap()
        .unwrap();
        current = edited["profile"]["draftRevision"].clone();
        resume.send(()).unwrap();
        assert_eq!(
            pending.await.unwrap().unwrap_err().field.as_deref(),
            Some("expected")
        );
        let database = home.path().join("profiles.sqlite3");
        assert!(rule_provider_keys(&database).is_empty());

        let (request, action, pending) = begin_approval(&current).await;
        let resume = tokio::time::timeout(WAIT, dialogs.recv())
            .await
            .unwrap()
            .unwrap();
        let retry = submit(&service, viewer, request, "profiles", action);
        tokio::pin!(retry);
        tokio::select! { biased;
            result = &mut retry => panic!("request completed while its picker was open: {result:?}"),
            () = std::future::ready(()) => {}
        }
        resume.send(()).unwrap();
        let saved = pending.await.unwrap().unwrap();
        assert_eq!(
            tokio::time::timeout(WAIT, retry).await.unwrap().unwrap(),
            saved
        );
        assert!(dialogs.try_recv().is_err());
        let keys = rule_provider_keys(&database);
        assert_eq!(keys.len(), 1);
        let key = existing_rule_provider_key(&keys[0]);
        assert_rule_provider_key(&key, Some(HYBRID_IDENTITY));

        let (_, _, pending) = begin_approval(&saved["profile"]["draftRevision"]).await;
        let resume = tokio::time::timeout(WAIT, dialogs.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            background.detach(session.window, true).disposition,
            DetachDisposition::Detached
        );
        resume.send(()).unwrap();
        assert_eq!(
            pending.await.unwrap().unwrap_err().code,
            ErrorCode::StaleSession
        );
        assert_eq!(rule_provider_keys(&database), keys);
        assert_rule_provider_key(&key, Some(HYBRID_IDENTITY));
        key.delete_credential().unwrap();
        assert_rule_provider_key(&key, None);
    });
}

fn authorized_rule_provider_case(encrypted: bool) {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let resource = home.path().join("rules.txt");
    std::fs::write(&resource, "# loopback fixture\r\n 127.0.0.1/32 \r\n").unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: resource.clone(),
        selections: Default::default(),
    });
    let mixed = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = mixed.local_addr().unwrap();
    drop(mixed);
    let document = format!(
        "mixed-port: {}\nrule-providers:\n  local: {{type: file, format: text, behavior: ipcidr, path: never-read.txt}}\nrules: ['RULE-SET,local,DIRECT','MATCH,REJECT']\n",
        address.port()
    );
    let open = || {
        let service = Arc::new(
            block_on(async {
                DesktopService::open_with_dialogs(
                    core.clone(),
                    home.path().into(),
                    false,
                    dialogs.clone(),
                )
            })
            .unwrap(),
        );
        let background = service.background();
        let claim = || {
            background
                .attach(AttachRequest {
                    expected: background.status().window,
                    client_id: Uuid::new_v4(),
                })
                .unwrap()
        };
        let session = claim();
        let readiness = ViewerReadiness::default();
        readiness.opening(session.credential);
        readiness.opened(session.credential);
        let app = register_app_commands(
            mock_builder()
                .manage(background.clone())
                .manage(readiness.clone()),
            Arc::new(TestHostLifetime(Arc::downgrade(&service))),
        )
        .build(mock_context(noop_assets()))
        .unwrap();
        let window = WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        (app, window, service, background, readiness, session)
    };
    let sha = |window: &WebviewWindow<MockRuntime>, credential| {
        invoke_as(window, SNAPSHOT_COMMAND, json!({}), Some(credential)).unwrap()["state"]["config"]
            .clone()
    };
    let write_with = |window: &WebviewWindow<MockRuntime>, credential, domain, action| {
        invoke_as(
            window,
            WRITE_COMMAND,
            json!({"request":{"requestId":Uuid::new_v4(),"action":{"kind":domain,"action":action}}}),
            Some(credential),
        )
    };
    let (app, window, service, background, readiness, mut owner) = open();
    let imported = write_with(
        &window,
        owner.credential,
        "profiles",
        json!({"kind":"import","items":[{"kind":"text","content":"rules: ['MATCH,REJECT']"}]}),
    )
    .unwrap();
    let id = &imported["reply"]["results"][0]["profile"]["id"];
    write_with(
        &window,
        owner.credential,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let initial = &imported["reply"]["results"][0]["profile"]["draftRevision"];
    let draft = json!({"format":"yaml","label":"Local rules","content":document,"resources":[]});
    let save = write_with(
        &window,
        owner.credential,
        "profiles",
        json!({"kind":"saveDraft","id":id,"expected":initial,"draft":draft}),
    )
    .unwrap();
    let expected = &save["reply"]["profile"]["draftRevision"];
    let before = sha(&window, owner.credential);
    let apply = |expected: &Value, revision: &Value| json!({"kind":"apply","expected":expected,"revision":revision});
    assert_eq!(
        write_with(
            &window,
            owner.credential,
            "profiles",
            apply(&before["savedRevision"], &before["savedRevision"])
        )
        .unwrap_err()["field"],
        "resources"
    );

    let target = json!({"id":id,"expected":expected,"provider":"local"});
    let selected = |credential| {
        write_with(
            &window,
            credential,
            "native",
            json!({"kind":"selectRuleProviderFile","target":target}),
        )
        .unwrap()["reply"]["grant"]
            .clone()
    };
    let attach = |credential, grant| {
        write_with(
            &window,
            credential,
            "profiles",
            json!({"kind":"saveRuleProviderFile","target":target,"grant":grant}),
        )
    };
    let foreign = selected(owner.credential);
    assert_eq!(
        background.detach(owner.window, true).disposition,
        DetachDisposition::Detached
    );
    owner = background
        .attach(AttachRequest {
            expected: background.status().window,
            client_id: Uuid::new_v4(),
        })
        .unwrap();
    readiness.opening(owner.credential);
    readiness.opened(owner.credential);
    assert!(attach(owner.credential, foreign).is_err());
    std::fs::rename(&resource, home.path().join("prior-viewer-rules.txt")).unwrap();
    std::fs::write(&resource, "127.0.0.1/32\n").unwrap();
    let classic_identity = encrypted.then(|| {
        use age::secrecy::ExposeSecret;
        let identity = age::x25519::Identity::generate();
        let bytes = encrypt_classic_rule(&identity, MAX_RULE_PROVIDER_FILE_BYTES);
        assert!(bytes.len() > MAX_RULE_PROVIDER_FILE_BYTES);
        std::fs::write(&resource, bytes).unwrap();
        let secret = zeroize::Zeroizing::new(identity.to_string().expose_secret().to_owned());
        queue_rule_provider_identity(&dialogs, Some(secret.as_str()));
        secret
    });
    let grant = selected(owner.credential);
    for wrong_target in [
        json!({"id":id,"expected":expected,"provider":"other"}),
        json!({"id":"9999","expected":expected,"provider":"local"}),
    ] {
        assert!(
            write_with(
                &window,
                owner.credential,
                "profiles",
                json!({"kind":"saveRuleProviderFile","target":wrong_target,"grant":grant}),
            )
            .is_err()
        );
    }
    let save_request = json!({"request":{"requestId":Uuid::new_v4(),"action":{"kind":"profiles",
        "action":{"kind":"saveRuleProviderFile","target":target,"grant":grant}}}});
    let retry = |viewer| invoke_as(&window, WRITE_COMMAND, save_request.clone(), Some(viewer));
    let mut attached = retry(owner.credential).unwrap();
    assert_ne!(attached["reply"]["profile"]["draftRevision"], *expected);
    let resources = invoke_as(
        &window,
        READ_COMMAND,
        json!({"request":{"kind":"profiles","query":{"kind":"resources","id":id}}}),
        Some(owner.credential),
    )
    .unwrap();
    assert_eq!(resources["reply"]["resources"], json!({
        "id": id, "files": [{"kind":"ruleProvider","provider":{"sourceId":id,"name":"local"}}],
    }));
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new()
            .write(true)
            .share_mode(0)
            .open(&resource)
            .unwrap();
    }
    assert!(attach(owner.credential, grant).is_err());
    for _ in 0..64 {
        write_with(
            &window,
            owner.credential,
            "native",
            json!({"kind":"selectFile"}),
        )
        .unwrap();
    }
    assert_eq!(retry(owner.credential).unwrap(), attached);
    assert_eq!(
        background.detach(owner.window, true).disposition,
        DetachDisposition::Detached
    );
    owner = background
        .attach(AttachRequest {
            expected: background.status().window,
            client_id: Uuid::new_v4(),
        })
        .unwrap();
    readiness.opening(owner.credential);
    readiness.opened(owner.credential);
    assert!(retry(owner.credential).is_err());
    std::fs::write(&resource, "192.0.2.1/32\n").unwrap();

    let mut approved = sha(&window, owner.credential)["savedRevision"].clone();
    write_with(
        &window,
        owner.credential,
        "profiles",
        apply(&approved, &approved),
    )
    .unwrap();
    let start = json!({"kind":"setConnection","running":true});
    write_with(&window, owner.credential, "runtime", start.clone()).unwrap();
    let (probe, _) = mpsc::channel();
    let (echo_address, echo) = peer(probe);
    drop(tunnel(address, echo_address));
    let detail = invoke_as(
        &window,
        READ_COMMAND,
        json!({"request":{"kind":"profiles","query":{"kind":"detail","id":id}}}),
        Some(owner.credential),
    )
    .unwrap();
    assert_eq!(detail["reply"]["detail"]["draft"]["content"], document);

    let database = home.path().join("profiles.sqlite3");
    let mut new_key = None;
    let mut abandoned_key = None;
    if let Some(secret) = &classic_identity {
        let old_keys = rule_provider_keys(&database);
        assert_eq!(old_keys.len(), 1);
        let old_key = existing_rule_provider_key(&old_keys[0]);
        assert_rule_provider_key(&old_key, Some(secret.as_str()));
        std::fs::write(&resource, include_bytes!("hybrid-rules.age")).unwrap();
        let rotate_target = json!({
            "id":id, "expected":attached["reply"]["profile"]["draftRevision"], "provider":"local"
        });
        let rotate = |identity| {
            let selected = write_with(
                &window,
                owner.credential,
                "native",
                json!({"kind":"selectRuleProviderFile","target":rotate_target}),
            )
            .unwrap();
            queue_rule_provider_identity(&dialogs, identity);
            write_with(
                &window,
                owner.credential,
                "profiles",
                json!({"kind":"saveRuleProviderFile","target":rotate_target,"grant":selected["reply"]["grant"]}),
            )
        };
        for identity in [Some(CLASSIC_IDENTITY), None] {
            assert_eq!(rotate(identity).unwrap_err()["field"], "ageCredential");
            assert_eq!(sha(&window, owner.credential)["savedRevision"], approved);
            assert_eq!(rule_provider_keys(&database), old_keys);
            drop(tunnel(address, echo_address));
        }
        let classic = secret.parse::<age::x25519::Identity>().unwrap();
        let oversized = encrypt_classic_rule(&classic, MAX_RULE_PROVIDER_FILE_BYTES + 1);
        std::fs::write(&resource, oversized).unwrap();
        assert_eq!(
            rotate(Some(secret.as_str())).unwrap_err()["field"],
            "ruleProviderFile"
        );
        assert_eq!(rule_provider_keys(&database), old_keys);
        assert_eq!(sha(&window, owner.credential)["savedRevision"], approved);
        std::fs::write(&resource, include_bytes!("hybrid-rules.age")).unwrap();
        attached = rotate(Some(HYBRID_IDENTITY)).unwrap();
        let replacement_keys = rule_provider_keys(&database);
        assert_eq!(replacement_keys.len(), 2);
        let hybrid_ref = replacement_keys
            .iter()
            .find(|key| *key != &old_keys[0])
            .unwrap();
        let hybrid = existing_rule_provider_key(hybrid_ref);
        assert_rule_provider_key(&old_key, Some(secret.as_str()));
        assert_rule_provider_key(&hybrid, Some(HYBRID_IDENTITY));
        write_with(
            &window,
            owner.credential,
            "runtime",
            json!({"kind":"setConnection","running":false}),
        )
        .unwrap();
        write_with(&window, owner.credential, "runtime", start.clone()).unwrap();
        drop(tunnel(address, echo_address));

        let pending = sha(&window, owner.credential)["savedRevision"].clone();
        let connection = rusqlite::Connection::open(&database).unwrap();
        connection
            .execute_batch(
                "CREATE TRIGGER reject_rule_apply BEFORE INSERT ON profile_applied_sources
            BEGIN SELECT RAISE(ABORT, 'fixture'); END",
            )
            .unwrap();
        assert!(
            write_with(
                &window,
                owner.credential,
                "profiles",
                apply(&approved, &pending)
            )
            .is_err()
        );
        assert_eq!(rule_provider_keys(&database), replacement_keys);
        assert_eq!(sha(&window, owner.credential)["runningRevision"], approved);
        drop(tunnel(address, echo_address));
        connection
            .execute_batch("DROP TRIGGER reject_rule_apply")
            .unwrap();
        write_with(
            &window,
            owner.credential,
            "profiles",
            apply(&approved, &pending),
        )
        .unwrap();
        approved = pending;
        assert_eq!(rule_provider_keys(&database), [hybrid_ref.clone()]);
        assert_rule_provider_key(&old_key, None);
        drop(tunnel(address, echo_address));
        let persisted = std::fs::read(&database).unwrap();
        for private in [
            secret.as_bytes(),
            HYBRID_IDENTITY.trim().as_bytes(),
            b"127.0.0.1/32",
            b"Private classic rule fixture",
            b"Post-quantum rule provider fixture",
        ] {
            assert!(
                !persisted
                    .windows(private.len())
                    .any(|window| window == private)
            );
        }
        new_key = Some(hybrid);
    }

    let attached_revision = &attached["reply"]["profile"]["draftRevision"];
    let replacement_target = json!({"id":id,"expected":attached_revision,"provider":"local"});
    for bad in [b"not a CIDR\n".to_vec(), vec![b'x'; 1024 * 1024 + 1]] {
        std::fs::write(&resource, bad).unwrap();
        let selected = write_with(
            &window,
            owner.credential,
            "native",
            json!({"kind":"selectRuleProviderFile","target":replacement_target}),
        )
        .unwrap();
        assert!(write_with(&window, owner.credential, "profiles", json!({
            "kind":"saveRuleProviderFile","target":replacement_target,"grant":selected["reply"]["grant"]
        })).is_err());
        assert_eq!(sha(&window, owner.credential)["savedRevision"], approved);
    }

    let edited = document.replace("never-read.txt", "new-unapproved.txt");
    let changed_draft = json!({"format":"yaml","label":"Local rules","content":edited,"resources":detail["reply"]["detail"]["draft"]["resources"]});
    write_with(
        &window,
        owner.credential,
        "profiles",
        json!({"kind":"saveDraft","id":id,"expected":attached_revision,"draft":changed_draft}),
    )
    .unwrap();
    let pending = sha(&window, owner.credential)["savedRevision"].clone();
    assert_eq!(
        write_with(
            &window,
            owner.credential,
            "profiles",
            apply(&approved, &pending)
        )
        .unwrap_err()["field"],
        "resources"
    );
    assert_eq!(sha(&window, owner.credential)["runningRevision"], approved);
    drop(tunnel(address, echo_address));
    if encrypted {
        let orphan = TestSecret::new(CLASSIC_IDENTITY);
        rusqlite::Connection::open(&database)
            .unwrap()
            .execute(
                "INSERT INTO rule_provider_credentials (reference) VALUES (?1)",
                [orphan.reference.0.to_string()],
            )
            .unwrap();
        abandoned_key = Some(orphan);
    }
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service, background, readiness));
    let (_app, window, service, _, _, owner) = open();
    if let (Some(live), Some(orphan)) = (&new_key, &abandoned_key) {
        assert_rule_provider_key(live, Some(HYBRID_IDENTITY));
        assert_rule_provider_key(orphan, None);
        assert_eq!(
            rule_provider_keys(&database),
            [live.reference.0.to_string()]
        );
    }
    write_with(&window, owner.credential, "runtime", start).unwrap();
    drop(tunnel(address, echo_address));
    let detail = invoke_as(
        &window,
        READ_COMMAND,
        json!({"request":{"kind":"profiles","query":{"kind":"detail","id":id}}}),
        Some(owner.credential),
    )
    .unwrap();
    assert_eq!(detail["reply"]["detail"]["draft"]["content"], edited);
    block_on(service.shutdown()).unwrap();
    echo.abort();
}

fn encrypt_classic_rule(identity: &age::x25519::Identity, plaintext_size: usize) -> Vec<u8> {
    use std::io::Write;

    let recipient = identity.to_public();
    let encryptor =
        age::Encryptor::with_recipients([&recipient as &dyn age::Recipient].into_iter()).unwrap();
    let mut ciphertext = Vec::new();
    let mut writer = encryptor.wrap_output(&mut ciphertext).unwrap();
    let prefix = b"127.0.0.1/32\n# Private classic rule fixture ";
    let mut plaintext = vec![b'a'; plaintext_size];
    plaintext[..prefix.len()].copy_from_slice(prefix);
    writer.write_all(&plaintext).unwrap();
    writer.finish().unwrap();
    ciphertext
}

fn queue_rule_provider_identity(dialog: &TestDialogs, identity: Option<&str>) {
    dialog.selections.lock().unwrap().push_back((
        0,
        identity.map(|key| ImportIdentity::New(zeroize::Zeroizing::new(key.to_owned()))),
    ));
}

fn rule_provider_keys(database: &Path) -> Vec<String> {
    let connection = rusqlite::Connection::open(database).unwrap();
    let mut query = connection
        .prepare("SELECT reference FROM rule_provider_credentials ORDER BY reference")
        .unwrap();
    query
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn existing_rule_provider_key(reference: &str) -> TestSecret {
    TestSecret {
        reference: CredentialRef(Uuid::parse_str(reference).unwrap()),
        entry: keyring::Entry::new("FlClashX.Profile", reference).unwrap(),
    }
}

fn assert_rule_provider_key(secret: &TestSecret, expected: Option<&str>) {
    let _vault = flclash_tauri::lock_windows_profile_vault().unwrap();
    match expected {
        Some(value) => assert!(secret.entry.get_password().is_ok_and(|key| key == value)),
        None => assert!(matches!(
            secret.entry.get_password(),
            Err(keyring::Error::NoEntry)
        )),
    }
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn shared_user_agent_reaches_core_providers_on_start_live_apply_and_restart() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let mixed = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = mixed.local_addr().unwrap().port();
    drop(mixed);

    let origin = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let address = origin.local_addr().unwrap();
    let (headers, observed) = mpsc::channel();
    let server = spawn(async move {
        while let Ok((mut stream, _)) = origin.accept().await {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
                assert!(request.len() < 8192);
            }
            let request = std::str::from_utf8(&request).unwrap();
            let mut lines = request.lines();
            let path = lines.next().unwrap().split_whitespace().nth(1).unwrap();
            let agent = lines
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("user-agent")
                        .then_some(value.trim())
                })
                .unwrap();
            if headers.send((path.to_owned(), agent.to_owned())).is_err() {
                break;
            }
            let body = if path == "/rules" {
                "fixture.test\n"
            } else {
                "proxies: [{name: remote, type: socks5, server: 127.0.0.1, port: 1080}]\n"
            };
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    let document = |path| {
        format!(
            "mixed-port: {port}\nglobal-ua: Authored/1\n\
             proxy-providers:\n  fixture: {{type: http, url: 'http://{address}/{path}', interval: 3600}}\n\
             rule-providers:\n  explicit: {{type: http, behavior: domain, format: text, url: 'http://{address}/rules', interval: 3600, header: {{uSeR-aGeNt: [Per-Provider/1]}}}}\n\
             rules: ['RULE-SET,explicit,DIRECT', 'MATCH,DIRECT']\n"
        )
    };
    let boot = document("boot");
    let local = home.path().join("profile.yaml");
    std::fs::write(&local, &boot).unwrap();
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let config =
        || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    let save_agent = |request, agent| {
        let settings = read(&window, "settings", json!({"kind":"get"})).unwrap();
        let expected = settings["settings"]["revision"].clone();
        write(&window, request, "settings", json!({
            "kind":"save","expected":expected,"patch":{"network":{"subscriptionUserAgent":agent}}
        })).unwrap();
    };
    let custom = |value| json!({"kind":"custom","value":value});
    let start = json!({"kind":"setConnection","running":true});
    save_agent(1330, custom("Shared/1"));
    write(&window, 1331, "runtime", start.clone()).unwrap();

    let mut boot_headers = std::collections::BTreeMap::new();
    while boot_headers.len() < 2 {
        let (path, agent) = observed
            .recv_timeout(WAIT)
            .expect("initial Provider requests");
        boot_headers.insert(path, agent);
    }
    assert_eq!(boot_headers["/boot"], "Shared/1");
    assert_eq!(boot_headers["/rules"], "Per-Provider/1");
    assert_eq!(std::fs::read_to_string(&local).unwrap(), boot);

    let live = document("live");
    let imported = write(
        &window,
        1332,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"text","content":live}]
        }),
    )
    .unwrap();
    let id = &imported["reply"]["results"][0]["profile"]["id"];
    write(
        &window,
        1333,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    save_agent(1334, custom("Shared/2"));
    let revision = config();
    write(&window, 1335, "profiles", json!({
        "kind":"apply","expected":revision["runningRevision"],"revision":revision["savedRevision"]
    })).unwrap();
    let expect_live = |expected| loop {
        let (path, agent) = observed.recv_timeout(WAIT).expect("live Provider request");
        if path == "/live" {
            assert_eq!(agent, expected);
            break;
        }
    };
    expect_live("Shared/2");
    let detail = read(&window, "profiles", json!({"kind":"detail","id":id})).unwrap();
    assert_eq!(detail["reply"]["detail"]["draft"]["content"], live);

    save_agent(1336, json!({"kind":"default"}));
    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    while observed.try_recv().is_ok() {}
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let settings = read(&window, "settings", json!({"kind":"get"})).unwrap();
    assert_eq!(
        settings["settings"]["network"]["subscriptionUserAgent"]["kind"],
        "default"
    );
    write(&window, 1337, "runtime", start).unwrap();
    expect_live("FlClashX");
    assert_eq!(
        read(&window, "profiles", json!({"kind":"detail","id":id})).unwrap(),
        detail
    );
    block_on(service.shutdown()).unwrap();
    server.abort();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn invalid_primary_subscription_keeps_the_healthy_source_forwarding() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let proxy = reservation.local_addr().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let imported = write(
        &window,
        1420,
        "profiles",
        json!({"kind":"import","items":[
            {"kind":"text","content":format!("mixed-port: {}\nrules: ['MATCH,DIRECT']", proxy.port())},
            {"kind":"text","content":"proxy-groups: [{name: Broken, type: select, proxies: [MISSING]}]\nrules: ['MATCH,Broken']"}
        ]}),
    )
    .unwrap();
    let healthy = &imported["reply"]["results"][0]["profile"]["id"];
    let broken = &imported["reply"]["results"][1]["profile"]["id"];
    assert!(healthy.is_string() && broken.is_string(), "{imported}");
    write(
        &window,
        1421,
        "profiles",
        json!({"kind":"setEnabled","ids":[broken, healthy]}),
    )
    .unwrap();
    let snapshot = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    let revision = &snapshot["state"]["config"]["savedRevision"];
    write(
        &window,
        1422,
        "profiles",
        json!({"kind":"apply","revision":revision,"expected":revision}),
    )
    .unwrap();

    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(reservation);
    let exercise = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        for id in [1423, 1425] {
            write(
                &window,
                id,
                "runtime",
                json!({"kind":"setConnection","running":true}),
            )
            .unwrap();
            let snapshot = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
            let config = &snapshot["state"]["config"];
            let receipt = &config["latestApply"];
            assert_eq!(snapshot["state"]["phase"]["kind"], "running");
            assert_eq!(config["primaryProfile"], *broken);
            assert_eq!(config["activeSourceIds"], json!([healthy]));
            assert_eq!(receipt["savedRevision"], *revision);
            assert_eq!(config["runningRevision"], *revision);
            assert!(receipt["issues"].as_array().unwrap().iter().any(|issue| {
                issue["profile_id"] == *broken && issue["code"] == "validation_failed"
            }));
            drop(tunnel(proxy, target));
            write(
                &window,
                id + 1,
                "runtime",
                json!({"kind":"setConnection","running":false}),
            )
            .unwrap();
            assert!(TcpStream::connect_timeout(&proxy, WAIT).is_err());
        }
    }));
    let stopped = block_on(service.shutdown());
    echo.abort();
    stopped.unwrap();
    exercise.unwrap();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn live_apply_commits_new_relay_and_rolls_back_a_failed_receipt() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().join("unused-profile"),
        selections: Default::default(),
    });
    let listeners: Vec<_> = (0..3)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let addresses: Vec<_> = listeners
        .iter()
        .map(|listener| listener.local_addr().unwrap())
        .collect();
    let [old, new, rejected] = addresses.as_slice() else {
        unreachable!()
    };
    drop(listeners);
    let document =
        |address: &SocketAddr| format!("mixed-port: {}\nrules: ['MATCH,DIRECT']\n", address.port());
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    let config =
        || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    let imported = write(
        &window,
        1301,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"text","content":document(old)}]
        }),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    let mut draft = profile["draftRevision"].clone();
    write(
        &window,
        1302,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let before = config()["savedRevision"].clone();
    let apply = |expected: &Value, revision: &Value| {
        json!({
            "kind":"apply","expected":expected,"revision":revision
        })
    };
    write(&window, 1303, "profiles", apply(&before, &before)).unwrap();
    let start = json!({"kind":"setConnection","running":true});
    write(&window, 1304, "runtime", start.clone()).unwrap();
    drop(tunnel(*old, target));

    let mut save =
        |request, content| {
            let saved = write(&window, request, "profiles", json!({
            "kind":"saveDraft","id":id,"expected":draft,
            "draft":{"format":"yaml","label":"Live fixture","content":content,"resources":[]}
        })).unwrap();
            draft = saved["reply"]["profile"]["draftRevision"].clone();
            config()["savedRevision"].clone()
        };
    let after = save(1305, document(new));
    let approved = write(&window, 1306, "profiles", apply(&before, &after)).unwrap();
    assert_eq!(approved["reply"]["receipt"]["runningRevision"], after);
    assert_eq!(config()["runningRevision"], after);
    drop(tunnel(*new, target));
    assert!(TcpStream::connect(old).is_err());
    assert_eq!(
        write(&window, 1306, "profiles", apply(&before, &after)).unwrap(),
        approved
    );

    let pending = save(1307, document(rejected));
    let sqlite = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    sqlite.execute_batch("CREATE TRIGGER fail_apply BEFORE UPDATE OF applied_revision ON profile_config_versions BEGIN SELECT RAISE(ABORT, 'fixture'); END;").unwrap();
    assert!(write(&window, 1308, "profiles", apply(&after, &pending)).is_err());
    assert_eq!(config()["runningRevision"], after);
    drop(tunnel(*new, target));
    assert!(TcpStream::connect(rejected).is_err());
    sqlite.execute_batch("DROP TRIGGER fail_apply").unwrap();
    drop(sqlite);

    let invalid = save(1309, format!("{}\nmode: bogus", document(rejected)));
    let error = write(&window, 1310, "profiles", apply(&after, &invalid)).unwrap_err();
    assert_eq!(error["code"], "validation_failed");
    assert_eq!(config()["runningRevision"], after);
    drop(tunnel(*new, target));

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let boot = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(
        boot["state"]["config"]["latestApply"]["savedRevision"],
        after
    );
    assert!(boot["state"]["config"]["runningRevision"].is_null());
    write(&window, 1311, "runtime", start).unwrap();
    drop(tunnel(*new, target));
    block_on(service.shutdown()).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn disconnect_during_live_provider_fetch_keeps_the_approved_revision() {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let listeners: Vec<_> = (0..2)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let old = listeners[0].local_addr().unwrap();
    let pending = listeners[1].local_addr().unwrap();
    drop(listeners);

    let origin = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}/rules", origin.local_addr().unwrap());
    let (fetching, fetch) = mpsc::channel();
    let origin = spawn(async move {
        let (mut stream, _) = origin.accept().await.unwrap();
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(stream.read_u8().await.unwrap());
            assert!(request.len() < 8192);
        }
        assert!(request.starts_with(b"GET /rules "));
        fetching.send(()).unwrap();
        assert_eq!(stream.read(&mut [0]).await.unwrap_or(0), 0);
    });

    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let imports = write(&window, 1320, "profiles", json!({
        "kind":"import", "items":[
            {"kind":"text","content":format!("mixed-port: {}\nrules: ['MATCH,DIRECT']",old.port())},
            {"kind":"text","content":format!(
                "mixed-port: {}\nrule-providers:\n  fixture: {{type: http, behavior: domain, format: text, url: '{url}', interval: 3600}}\nrules: ['RULE-SET,fixture,DIRECT', 'MATCH,DIRECT']",
                pending.port()
            )}
        ]
    })).unwrap();
    let results = imports["reply"]["results"].as_array().unwrap();
    let first = &results[0]["profile"]["id"];
    let second = &results[1]["profile"]["id"];
    assert!(first.is_string() && second.is_string());
    let config =
        || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    let connection = |running| json!({"kind":"setConnection","running":running});
    let apply = |expected: &Value, revision: &Value| json!({"kind":"apply","expected":expected,"revision":revision});
    write(
        &window,
        1321,
        "profiles",
        json!({"kind":"setEnabled","ids":[first]}),
    )
    .unwrap();
    let approved = config()["savedRevision"].clone();
    write(&window, 1322, "profiles", apply(&approved, &approved)).unwrap();
    write(&window, 1323, "runtime", connection(true)).unwrap();

    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(tunnel(old, target));
    let background = service.background();
    let owner = background
        .attach(AttachRequest {
            expected: background.status().window,
            client_id: Uuid::new_v4(),
        })
        .unwrap()
        .core_pid
        .unwrap();
    let process = unsafe { OpenProcess(PROCESS_TERMINATE, 0, owner) };
    assert!(!process.is_null());
    let process = unsafe { OwnedHandle::from_raw_handle(process) };

    write(
        &window,
        1324,
        "profiles",
        json!({"kind":"setEnabled","ids":[second]}),
    )
    .unwrap();
    let draft = config()["savedRevision"].clone();
    let unavailable = std::thread::scope(|scope| {
        let terminate = scope.spawn(move || {
            fetch
                .recv_timeout(Duration::from_secs(12))
                .expect("live provider fetch");
            assert_ne!(unsafe { TerminateProcess(process.as_raw_handle(), 109) }, 0);
        });
        let error = write(&window, 1325, "profiles", apply(&approved, &draft)).unwrap_err();
        terminate.join().unwrap();
        error
    });
    assert_eq!(unavailable["code"], "network_unavailable");
    assert_eq!(unavailable["retryable"], true);
    assert_eq!(config()["latestApply"]["savedRevision"], approved);

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let rebooted = invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap();
    assert_eq!(
        rebooted["state"]["config"]["latestApply"]["savedRevision"],
        approved
    );
    assert_eq!(rebooted["state"]["config"]["savedRevision"], draft);
    write(&window, 1326, "runtime", connection(true)).unwrap();
    drop(tunnel(old, target));
    assert!(TcpStream::connect(pending).is_err());
    block_on(service.shutdown()).unwrap();
    block_on(origin).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn protected_draft_applies_ciphertext_and_reopens_without_plaintext_storage() {
    use age::armor::{ArmoredWriter, Format};
    use age::secrecy::ExposeSecret;

    fn encrypt(recipient: &age::x25519::Recipient, yaml: &str) -> String {
        let armor = ArmoredWriter::wrap_output(Vec::new(), Format::AsciiArmor).unwrap();
        let encryptor =
            age::Encryptor::with_recipients(std::iter::once(recipient as &dyn age::Recipient))
                .unwrap();
        let mut writer = encryptor.wrap_output(armor).unwrap();
        writer.write_all(yaml.as_bytes()).unwrap();
        String::from_utf8(writer.finish().unwrap().finish().unwrap()).unwrap()
    }

    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let private = age::x25519::Identity::generate();
    let public = private.to_public();
    let identity = TestSecret::new(private.to_string().expose_secret());
    let path = home.path().join("protected.age");
    let ports: Vec<_> = (0..2)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let old = ports[0].local_addr().unwrap();
    let next = ports[1].local_addr().unwrap();
    drop(ports);
    let original = encrypt(
        &public,
        &format!("mixed-port: {}\nrules: ['MATCH,DIRECT']", old.port()),
    );
    let plain = format!("mixed-port: {}\nrules: ['MATCH,DIRECT']", next.port());
    let edited = encrypt(&public, &plain);
    std::fs::write(&path, &original).unwrap();
    let dialogs = Arc::new(TestDialogs {
        path,
        selections: Mutex::new(
            [(
                0,
                Some(ImportIdentity::Existing(identity.reference.clone())),
            )]
            .into(),
        ),
    });
    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let file = write(&window, 1340, "native", json!({"kind":"selectFile"})).unwrap();
    let imported = write(
        &window,
        1341,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"file","grant":file["reply"]["grant"]}]
        }),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    let base = &profile["draftRevision"];
    assert!(id.is_string());
    write(
        &window,
        1342,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let config =
        || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    let apply = |expected: &Value, revision: &Value| json!({"kind":"apply","expected":expected,"revision":revision});
    let approved = config()["savedRevision"].clone();
    write(&window, 1343, "profiles", apply(&approved, &approved)).unwrap();
    let on = json!({"kind":"setConnection","running":true});
    write(&window, 1344, "runtime", on.clone()).unwrap();
    let (probe, _) = mpsc::channel();
    let (target, echo) = peer(probe);
    drop(tunnel(old, target));

    let save = write(
        &window,
        1345,
        "profiles",
        json!({
            "kind":"saveDraft", "id":id, "expected":base,
            "draft":{"label":"Protected fixture","format":"yaml","content":edited,"resources":[]}
        }),
    )
    .unwrap();
    let draft = config()["savedRevision"].clone();
    let rotated = age::x25519::Identity::generate();
    let rotated_identity = TestSecret::new(rotated.to_string().expose_secret());
    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    db.execute(
        "UPDATE profile_cache SET credential = ?1",
        [serde_json::to_string(&rotated_identity.reference).unwrap()],
    )
    .unwrap();
    drop(db);
    write(&window, 1346, "profiles", apply(&approved, &draft)).unwrap();
    assert_eq!(config()["runningRevision"], draft);
    drop(tunnel(next, target));
    assert!(TcpStream::connect(old).is_err());

    let db = rusqlite::Connection::open(home.path().join("profiles.sqlite3")).unwrap();
    for sql in [
        "SELECT content FROM profile_drafts",
        "SELECT draft_content FROM profile_applied_sources",
    ] {
        let content: String = db.query_row(sql, [], |row| row.get(0)).unwrap();
        assert_eq!(content.trim(), edited.trim());
    }
    drop(db);
    assert!(!home.path().join("core/config.yaml").exists());
    write(
        &window,
        1347,
        "profiles",
        json!({
            "kind":"saveDraft", "id":id, "expected":save["reply"]["profile"]["draftRevision"],
            "draft":{"label":"Protected fixture","format":"yaml","content":"mode: global","resources":[]}
        }),
    )
    .unwrap();
    let plaintext_revision = config()["savedRevision"].clone();
    let error = write(
        &window,
        1349,
        "profiles",
        apply(&draft, &plaintext_revision),
    )
    .unwrap_err();
    assert_eq!(error["field"], "ageCredential");
    assert_eq!(config()["runningRevision"], draft);

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    write(&window, 1348, "runtime", on).unwrap();
    drop(tunnel(next, target));
    block_on(service.shutdown()).unwrap();
    echo.abort();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn authored_http_provider_is_validated_and_applied_to_a_live_session() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let ports: Vec<_> = (0..2)
        .map(|_| TcpListener::bind("127.0.0.1:0").unwrap())
        .collect();
    let old = ports[0].local_addr().unwrap();
    let next = ports[1].local_addr().unwrap();
    drop(ports);
    let feed = block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}/rules", feed.local_addr().unwrap());
    let (received, requests) = mpsc::channel();
    let peer = spawn(async move {
        while let Ok((mut stream, _)) = feed.accept().await {
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
                assert!(request.len() < 8192);
            }
            assert!(request.starts_with(b"GET /rules "));
            let rules = b"qa.invalid\n";
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                rules.len()
            );
            stream.write_all(header.as_bytes()).await.unwrap();
            stream.write_all(rules).await.unwrap();
            received.send(()).unwrap();
        }
    });
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    let initial = format!("mixed-port: {}\nrules: ['MATCH,DIRECT']", old.port());
    let imported = write(
        &window,
        1360,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"text","content":initial}]
        }),
    )
    .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    write(
        &window,
        1361,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    let config =
        || invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"].clone();
    let apply = |expected: &Value, revision: &Value| json!({"kind":"apply","expected":expected,"revision":revision});
    let before = config()["savedRevision"].clone();
    write(&window, 1362, "profiles", apply(&before, &before)).unwrap();
    write(
        &window,
        1363,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();
    let document = |provider: &str| {
        format!(
            "mixed-port: {}\nrule-providers:\n  draft-feed: {provider}\nrules: ['RULE-SET,draft-feed,DIRECT','MATCH,DIRECT']",
            next.port()
        )
    };
    let save = |request, expected: &Value, content: String| {
        write(&window, request, "profiles", json!({
        "kind":"saveDraft","id":id,"expected":expected,
        "draft":{"label":"Provider fixture","format":"yaml","content":content,"resources":[]}
    })).unwrap()
    };
    let allowed =
        format!("{{type: http, behavior: domain, format: text, url: '{url}', interval: 3600}}");
    let accepted = save(1364, &profile["draftRevision"], document(&allowed));
    let approved = config()["savedRevision"].clone();
    write(&window, 1365, "profiles", apply(&before, &approved)).unwrap();
    requests.recv_timeout(WAIT).unwrap();

    let (probe, _) = mpsc::channel();
    let (target, echo) = super::peer(probe);
    drop(tunnel(next, target));
    assert!(TcpStream::connect(old).is_err());
    let file = "{type: file, behavior: domain, format: text, path: 'ungranted.txt'}";
    save(
        1366,
        &accepted["reply"]["profile"]["draftRevision"],
        document(file),
    );
    let rejected = config()["savedRevision"].clone();
    let error = write(&window, 1367, "profiles", apply(&approved, &rejected)).unwrap_err();
    assert_eq!(error["field"], "resources");
    assert_eq!(config()["runningRevision"], approved);
    drop(tunnel(next, target));
    block_on(service.shutdown()).unwrap();
    peer.abort();
    echo.abort();
}

#[test]
#[ignore = "requires the verified packaged Core sidecar"]
fn stopped_authored_inline_rules_reopen_and_route_without_an_external_resource() {
    let core = PathBuf::from(std::env::var_os("FLCLASH_TEST_CORE").expect("verified Core"));
    let home = tempfile::tempdir().unwrap();
    let dialogs = Arc::new(TestDialogs {
        path: home.path().into(),
        selections: Default::default(),
    });
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let local = reservation.local_addr().unwrap();
    drop(reservation);
    let (probe, _) = mpsc::channel();
    let (target, echo) = super::peer(probe);

    let (app, window, service) =
        profile_window_with_core(home.path(), core.clone(), dialogs.clone());
    let import = write(
        &window,
        1370,
        "profiles",
        json!({
            "kind":"import","items":[{"kind":"text","content":"rules: ['MATCH,REJECT']"}],
        }),
    )
    .unwrap();
    let profile = &import["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    write(
        &window,
        1371,
        "profiles",
        json!({"kind":"setEnabled","ids":[id]}),
    )
    .unwrap();
    write(&window, 1372, "profiles", json!({
        "kind":"saveDraft","id":id,"expected":profile["draftRevision"],
        "draft":{"label":"Offline rules","format":"yaml","resources":[],"content":format!(
            "mixed-port: {}\nrule-providers:\n  local: {{ type: inline, behavior: ipcidr, payload: [127.0.0.1/32] }}\nrules: ['RULE-SET,local,DIRECT','MATCH,REJECT']",
            local.port()
        )},
    })).unwrap();
    let next =
        invoke(&window, SNAPSHOT_COMMAND, json!({})).unwrap()["state"]["config"]["savedRevision"]
            .clone();
    let result = write(
        &window,
        1373,
        "profiles",
        json!({"kind":"apply","expected":next,"revision":next}),
    );
    assert_eq!(result.unwrap()["reply"]["receipt"]["effect"], "draftOnly");
    assert!(TcpStream::connect(local).is_err());

    block_on(service.shutdown()).unwrap();
    window.destroy().unwrap();
    drop((window, app, service));
    let (_app, window, service) = profile_window_with_core(home.path(), core, dialogs);
    write(
        &window,
        1374,
        "runtime",
        json!({"kind":"setConnection","running":true}),
    )
    .unwrap();
    drop(tunnel(local, target));
    block_on(service.shutdown()).unwrap();
    echo.abort();
}
