use super::*;
use flclash_contracts::model::FileGrant;

struct ExportDialogs(Mutex<std::collections::VecDeque<Option<PathBuf>>>);

impl flclash_tauri::ProfileDialogs for ExportDialogs {
    fn select_profile_file(&self) -> Option<PathBuf> {
        panic!("unexpected import picker")
    }

    fn select_identity(&self, _: usize) -> Result<ImportIdentity, SourceAccessError> {
        panic!("unexpected identity picker")
    }

    fn select_log_export(&self) -> Option<PathBuf> {
        self.0
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected Save As")
    }
}

#[test]
fn logs_and_native_export_work_through_registered_commands_with_core_stopped() {
    let home = tempfile::tempdir().unwrap();
    let output = home.path().join("diagnostic-file.jsonl");
    std::fs::write(&output, "old content").unwrap();
    let choices = Arc::new(ExportDialogs(Mutex::new(
        [None, Some(output.clone())].into(),
    )));
    let (_app, window, service) = profile_window(home.path(), choices.clone());
    let redaction_marker =
        "https://private-user:fixture-pass@secret.invalid/?token=hidden&node=hidden";
    let action = json!({"kind":"close","id":redaction_marker});
    assert_eq!(
        write(&window, 2501, "records", action.clone()).unwrap_err()["code"],
        "stale_session"
    );
    assert_eq!(
        write(&window, 2501, "records", action).unwrap_err()["code"],
        "stale_session"
    );
    let page = |search: Value, cursor: Value, limit| {
        read(&window, "records", json!({"kind":"page","query":{
            "feed":"logs","filters":{"search":search},"sort":"newest","cursor":cursor,"limit":limit
        }}))
        .map(|reply| reply["reply"]["page"].clone())
    };
    let first = page(json!(""), Value::Null, 1).unwrap();
    assert_eq!(first["completeness"], "complete");
    assert_eq!(first["rows"][0]["level"], "error");
    assert_eq!(
        first["rows"][0]["redactedMessage"],
        "关闭连接失败 (stale_session)"
    );
    assert!(!first.to_string().contains(redaction_marker));
    let row = &first["rows"][0];
    let detail = read(&window, "records", json!({"kind":"detail","id":row["id"]})).unwrap();
    assert_eq!(detail["reply"]["row"], *row);
    let filtered = page(json!("STALE_SESSION"), Value::Null, 40).unwrap();
    assert_eq!(filtered["rows"], json!([row]));
    assert_eq!(
        page(json!(redaction_marker), Value::Null, 40).unwrap()["rows"],
        json!([])
    );
    assert_eq!(
        page(json!("different"), first["cursor"].clone(), 1).unwrap_err()["field"],
        "cursor"
    );
    let second = page(json!(""), first["cursor"].clone(), 1).unwrap();
    assert_eq!(second["rows"][0]["redactedMessage"], "桌面宿主已启动");
    assert!(second["cursor"].is_null());

    let range = json!({"from":"2000-01-01T00:00:00Z","until":"2100-01-01T00:00:00Z"});
    let export = json!({"kind":"exportLogs","range":range});
    assert_eq!(
        write(
            &window,
            2502,
            "records",
            json!({"kind":"exportLogs","range":{"from":range["until"],"until":range["from"]}})
        )
        .unwrap_err()["field"],
        "range"
    );
    assert_eq!(
        write(
            &window,
            2503,
            "records",
            json!({"kind":"exportLogs","range":range,"path":output})
        )
        .unwrap_err()["code"],
        "validation_failed"
    );
    let cancelled = write(&window, 2504, "records", export.clone()).unwrap();
    assert_eq!(cancelled["reply"], json!({"kind":"logExportCancelled"}));
    assert_eq!(
        write(&window, 2504, "records", export.clone()).unwrap(),
        cancelled
    );
    assert_eq!(std::fs::read_to_string(&output).unwrap(), "old content");
    let saved = write(&window, 2505, "records", export.clone()).unwrap();
    assert_eq!(saved["reply"]["kind"], "exportLogs");
    assert_eq!(saved["reply"]["rows"], 2);
    serde_json::from_value::<FileGrant>(saved["reply"]["destination"].clone()).unwrap();
    assert!(!saved.to_string().contains("diagnostic-file.jsonl"));
    assert_eq!(write(&window, 2505, "records", export).unwrap(), saved);
    assert!(choices.0.lock().unwrap().is_empty());
    let data = std::fs::read_to_string(&output).unwrap();
    assert!(!data.contains(redaction_marker));
    let rows: Vec<Value> = data
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows, vec![second["rows"][0].clone(), row.clone()]);
    block_on(service.shutdown()).unwrap();
}
