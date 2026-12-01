use std::fmt::Write;

use flclash_config_data::document::{
    DocumentStore, DocumentView, FoldRange, GuideBlock, Utf16Offset,
};

fn view(text: &str) -> DocumentView {
    let mut documents = DocumentStore::default();
    let id = documents.create(text).unwrap();
    documents.view(id).unwrap()
}

fn fold(start_line: usize, end_line: usize) -> FoldRange {
    FoldRange {
        start_line,
        end_line,
    }
}

fn guide(
    start_line: usize,
    end_line: usize,
    indent_level: usize,
    leading_spaces: usize,
) -> GuideBlock {
    GuideBlock {
        start_line,
        end_line,
        indent_level,
        leading_spaces,
    }
}

#[test]
fn reproduces_go_editor_query_fixture() {
    let text = "x: [\n  a:\n    item1 名\n\n  other (\n    1abc\n  )\n]\n";
    let document = view(text);

    assert_eq!(
        document.matching_bracket_scalar(3),
        Some(text.chars().count() - 2),
    );
    assert_eq!(document.folds(2), [fold(0, 7), fold(1, 2), fold(4, 6)]);
    assert_eq!(
        document.guides(2, 4, 2),
        [guide(0, 6, 0, 0), guide(1, 3, 1, 2), guide(4, 6, 1, 2)],
    );
    assert_eq!(document.words(), ["a", "item1", "other", "x", "名"]);
}

#[test]
fn folds_include_raw_brackets_and_keep_the_shortest_end_per_line() {
    let text = "map: { [\r\n  \"(\"\r\n  # )\r\n ]\r\n}\r\nunpaired: (\r\nsingle: []\r\n";

    assert_eq!(view(text).folds(2), [fold(0, 3), fold(1, 2)]);
    assert_eq!(view("open {:\n  body\nreset\n}\n").folds(2), [fold(0, 1)]);
}

#[test]
fn colon_folds_use_tab_stops_and_exclude_trailing_blank_lines() {
    let text =
        "root:\u{feff}\u{a0}\r\n \tchild:\r\n   leaf\r\n\r\n \tlast:\r\n \t  value\r\n\t\r\n";
    let document = view(text);

    assert_eq!(document.folds(4), [fold(0, 5), fold(4, 5)]);
    for tab_size in [0, -4] {
        assert_eq!(
            document.folds(tab_size),
            [fold(0, 5), fold(1, 2), fold(4, 5)]
        );
    }

    let mut documents = DocumentStore::default();
    let loaded = documents.open_utf8(text.as_bytes()).unwrap();
    assert_eq!(documents.view(loaded).unwrap().folds(4), document.folds(4));
}

#[test]
fn matches_by_bracket_kind_even_in_comments_and_quotes() {
    let document = view("# (\n\"(\")\n)\n([)]");

    for (opening, closing) in [(2, 9), (5, 7), (11, 13), (12, 14)] {
        assert_eq!(
            document.matching_bracket_scalar(opening),
            Some(closing as usize)
        );
        assert_eq!(
            document.matching_bracket_scalar(closing),
            Some(opening as usize)
        );
    }
    assert_eq!(document.matching_bracket_scalar(0), None);
    assert_eq!(view("] [").matching_bracket_scalar(0), None);
    assert_eq!(view("] [").matching_bracket_scalar(2), None);
}

#[test]
fn bracket_offsets_use_the_requested_coordinate_system() {
    let document = view("😀{名😀}\r\n");

    assert_eq!(document.matching_bracket_scalar(1), Some(4));
    assert_eq!(document.matching_bracket_scalar(4), Some(1));
    assert_eq!(
        document.matching_bracket(Utf16Offset(2)),
        Some(Utf16Offset(6))
    );
    assert_eq!(
        document.matching_bracket(Utf16Offset(6)),
        Some(Utf16Offset(2))
    );
    assert_eq!(
        document.matching_bracket(Utf16Offset(1)),
        Some(Utf16Offset(6))
    );
    assert_eq!(
        document.matching_bracket(Utf16Offset(5)),
        Some(Utf16Offset(2))
    );
    assert_eq!(document.matching_bracket(Utf16Offset(0)), None);
    assert_eq!(document.matching_bracket(document.len_utf16()), None);
    assert_eq!(document.matching_bracket(Utf16Offset(i64::MAX)), None);
    assert_eq!(document.matching_bracket_scalar(7), None);
    assert_eq!(document.matching_bracket_scalar(i64::MAX), None);
    assert_eq!(view("{}").matching_bracket_scalar(-1), None);
    assert_eq!(view("{}").matching_bracket(Utf16Offset(-1)), None);
}

#[test]
fn guides_include_one_line_of_lookahead_and_keep_legacy_end_bounds() {
    let document = view("root: [\r\n\tchild:\r\n\t \titem\r\n\r\n]\r\ntail\r\n");

    assert_eq!(
        document.guides(-5, 1, 4),
        [guide(0, 3, 0, 0), guide(1, 3, 1, 4)]
    );
    assert_eq!(
        document.guides(1, 2, 4),
        [guide(0, 4, 0, 0), guide(1, 4, 1, 4)]
    );
    assert_eq!(
        document.guides(1, 3, 4),
        [guide(0, 5, 0, 0), guide(1, 3, 1, 4)]
    );
    assert_eq!(
        document.guides(i64::MAX, i64::MAX, 4),
        [guide(0, 5, 0, 0), guide(1, 3, 1, 4)]
    );
}

#[test]
fn guides_reject_a_matched_block_with_an_interior_dedent() {
    let document = view("bad (\nflat\n)\n \tgood [\n \t\titem\ntail\n\n");

    assert_eq!(document.guides(i64::MIN, i64::MAX, -2), [guide(3, 5, 0, 2)]);
    assert_eq!(document.guides(0, 6, 4), [guide(3, 5, 1, 4)]);
}

#[test]
fn guides_use_the_mate_of_the_last_character_and_treat_bom_as_content() {
    assert_eq!(
        view("( (\n  inner\n  )\n)\n").guides(0, 4, 2),
        [guide(0, 3, 0, 0)]
    );
    assert_eq!(view("root:\u{feff}\r\n  child\r\n").guides(0, 2, 2), []);
}

#[test]
fn guides_restore_enclosing_bracket_depth_after_a_nested_candidate_closes() {
    let text = format!(
        "root: [\r\n  outer: (\r\n    text: \"[{}\"\r\n    inner: ({}\r\n      value\r\n    # )\r\n    text: \"{}]\"\r\n  # )\r\n# ]\r\n",
        "(".repeat(4096),
        "\u{2000}\t".repeat(4096),
        ")".repeat(4096),
    );
    let document = view(&text);

    assert_eq!(
        document.guides(1, 7, 2),
        [guide(0, 9, 0, 0), guide(1, 8, 1, 2), guide(3, 6, 2, 4)],
    );
    assert_eq!(
        document.guides(1, 6, 2),
        [guide(0, 8, 0, 0), guide(1, 8, 1, 2), guide(3, 6, 2, 4)],
    );
}

#[test]
fn guides_scan_back_at_most_500_lines() {
    let text = format!("root:\n{}tail\n", "  item\n".repeat(502));
    let document = view(&text);

    assert_eq!(document.guides(500, 500, 2), [guide(0, 502, 0, 0)]);
    assert!(document.guides(501, 501, 2).is_empty());
    assert_eq!(document.guides(500, 0, 2), [guide(0, 2, 0, 0)]);
    assert!(document.guides(501, 0, 2).is_empty());
}

#[test]
fn words_use_the_legacy_unicode_ranges_and_ascii_digit_rule() {
    let document = view(concat!(
        "z z _x9 9miss a1 Foo foo café a\u{0301}b 😀c 𠀀d ",
        "\u{0590}\u{05ff} \u{0600}\u{06ff} ١abc \u{08a0}\u{08ff} ",
        "\u{3040}\u{309f} \u{30a0}\u{30ff} \u{3400}\u{4dbf} \u{4e00}\u{9fff} ",
        "\u{ac00}\u{d7af} \u{f900}\u{faff} \u{2fff} \u{fb00} eof",
    ));

    assert_eq!(
        document.words(),
        [
            "Foo",
            "_x9",
            "a",
            "a1",
            "b",
            "c",
            "caf",
            "d",
            "eof",
            "foo",
            "z",
            "\u{0590}\u{05ff}",
            "\u{0600}\u{06ff}",
            "١abc",
            "\u{08a0}\u{08ff}",
            "\u{3040}\u{309f}",
            "\u{30a0}\u{30ff}",
            "\u{3400}\u{4dbf}",
            "\u{4e00}\u{9fff}",
            "\u{ac00}\u{d7af}",
            "\u{f900}\u{faff}",
        ],
    );
}

#[test]
fn words_take_the_first_5000_unique_words_before_sorting() {
    let mut text = String::new();
    for index in (2..=5000).rev() {
        writeln!(text, "word{index:04} word{index:04} {index:04}skip").unwrap();
    }
    text.push_str("word0001");
    let expected: Vec<_> = (1..=5000).map(|index| format!("word{index:04}")).collect();

    assert_eq!(view(&text).words(), expected);
    text.push_str(" AAcomesLater");
    assert_eq!(view(&text).words(), expected);
}

#[test]
fn queries_preserve_brackets_and_words_that_span_rope_chunks() {
    let word = "abc名".repeat(1200);
    let text = format!("root: [\n  {word}\n]\n");
    let document = view(&text);
    let closing = text.chars().count() - 2;

    assert_eq!(document.matching_bracket_scalar(6), Some(closing));
    assert_eq!(document.matching_bracket_scalar(closing as i64), Some(6));
    assert_eq!(document.folds(2), [fold(0, 2)]);
    assert_eq!(document.guides(1, 1, 2), [guide(0, 3, 0, 0)]);
    assert_eq!(document.words(), [word, String::from("root")]);
}

#[test]
fn visible_folds_find_a_distant_mate_past_untracked_nested_brackets() {
    let text = format!(
        "root: {{\n  selected: [\n  {}\n  {}\n  ]\n}}\n",
        "[".repeat(8192),
        "]".repeat(8192),
    );
    let document = view(&text);

    assert_eq!(document.folds_in_lines(1..2, 2), [fold(1, 4)]);
    assert_eq!(document.folds_in_lines(2..3, 2), [fold(2, 3)]);
    assert!(document.folds_in_lines(20..21, 2).is_empty());
}

#[test]
fn word_completions_skip_oversized_words_and_cap_the_sorted_result() {
    let mut text = format!("null 9rule rule名 rule{} rust rust ", "x".repeat(8192));
    for index in 0..105 {
        write!(text, "rule{index:03} ").unwrap();
    }
    let document = view(&text);

    let words = document.word_completions("ru");
    assert_eq!(words.len(), 100);
    assert_eq!(words[0], "rule000");
    assert_eq!(&words[97..], ["rule097", "rule名", "rust"]);
    assert_eq!(document.word_completions("rule名"), ["rule名"]);
}

#[test]
fn worker_queries_keep_using_the_captured_view_after_edit_and_release() {
    let mut documents = DocumentStore::default();
    let original = documents.create("{\n  old\n}\n").unwrap();
    let snapshot = documents.snapshot(original).unwrap();
    let captured = documents.view(snapshot).unwrap();
    let fork = documents.fork(snapshot).unwrap();

    documents
        .replace(fork, Utf16Offset(0), captured.len_utf16(), "new")
        .unwrap();
    documents.release(original);
    documents.release(snapshot);
    let edited = documents.view(fork).unwrap();

    std::thread::spawn(move || {
        assert_eq!(captured.folds(2), [fold(0, 2)]);
        assert_eq!(captured.guides(1, 1, 2), [guide(0, 3, 0, 0)]);
        assert_eq!(captured.matching_bracket_scalar(0), Some(8));
        assert_eq!(captured.words(), ["old"]);
    })
    .join()
    .unwrap();

    assert!(edited.folds(2).is_empty());
    assert!(edited.guides(0, 0, 2).is_empty());
    assert_eq!(edited.matching_bracket_scalar(0), None);
    assert_eq!(edited.words(), ["new"]);
}
