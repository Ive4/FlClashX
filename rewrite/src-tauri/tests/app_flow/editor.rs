use super::*;
use flclash_contracts::wire::ProfileQuery;
use flclash_desktop_host::AttachmentCredential;
use std::sync::Mutex;
use tokio::sync::oneshot;

type PendingDetail = (mpsc::Sender<()>, oneshot::Receiver<()>);

struct PausedProfileRead {
    service: DesktopService,
    pause: Mutex<Option<PendingDetail>>,
}

#[async_trait::async_trait]
impl AppCommandService for PausedProfileRead {
    async fn snapshot(&self) -> Result<AppSnapshot, AppError> {
        self.service.snapshot().await
    }

    async fn read(&self, request: ReadRequest) -> Result<ReadReply, AppError> {
        if matches!(
            request,
            ReadRequest::Profiles {
                query: ProfileQuery::Detail { .. }
            }
        ) {
            let pending = self.pause.lock().unwrap().take();
            if let Some((entered, resume)) = pending {
                entered.send(()).unwrap();
                resume.await.unwrap();
            }
        }
        self.service.read(request).await
    }

    async fn write(&self, request: WriteRequest) -> Result<WriteReply, AppError> {
        self.service.write(request).await
    }

    async fn write_attached(
        &self,
        request: WriteRequest,
        viewer: AttachmentCredential,
    ) -> Result<WriteReply, AppError> {
        self.service.write_attached(request, viewer).await
    }
}

struct Viewer<'a> {
    window: &'a WebviewWindow<MockRuntime>,
    credential: AttachmentCredential,
    page: Uuid,
}

impl Viewer<'_> {
    fn read(&self, family: &str, query: Value) -> Result<Value, Value> {
        invoke_as_page(
            self.window,
            READ_COMMAND,
            json!({"request":{"kind":family,"query":query}}),
            Some(self.credential),
            Some(self.page),
        )
    }

    fn write(&self, id: Uuid, family: &str, action: Value) -> Result<Value, Value> {
        invoke_as_page(
            self.window,
            WRITE_COMMAND,
            json!({"request":{"requestId":id,"action":{"kind":family,"action":action}}}),
            Some(self.credential),
            Some(self.page),
        )
    }

    fn query(
        &self,
        document: Uuid,
        version: u32,
        generation: u32,
        offset: u32,
    ) -> Result<Value, Value> {
        self.read(
            "editor",
            json!({
                "kind":"matchingBracket","document":document,"version":version,
                "offset":offset,"generation":generation,
            }),
        )
    }
}

fn utf16_prefix(text: &str, before: char) -> u32 {
    text[..text.find(before).unwrap()].encode_utf16().count() as u32
}

#[test]
fn registered_profile_editor_fences_utf16_versions_editors_and_reopened_windows() {
    let home = tempfile::tempdir().unwrap();
    let service = block_on(async {
        DesktopService::open(home.path().join("unused-core"), home.path().into(), false)
    })
    .unwrap();
    let background = service.background();
    let readiness = ViewerReadiness::default();
    let backend = Arc::new(PausedProfileRead {
        service,
        pause: Mutex::default(),
    });
    let app = register_app_commands(
        mock_builder()
            .manage(background.clone())
            .manage(readiness.clone()),
        backend.clone(),
    )
    .build(mock_context(noop_assets()))
    .unwrap();
    let window = WebviewWindowBuilder::new(&app, "main", Default::default())
        .build()
        .unwrap();
    let attach = || {
        let session = background
            .attach(AttachRequest {
                expected: background.status().window,
                client_id: Uuid::new_v4(),
            })
            .unwrap();
        readiness.opening(session.credential);
        readiness.opened(session.credential);
        session
    };
    let first = attach();
    let old_page = Uuid::new_v4();
    let previous = readiness.editor_navigation(Some(first.credential)).unwrap();
    assert!(previous.attest(old_page));
    let old = Viewer {
        window: &window,
        credential: first.credential,
        page: old_page,
    };
    let imported = old
        .write(
            Uuid::new_v4(),
            "profiles",
            json!({
                "kind":"import","items":[{"kind":"text","content":"mode: rule"}],
            }),
        )
        .unwrap();
    let profile = &imported["reply"]["results"][0]["profile"];
    let id = &profile["id"];
    let detail = old
        .read("profiles", json!({"kind":"detail","id":id}))
        .unwrap();
    let mut draft = detail["reply"]["detail"]["draft"].clone();
    let seed = "\u{feff}# 🦀\r\nmode: rule\r\nproxy-groups: [ ]\r\nrules:\r\n  - MATCH,DIRECT\r\n";
    draft["content"] = json!(seed);
    let save =
        json!({"kind":"saveDraft","id":id,"expected":profile["draftRevision"],"draft":draft});
    let save_id = Uuid::new_v4();
    let saved = old.write(save_id, "profiles", save.clone()).unwrap();
    assert_eq!(saved["reply"]["kind"], "saveDraft");
    assert_eq!(old.write(save_id, "profiles", save.clone()).unwrap(), saved);
    assert_eq!(
        old.write(Uuid::new_v4(), "profiles", save).unwrap_err()["code"],
        "version_conflict"
    );
    assert_eq!(
        old.read("profiles", json!({"kind":"detail","id":id}))
            .unwrap()["reply"]["detail"]["draft"]["content"],
        seed
    );

    let open = json!({"kind":"open","id":id,"expected":saved["reply"]["profile"]["draftRevision"]});
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    for editor in [a, b] {
        assert_eq!(
            old.write(editor, "editor", open.clone()).unwrap()["reply"],
            json!({
                "kind":"opened","document":editor,"version":0,
            })
        );
    }
    let normalized = seed.replace("\r\n", "\n");
    let start = utf16_prefix(&normalized, '[');
    let emoji = utf16_prefix(&normalized, '🦀');
    let read_index = |kind: &str, version, generation, fields: Value| {
        let mut query = json!({"kind":kind,"document":a,"version":version,"generation":generation});
        query
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        old.read("editor", query)
            .map(|value| value["reply"].clone())
    };
    let viewport = json!({"firstLine":3,"lineCount":2,"tabSize":2});
    assert_eq!(
        read_index("folds", 0, 1, viewport.clone()).unwrap(),
        json!({
            "kind":"folds","document":a,"version":0,"generation":1,
            "folds":[{"startLine":3,"endLine":4}],
        })
    );
    assert_eq!(
        read_index("guides", 0, 1, viewport.clone()).unwrap()["guides"],
        json!([{"startLine":3,"endLine":5,"indentLevel":0,"leadingSpaces":0}])
    );
    assert_eq!(
        read_index("wordCompletions", 0, 1, json!({"prefix":"ru"})).unwrap()["words"],
        json!(["rule", "rules"])
    );
    assert_eq!(
        read_index("sameText", 0, 1, json!({"start":0,"end":0,"text":""})).unwrap()["same"],
        true
    );
    assert_eq!(
        read_index("folds", 0, 1, viewport.clone()).unwrap_err()["code"],
        "stale_session"
    );
    assert_eq!(
        read_index(
            "guides",
            0,
            2,
            json!({"firstLine":3,"lineCount":1025,"tabSize":2})
        )
        .unwrap_err()["code"],
        "validation_failed"
    );
    assert_eq!(
        read_index("guides", 0, 2, viewport.clone()).unwrap()["guides"][0]["endLine"],
        5
    );
    assert_eq!(
        old.query(a, 0, 1, start).unwrap()["reply"]["offset"],
        start + 2
    );
    assert_eq!(
        old.query(a, 0, 1, start).unwrap_err()["code"],
        "stale_session"
    );
    let replace = |from: u32, to: u32, text: &str| {
        json!({
            "kind":"replace","document":a,"version":0,"start":from,"end":to,"text":text,
        })
    };
    assert_eq!(
        old.write(Uuid::new_v4(), "editor", replace(emoji + 1, emoji + 1, "x"))
            .unwrap_err()["code"],
        "validation_failed"
    );
    {
        let oversized = "x".repeat(flclash_config_data::MAX_PROFILE_BYTES + 1);
        assert_eq!(
            old.write(
                Uuid::new_v4(),
                "editor",
                replace(start + 1, start + 2, &oversized)
            )
            .unwrap_err()["code"],
            "validation_failed"
        );
        assert_eq!(
            old.query(a, 0, 2, start).unwrap()["reply"]["offset"],
            start + 2
        );
    }
    let edit = replace(start + 1, start + 2, "🧪\r\n");
    assert_eq!(
        old.write(Uuid::new_v4(), "editor", edit.clone()).unwrap()["reply"]["version"],
        1
    );
    assert_eq!(
        old.write(Uuid::new_v4(), "editor", edit).unwrap_err()["code"],
        "version_conflict"
    );
    assert_eq!(
        old.query(a, 0, 2, start).unwrap_err()["code"],
        "version_conflict"
    );
    assert_eq!(
        old.query(a, 1, 3, start).unwrap()["reply"]["offset"],
        start + 4
    );
    assert_eq!(
        read_index("wordCompletions", 0, 2, json!({"prefix":"ru"})).unwrap_err()["code"],
        "version_conflict"
    );
    assert_eq!(
        read_index("sameText", 1, 2, json!({"start":0,"end":0,"text":""})).unwrap()["same"],
        false
    );
    assert_eq!(
        read_index(
            "sameText",
            1,
            3,
            json!({"start":start + 2,"end":start + 4,"text":" "})
        )
        .unwrap_err()["code"],
        "validation_failed"
    );
    assert_eq!(
        read_index(
            "sameText",
            1,
            3,
            json!({"start":start + 1,"end":start + 4,"text":" "})
        )
        .unwrap()["same"],
        true
    );
    assert_eq!(
        old.query(b, 0, 1, start).unwrap()["reply"]["offset"],
        start + 2
    );
    old.write(
        Uuid::new_v4(),
        "editor",
        json!({"kind":"release","document":a}),
    )
    .unwrap();
    assert_eq!(
        old.query(a, 1, 4, start).unwrap_err()["code"],
        "stale_session"
    );
    assert_eq!(
        read_index("folds", 1, 2, viewport).unwrap_err()["code"],
        "stale_session"
    );
    assert_eq!(
        old.query(b, 0, 2, start).unwrap()["reply"]["offset"],
        start + 2
    );

    let (enter, entered) = mpsc::channel();
    let (resume, resumed) = oneshot::channel();
    *backend.pause.lock().unwrap() = Some((enter, resumed));
    let cancelled_id = Uuid::new_v4();
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| old.write(cancelled_id, "editor", open.clone()));
        entered.recv_timeout(WAIT).unwrap();
        old.write(
            Uuid::new_v4(),
            "editor",
            json!({"kind":"release","document":cancelled_id}),
        )
        .unwrap();
        resume.send(()).unwrap();
        assert_eq!(
            pending.join().unwrap().unwrap_err()["code"],
            "stale_session"
        );
        assert_eq!(
            old.query(cancelled_id, 0, 1, start).unwrap_err()["code"],
            "stale_session"
        );
        assert_eq!(
            old.write(cancelled_id, "editor", open.clone()).unwrap_err()["code"],
            "stale_session"
        );
    });

    let (enter, entered) = mpsc::channel();
    let (resume, resumed) = oneshot::channel();
    *backend.pause.lock().unwrap() = Some((enter, resumed));
    let pending_id = Uuid::new_v4();
    std::thread::scope(|scope| {
        let pending = scope.spawn(|| old.write(pending_id, "editor", open.clone()));
        entered.recv_timeout(WAIT).unwrap();
        readiness.editor_navigation_started(Some(first.credential));
        assert!(!previous.attest(old_page));
        let next = readiness.editor_navigation(Some(first.credential)).unwrap();
        assert!(!next.attest(old_page));
        let reloaded_page = Uuid::new_v4();
        assert!(next.attest(reloaded_page));
        let reloaded = Viewer {
            window: &window,
            credential: first.credential,
            page: reloaded_page,
        };
        assert_eq!(
            old.query(b, 0, 3, start).unwrap_err()["code"],
            "stale_session"
        );
        assert_eq!(
            reloaded.query(b, 0, 3, start).unwrap_err()["code"],
            "stale_session"
        );
        assert_eq!(
            old.write(Uuid::new_v4(), "editor", open.clone())
                .unwrap_err()["code"],
            "stale_session"
        );
        resume.send(()).unwrap();
        assert_eq!(
            pending.join().unwrap().unwrap_err()["code"],
            "stale_session"
        );
        assert_eq!(
            reloaded.query(pending_id, 0, 1, start).unwrap_err()["code"],
            "stale_session"
        );
        let reopened = Uuid::new_v4();
        reloaded.write(reopened, "editor", open.clone()).unwrap();
        assert_eq!(
            old.query(reopened, 0, 1, start).unwrap_err()["code"],
            "stale_session"
        );
        assert_eq!(
            reloaded.query(reopened, 0, 1, start).unwrap()["reply"]["offset"],
            start + 2
        );

        assert_eq!(
            background.detach(first.window, true).disposition,
            DetachDisposition::Detached
        );
        readiness.clear();
        let session = attach();
        assert!(!next.attest(reloaded_page));
        let page = Uuid::new_v4();
        assert!(
            readiness
                .editor_navigation(Some(session.credential))
                .unwrap()
                .attest(page)
        );
        let reattached = Viewer {
            window: &window,
            credential: session.credential,
            page,
        };
        assert_eq!(
            reloaded.query(reopened, 0, 2, start).unwrap_err()["code"],
            "stale_session"
        );
        assert_eq!(
            reattached.query(reopened, 0, 2, start).unwrap_err()["code"],
            "stale_session"
        );
        let document = Uuid::new_v4();
        reattached.write(document, "editor", open.clone()).unwrap();
        assert_eq!(
            reattached.query(document, 0, 1, start).unwrap()["reply"]["offset"],
            start + 2
        );
    });
    block_on(backend.service.shutdown()).unwrap();
}
