use std::time::Instant;

use flclash_config_data::document::{
    DocumentError, DocumentStore, LinePosition, PreparedDocument, Utf16Offset,
};

fn offset(index: usize) -> Utf16Offset {
    Utf16Offset(index.try_into().unwrap())
}

#[test]
fn opens_utf8_with_the_bom_and_only_normalizes_crlf() {
    let mut store = DocumentStore::default();
    let input = "\u{feff}a\rb\r\n名\n";
    let document = store.open_utf8(input.as_bytes()).unwrap();
    let view = store.view(document).unwrap();

    assert_eq!(view.utf8_bytes(), "\u{feff}a\rb\n名\n".as_bytes());
    assert_eq!(view.line(0), "\u{feff}a\rb");
    assert_eq!(view.slice(offset(0), offset(1)), "\u{feff}");
    assert_eq!(view.lines(0, 4), ["\u{feff}a\rb", "名", ""]);
    let raw = store.create(input).unwrap();
    assert_eq!(store.view(raw).unwrap().text(), input);
}

#[test]
fn opening_bytes_rejects_invalid_utf8() {
    let mut store = DocumentStore::default();

    for bytes in [b"a\xff".as_slice(), b"\xf0\x9f", b"\xed\xa0\x80"] {
        assert_eq!(store.open_utf8(bytes), Err(DocumentError::InvalidUtf8));
    }
}

#[test]
fn upload_joins_characters_and_crlf_before_decoding() {
    let mut store = DocumentStore::default();
    let chunks: &[&[u8]] = &[b"a\xe5", b"\x90\x8d\r", b"\n\xf0", b"\x9f\x98", b"\x80b"];
    let upload = store
        .begin_upload(chunks.iter().map(|bytes| bytes.len() as i64).sum())
        .unwrap();

    for chunk in chunks {
        store.upload_chunk(upload, chunk).unwrap();
    }

    let document = store.finish_upload(upload).unwrap();
    store.discard_upload(upload);
    assert_eq!(store.view(document).unwrap().text(), "a名\n😀b");
    assert_eq!(
        store.finish_upload(upload),
        Err(DocumentError::IncompleteUpload)
    );
}

#[test]
fn detached_upload_leaves_the_store_available_for_other_documents() {
    let mut store = DocumentStore::default();
    let existing = store.create("editable").unwrap();
    let bytes = "first\r\n😀".as_bytes();
    let upload = store.begin_upload(bytes.len() as i64).unwrap();
    store.upload_chunk(upload, bytes).unwrap();
    let store = std::sync::Mutex::new(store);
    let (detached, wait_for_detach) = std::sync::mpsc::channel();
    let (working, wait_for_edit) = std::sync::mpsc::channel();

    std::thread::scope(|scope| {
        let editor = &store;
        let worker = scope.spawn(move || {
            let bytes = editor.lock().unwrap().take_upload(upload).unwrap();
            detached.send(()).unwrap();
            let document = PreparedDocument::from_utf8(&bytes).unwrap();
            wait_for_edit.recv().unwrap();
            editor.lock().unwrap().register_prepared(document).unwrap()
        });
        wait_for_detach.recv().unwrap();
        let guard = store.try_lock();
        working.send(()).unwrap();
        let mut guard =
            guard.expect("another document remains available during upload preparation");
        guard
            .replace(existing, offset(0), offset(8), "edited")
            .unwrap();
        assert_eq!(guard.view(existing).unwrap().text(), "edited");
        assert_eq!(
            guard.take_upload(upload),
            Err(DocumentError::IncompleteUpload)
        );
        drop(guard);

        let uploaded = worker.join().unwrap();
        assert_eq!(
            store.lock().unwrap().view(uploaded).unwrap().text(),
            "first\n😀"
        );
    });
}

#[test]
fn invalid_and_incomplete_uploads_are_consumed() {
    let mut store = DocumentStore::default();
    let truncated = store.begin_upload(3).unwrap();
    store.upload_chunk(truncated, b"a\xe5").unwrap();
    store.upload_chunk(truncated, b"\x90").unwrap();
    assert_eq!(
        store.finish_upload(truncated),
        Err(DocumentError::InvalidUtf8)
    );
    assert_eq!(
        store.finish_upload(truncated),
        Err(DocumentError::IncompleteUpload)
    );

    let short = store.begin_upload(4).unwrap();
    store.upload_chunk(short, b"abc").unwrap();
    assert_eq!(
        store.finish_upload(short),
        Err(DocumentError::IncompleteUpload)
    );
    assert_eq!(
        store.upload_chunk(short, b"d"),
        Err(DocumentError::UnexpectedUploadChunk)
    );
}

#[test]
fn cancelling_one_upload_leaves_the_others_and_allows_idempotent_cleanup() {
    let mut store = DocumentStore::default();
    assert_eq!(
        store.begin_upload(-1),
        Err(DocumentError::InvalidUploadLength)
    );
    let abandoned = store.begin_upload(4).unwrap();
    let active = store.begin_upload(3).unwrap();
    store.upload_chunk(abandoned, b"old").unwrap();
    store.upload_chunk(active, b"ne").unwrap();

    store.discard_upload(abandoned);
    store.discard_upload(abandoned);
    assert_eq!(
        store.upload_chunk(abandoned, b"!"),
        Err(DocumentError::UnexpectedUploadChunk)
    );
    assert_eq!(
        store.finish_upload(abandoned),
        Err(DocumentError::IncompleteUpload)
    );
    assert_eq!(
        store.upload_chunk(active, b"w!"),
        Err(DocumentError::UnexpectedUploadChunk)
    );
    store.upload_chunk(active, b"w").unwrap();
    let document = store.finish_upload(active).unwrap();
    assert_eq!(store.view(document).unwrap().text(), "new");

    let empty = store.begin_upload(0).unwrap();
    store.upload_chunk(empty, b"").unwrap();
    let document = store.finish_upload(empty).unwrap();
    assert_eq!(store.view(document).unwrap().lines(0, 1), [""]);
}

#[test]
fn converts_utf16_scalar_and_byte_offsets_at_unicode_boundaries() {
    let mut store = DocumentStore::default();
    let document = store.create("a\u{301}😀\r\nb\r\n\r").unwrap();
    let view = store.view(document).unwrap();

    assert_eq!(view.len_utf16(), offset(10));
    for (scalar, (utf16, byte)) in [0, 1, 2, 4, 5, 6, 7, 8, 9, 10]
        .into_iter()
        .zip([0, 1, 3, 7, 8, 9, 10, 11, 12, 13])
        .enumerate()
    {
        assert_eq!(view.utf16_to_byte(offset(utf16)), byte);
        assert_eq!(view.byte_to_utf16(byte), Ok(offset(utf16)));
        assert_eq!(view.scalar_to_utf16(scalar as i64), offset(utf16));
        assert_eq!(view.utf16_to_scalar(offset(utf16)), scalar);
    }
    assert_eq!(view.utf16_to_byte(offset(3)), 7);
    assert_eq!(view.utf16_to_scalar(offset(3)), 3);
    assert_eq!(view.utf16_to_byte(Utf16Offset(-1)), 0);
    assert_eq!(view.utf16_to_byte(Utf16Offset(i64::MAX)), 13);
    assert_eq!(view.scalar_to_utf16(-1), offset(0));
    assert_eq!(view.scalar_to_utf16(i64::MAX), offset(10));
    for byte in [2, 4, 5, 6, 14] {
        assert_eq!(
            view.byte_to_utf16(byte),
            Err(DocumentError::InvalidByteOffset(byte))
        );
    }
    assert_eq!(view.slice(offset(2), offset(3)), "😀");
    assert_eq!(view.slice(offset(3), offset(7)), "\r\nb");
    assert_eq!(view.slice(offset(7), offset(2)), "");
    assert_eq!(
        view.slice(Utf16Offset(-7), Utf16Offset(i64::MAX)),
        view.text()
    );
}

#[test]
fn line_reads_and_columns_obey_physical_and_visible_breaks() {
    let mut store = DocumentStore::default();
    let document = store.create("a\u{301}😀\r\nb\r\n\r").unwrap();
    let view = store.view(document).unwrap();

    assert_eq!(view.line_count(), 3);
    assert_eq!(view.lines(-2, 4), ["a\u{301}😀", "b", "\r"]);
    assert_eq!(view.lines(1, 2), ["b"]);
    assert!(view.lines(9, 10).is_empty());
    assert!(view.lines(1, -1).is_empty());
    assert!(view.lines(2, 1).is_empty());
    assert_eq!(view.line(-1), "a\u{301}😀");
    assert_eq!(view.line(i64::MAX), "\r");
    assert_eq!(view.line_at_offset(offset(5)), 0);
    assert_eq!(view.line_at_offset(offset(6)), 1);
    assert_eq!(view.line_at_offset(Utf16Offset(i64::MAX)), 2);
    assert_eq!(view.line_start_offset(-1), offset(0));
    assert_eq!(view.line_start_offset(1), offset(6));
    assert_eq!(view.line_start_offset(i64::MAX), offset(9));
    assert_eq!(
        view.position(offset(5)),
        LinePosition {
            line: 0,
            column: offset(4)
        }
    );
    assert_eq!(
        view.position(offset(10)),
        LinePosition {
            line: 2,
            column: offset(1)
        }
    );
    assert_eq!(view.offset_at_position(0, offset(3)), offset(4));
    assert_eq!(view.offset_at_position(0, offset(30)), offset(4));
    assert_eq!(view.offset_at_position(1, offset(1)), offset(7));
    assert_eq!(view.offset_at_position(99, offset(99)), offset(10));

    let document = store.create("a\n\n").unwrap();
    let view = store.view(document).unwrap();
    assert_eq!(view.lines(0, 3), ["a", "", ""]);
    assert_eq!(view.lines(2, 3), [""]);
    assert_eq!(view.line_start_offset(2), offset(3));
    assert_eq!(view.line_at_offset(offset(3)), 2);
}

#[test]
fn normalization_and_line_reads_handle_a_crlf_split_between_leaves() {
    let mut store = DocumentStore::default();
    let left = "x".repeat(2047);
    let right = "y".repeat(2047);
    let text = format!("{left}\r\n{right}");
    let raw = store.create(&text).unwrap();
    let normalized = store.open_utf8(text.as_bytes()).unwrap();

    for document in [raw, normalized] {
        let view = store.view(document).unwrap();
        assert_eq!(view.line(0), left);
        assert_eq!(view.lines(0, 2), [left.as_str(), right.as_str()]);
    }
    assert_eq!(store.view(raw).unwrap().text(), text);
    assert_eq!(
        store.view(normalized).unwrap().text(),
        format!("{left}\n{right}")
    );

    let repeated_cr = store.open_utf8(b"\r\r\n").unwrap();
    assert_eq!(store.view(repeated_cr).unwrap().utf8_bytes(), b"\r\n");
}

#[test]
fn replaces_atomically_without_normalizing_raw_edit_text() {
    let mut store = DocumentStore::default();
    let document = store.create("a\u{301}😀\n\r").unwrap();
    let before = store.view(document).unwrap();

    store
        .replace(document, offset(1), offset(3), "名\r\n")
        .unwrap();
    let after = store.view(document).unwrap();
    assert_eq!(after.text(), "a名\r\n\n\r");
    assert_eq!(after.version(), before.version() + 1);
    assert_eq!(before.text(), "a\u{301}😀\n\r");
    assert_eq!(after.lines(0, 9), ["a名", "", "\r"]);

    store.replace(document, offset(2), offset(1), "😀").unwrap();
    let inserted = store.view(document).unwrap();
    assert_eq!(inserted.text(), "a名😀\r\n\n\r");
    store.replace(document, offset(2), offset(1), "").unwrap();
    assert_eq!(store.view(document).unwrap().version(), inserted.version());

    store
        .replace(document, Utf16Offset(-7), Utf16Offset(i64::MAX), "")
        .unwrap();
    let empty = store.view(document).unwrap();
    assert_eq!(empty.text(), "");
    assert_eq!(empty.len_utf16(), offset(0));
    assert_eq!(empty.line_count(), 1);
    assert_eq!(empty.line(8), "");
    assert_eq!(empty.byte_to_utf16(0), Ok(offset(0)));
}

#[test]
fn immutable_snapshots_and_editable_forks_are_independent() {
    let mut store = DocumentStore::default();
    let document = store.create("before 😀\n").unwrap();
    let snapshot = store.snapshot(document).unwrap();
    assert_ne!(document, snapshot);
    assert_eq!(
        store.view(snapshot).unwrap().version(),
        store.view(document).unwrap().version()
    );
    assert_eq!(
        store.replace(snapshot, offset(0), offset(6), "x"),
        Err(DocumentError::ReadOnlySnapshot)
    );

    store
        .replace(document, offset(0), offset(6), "after")
        .unwrap();
    let fork = store.fork(snapshot).unwrap();
    store.replace(fork, offset(0), offset(6), "fork").unwrap();

    assert_eq!(store.view(document).unwrap().text(), "after 😀\n");
    assert_eq!(store.view(snapshot).unwrap().text(), "before 😀\n");
    assert_eq!(store.view(fork).unwrap().text(), "fork 😀\n");
    store.release(document);
    store.release(document);
    assert_eq!(
        store.view(document).err(),
        Some(DocumentError::DisposedDocument)
    );
    assert_eq!(
        store.snapshot(document),
        Err(DocumentError::DisposedDocument)
    );
    assert_eq!(store.fork(document), Err(DocumentError::DisposedDocument));
    assert_eq!(
        store.replace(document, offset(0), offset(0), "x"),
        Err(DocumentError::DisposedDocument)
    );
    assert_eq!(store.view(snapshot).unwrap().text(), "before 😀\n");
    store.release(snapshot);
    assert_eq!(
        store.view(snapshot).err(),
        Some(DocumentError::DisposedDocument)
    );
    assert_eq!(store.view(fork).unwrap().text(), "fork 😀\n");

    let newer = store.create("new").unwrap();
    assert_ne!(newer, document);
    assert_ne!(newer, snapshot);
}

#[test]
fn a_captured_read_survives_release_while_future_lookups_fail() {
    let mut store = DocumentStore::default();
    let document = store.create("captured 😀").unwrap();
    let view = store.view(document).unwrap();
    let (released, wait_for_release) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        wait_for_release.recv().unwrap();
        view.utf8_bytes()
    });

    store.release(document);
    assert_eq!(
        store.view(document).err(),
        Some(DocumentError::DisposedDocument)
    );
    released.send(()).unwrap();
    assert_eq!(reader.join().unwrap(), "captured 😀".as_bytes());
}

#[test]
fn wrong_store_handles_do_not_alias_live_documents_or_uploads() {
    let mut first = DocumentStore::default();
    let mut second = DocumentStore::default();
    let document = first.create("first").unwrap();
    let upload = first.begin_upload(2).unwrap();
    let other = second.create("second").unwrap();
    let other_upload = second.begin_upload(2).unwrap();

    assert_eq!(
        second.view(document).err(),
        Some(DocumentError::DisposedDocument)
    );
    assert_eq!(
        second.upload_chunk(upload, b"ab"),
        Err(DocumentError::UnexpectedUploadChunk)
    );
    assert_eq!(second.view(other).unwrap().text(), "second");
    second.upload_chunk(other_upload, b"ok").unwrap();
    let uploaded = second.finish_upload(other_upload).unwrap();
    assert_eq!(second.view(uploaded).unwrap().text(), "ok");
}

#[test]
fn compares_a_buffered_edit_to_the_original_without_changing_either() {
    let mut store = DocumentStore::default();
    let text = format!("{}a\u{301}😀\r\n{}", "名".repeat(4039), "あ".repeat(3133));
    let document = store.create(&text).unwrap();
    let snapshot = store.snapshot(document).unwrap();
    store
        .replace(document, offset(4040), offset(4043), "")
        .unwrap();
    let edited = store.view(document).unwrap();
    let original = store.view(snapshot).unwrap();

    assert!(!edited.same_text(&original));
    assert!(edited.same_text_after_replace(&original, offset(4040), offset(4040), "\u{301}😀"));
    assert!(!edited.same_text_after_replace(&original, offset(4040), offset(4040), "😀a"));
    assert_eq!(edited.slice(offset(4039), offset(4042)), "a\r\n");
    assert_eq!(original.text(), text);

    store
        .replace(document, offset(4040), offset(4040), "\u{301}😀")
        .unwrap();
    assert!(store.view(document).unwrap().same_text(&original));
    let independently_built = store.create(&text).unwrap();
    assert!(
        store
            .view(independently_built)
            .unwrap()
            .same_text(&original)
    );

    let ascii_prefix = store.create("x😀z").unwrap();
    let unicode_prefix = store.create("😀ab").unwrap();
    assert!(!store.view(ascii_prefix).unwrap().same_text_after_replace(
        &store.view(unicode_prefix).unwrap(),
        offset(1),
        offset(3),
        "abcd"
    ));
}

#[test]
fn long_line_random_edits_match_a_flat_utf16_model() {
    let mut store = DocumentStore::default();
    let text = "a😀c\r".repeat(16_384);
    let document = store.create(&text).unwrap();
    let mut expected = text.encode_utf16().collect::<Vec<_>>();
    let mut random = 11_u64;
    let mut next = |limit: usize| {
        random = random
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((random >> 32) as usize) % limit
    };
    let snap = |units: &[u16], index| match units.get(index) {
        Some(0xdc00..=0xdfff) => index + 1,
        _ => index,
    };

    for edit in 0..4000 {
        let start = next(expected.len() + 1);
        let end = (start + next(13)).min(expected.len());
        let inserted = ["a名\n😀", "\r\n", "", "\u{301}", "🙂"][edit % 5];

        store
            .replace(document, offset(start), offset(end), inserted)
            .unwrap();
        let from = snap(&expected, start);
        let to = snap(&expected, end);
        expected.splice(from..to, inserted.encode_utf16());
        if edit % 137 == 0 {
            assert_eq!(
                store.view(document).unwrap().text(),
                String::from_utf16(&expected).unwrap()
            );
        }
    }

    let view = store.view(document).unwrap();
    let expected = String::from_utf16(&expected).unwrap();
    assert_eq!(view.text(), expected);
    let mut start = 0;
    for (line, text) in expected.split('\n').enumerate() {
        assert_eq!(view.line_start_offset(line as i64), offset(start));
        assert_eq!(view.line_at_offset(offset(start)), line);
        start += text.encode_utf16().count() + 1;
    }
}

#[test]
#[ignore = "release-mode measurements for a 32 MiB synthetic profile"]
fn large_profile_retains_snapshots_across_viewport_reads_and_edits() {
    let mut store = DocumentStore::default();
    let profile = include_str!("fixtures/document/profile.yaml").replace("\r\n", "\n");
    let (header, rules) = profile.split_once("rules:\n").unwrap();
    let header = format!("{header}rules:\n").replace('\n', "\r\n");
    let rules = rules.replace('\n', "\r\n");
    let repetitions = (32 * 1024 * 1024 - header.len()) / rules.len();
    let mut bytes = Vec::with_capacity(header.len() + repetitions * rules.len());
    bytes.extend_from_slice(header.as_bytes());
    for _ in 0..repetitions {
        bytes.extend_from_slice(rules.as_bytes());
    }
    let input_bytes = bytes.len();
    let start = Instant::now();

    let upload = store.begin_upload(input_bytes as i64).unwrap();
    for chunk in bytes.chunks(1 << 18) {
        store.upload_chunk(upload, chunk).unwrap();
    }
    let document = store.finish_upload(upload).unwrap();
    let load_time = start.elapsed();
    drop(bytes);

    let snapshot = store.snapshot(document).unwrap();
    let first = store.view(snapshot).unwrap();
    let line_count = first.line_count() - 1;
    assert_eq!(
        line_count,
        header.lines().count() + repetitions * rules.lines().count()
    );

    let mut history = Vec::new();
    let start = Instant::now();
    for edit in 0..4000 {
        let view = store.view(document).unwrap();
        let line = (edit * 163 + 7) % (line_count - 20);
        let at = view.line_start_offset(line as i64);
        let viewport = view.lines(line as i64, line as i64 + 20);
        assert_eq!(viewport.len(), 20);
        store.replace(document, at, at, "# 😀 ").unwrap();
        if edit % 100 == 0 {
            history.push(store.snapshot(document).unwrap());
        }
    }
    let edit_time = start.elapsed();
    let last = store.view(document).unwrap();
    assert_eq!(last.line_count(), first.line_count());
    assert_eq!(last.len_utf16().0, first.len_utf16().0 + 4000 * 5);
    assert!(store.view(history[0]).unwrap().line(7).starts_with("# 😀 "));
    assert!(!first.line(7).starts_with('#'));
    for id in history {
        store.release(id);
    }
    store.release(document);
    assert_eq!(
        store.view(snapshot).unwrap().line(0),
        profile.lines().next().unwrap()
    );
    eprintln!(
        "{input_bytes} input bytes, load {load_time:?}, 4000 edits and viewport reads {edit_time:?}"
    );
}
