# G12 document storage and queries

`DocumentStore` owns editable documents, immutable snapshots, and pending byte uploads. A `DocumentView` captures one
version and can be moved to a worker. Releasing its ID prevents future lookups. The worker's captured view and other
handles keep their own references to the text. Dropping the last reference releases the shared nodes.

The persistent rope follows the Go editor's balanced tree and adds cumulative UTF-16 counts to its UTF-8 byte, scalar,
and LF counts. A position lookup descends to one leaf. A splice rebuilds the edited paths and shares the untouched
nodes. The rope is derived from the code_forge 10.14.0 editor by Athul A S and carries the existing
[MIT notice](../../../../../plugins/code_forge/LICENSE).

## Storage contract

- `open_utf8` validates bytes and folds CRLF into LF in one pass. It preserves a BOM, lone CR, and trailing LF.
  `create` and `replace` preserve the supplied text, as Go `create` and `insert` do. Dart normalizes text before
  writing it in `CodeForgeDocument.fromText`, `CodeForgeController.text=`, and `_ControllerEditPipeline._edit`.
- `begin_upload` records the exact input byte length. Chunks are appended in order and may split UTF-8 characters or
  CRLF. An oversized chunk leaves the upload available for a retry. `finish_upload` consumes the upload even when
  its length or UTF-8 is invalid. `discard_upload` is idempotent. A finish started after discard fails as incomplete.
- The Go `length`, `slice`, `insert`, `remove`, `charToLine`, and `lineToChar` positions count Unicode scalars.
  Rust exposes UTF-16 offsets and scalar conversion for a bridge. Negative positions clamp to zero and positions past
  EOF clamp to EOF. A midpoint in a surrogate pair advances to the next scalar boundary, as in Dart's
  [`TextOffsets.toScalarOffset`](../../../../../plugins/code_forge/lib/code_forge/text_offsets.dart#L21).
  A UTF-8 byte offset must address a scalar boundary or EOF. A reversed `[start, end)` collapses to `start`.
- Line indices start at zero. An empty document has one line and a trailing LF adds an empty line. A single line
  lookup clamps to the last line. A range of lines is half-open and takes only the lines in that range. Line text
  strips LF and its preceding CR. The absolute position of LF belongs to its preceding line. Visible columns clamp
  to the line's displayed content, matching the completion projection in
  [`_ControllerCompletion`](../../../../../plugins/code_forge/lib/code_forge/controller/completion.dart#L91).
- `replace` publishes one new version per edit with a nonempty range or insertion. `snapshot` pins the current
  version, and `fork` creates a separately editable handle at that version. Pair the handle and version when checking
  a result for staleness. `release` is idempotent, and handles are unique across stores within the process.
- `same_text_after_replace` compares a virtual splice without mutating the document or flattening its text. The
  legacy `sameText` bridge must clamp the scalar splice start and length before converting its two endpoints.

## Snapshot queries

`DocumentView` runs these reads on the captured rope version. Coordinates and lines are zero-based.

| Query | Result contract |
| --- | --- |
| `folds(tab_size)` | Start and inclusive end lines, sorted by start. Keep the shortest multiline fold per start line when raw brackets and colon indentation overlap. Folds ignore Unicode whitespace and BOM when finding the last content character. |
| `matching_bracket(offset)` and `matching_bracket_scalar(offset)` | Return the mate in the input coordinate system. Negative offsets, EOF, non-brackets, and unmatched brackets return `None`. UTF-16 positions inside a surrogate pair advance to the next boundary. Each bracket kind nests independently, including inside comments and quoted text. |
| `guides(first_line, last_line, tab_size)` | Clamp both visible bounds. Scan from up to 500 lines before the first bound through one line after the last bound. Return start and exclusive end lines, the indent level and the leading columns. A final bracket uses its mate within that window or falls back to indentation. Interior dedents suppress a paired guide. BOM counts as content. |
| `words()` | Return the first 5,000 unique words from the legacy character ranges, sorted after selection. Only ASCII digits disqualify a word at its first character. |

Tabs advance to the next tab stop at positive widths. At zero or negative widths, each tab adds one column and guide
indent levels are zero. Folds and words stream rope chunks. Bracket matching skips subtrees with no brackets. Guides
read line edges using the rope's line and whitespace summaries. When a guide opener needs a mate, the scan keeps
only guide candidates on the stack and counts other bracket depth by type. A backward pass finds each next dedent
within the selected window.

The Tauri viewer exposes these reads through the `app_read` editor family. Each query kind has its own
increasing generation per editor. The host captures the requested version, checks the generation before
starting a worker and before returning, and drops results when the page navigates or the editor is released.

| Query | Viewer boundary |
| --- | --- |
| `folds` | Return folds whose start is in the requested line window. A fold can end beyond the window. |
| `guides` | Return guides for the line window with the existing lookbehind and lookahead rules. |
| `wordCompletions` | Return the first 100 unique case-sensitive prefix matches, sorted. A prefix or completion is at most 256 UTF-8 bytes. |
| `sameText` | Compare the current version plus a virtual UTF-16 splice to the normalized text captured at open. An empty splice compares the live text. |

The line windows accept 1–1,024 lines, starting at a zero-based index, with tab sizes from 0 to 16.

## Caller cutover

When sharing a store, take completed bytes with `take_upload` while holding the lock. Prepare the document on a
worker with `PreparedDocument::from_utf8` after releasing it. In the host's request owner, check the generation and
register through `register_prepared` in one serialized operation. Drop the prepared document after cancellation or supersession.
The same prepare and register split applies to a file opened through a grant.

At the Dart text boundary, replace isolated UTF-16 surrogates with U+FFFD before passing text to Rust. Keep
strict validation for byte uploads. Apply the old `readText` threshold using scalar count. Cover both sides of
the threshold with a leading BOM and astral characters, and confirm that `readBytes` retains the BOM.

Capture the `DocumentView` while holding the store lock and run whole-document
or long-distance queries off the UI thread. Guides for a short viewport can scan
past several MiB to match a bracket. Publish worker results only when the
document ID, view version, and request generation still match.

| Dart entry point | Contract to carry into the host adapter |
| --- | --- |
| [`Rope.openFile` and `_opened`](../../../../../plugins/code_forge/lib/code_forge/rope.dart#L57) | Read through the host's file grant and pass the bytes to `open_utf8`. Preserve `notFound`, `unreadable`, and `notUtf8` separately so [`openEditorFile`](../../../../../lib/pages/editor.dart#L45) can supply the missing-file fallback. |
| [`Rope.fromUtf8`](../../../../../plugins/code_forge/lib/code_forge/rope.dart#L62) and [`_EditorPageState._open`](../../../../../lib/pages/editor.dart#L236) | Small payloads go straight to open. Larger payloads use ordered 256 KiB chunks and discard the upload in `finally`. The page releases a late document when it closes or opens another generation. |
| [`CodeForgeController.load`, `readBytes`, and `replaceDocument`](../../../../../plugins/code_forge/lib/code_forge/controller.dart#L377) and [`DocumentOperation` undo/redo](../../../../../plugins/code_forge/lib/code_forge/controller/edit_pipeline.dart#L21) | Use `fork` wherever the old Go snapshot becomes the controller's next editable rope. Pin a read-only `snapshot` for the original, history, and worker reads. `Rope._readText` restores a leading BOM after Dart decoding. The controller's large `readText` path decodes the exported bytes directly. |
| [`Rope.computeFolds` and `_scan`](../../../../../plugins/code_forge/lib/code_forge/rope.dart#L164), [`_runAsyncFoldComputation`](../../../../../plugins/code_forge/lib/code_forge/code_area/renderer_folding.dart#L225) | Dispatch `folds` to a worker. Preserve the render attachment and content-version checks, and defer while edits are buffered. |
| [`_findMatchingBracket`](../../../../../plugins/code_forge/lib/code_forge/code_area/renderer_folding.dart#L500) and [`computeGuides` caller](../../../../../plugins/code_forge/lib/code_forge/code_area/renderer_gutter.dart#L292) | Map `matching_bracket_scalar` back to a scalar offset or null for Dart. For guides, preserve the existing `startLine`, `endLine`, `indentLevel`, and `leadingSpaces` fields and key the viewport cache by version, bounds, and tab size. |
| [`_extractWords`](../../../../../plugins/code_forge/lib/code_forge/controller/completion.dart#L167) and [word-cache completion](../../../../../plugins/code_forge/lib/code_forge/controller.dart#L153) | Dispatch `words` to a worker and publish the word cache only for the current content version. Check disposal and exercise rapid edits across overlapping requests. |

The host should capture a view under its document-store lock and release the lock before running a query. Keep full
scans off the UI thread. A viewport with very long lines or a bracket query with a distant mate can also warrant a
worker. The Dart/Tauri adapters need to cancel superseded or disposed requests and guard delivery by document ID,
view version, and request generation. Include caret, viewport, or tab size in the generation when they affect the
result. These methods are synchronous. Cancelling a queued request can drop its view, while an in-flight scan may
finish after cancellation and its result must be discarded.

The Go [`TestFoldBracketGuideAndWordResults`](../../../../../plugins/go_api/native/editor/editor_test.go#L145)
pins the derived-query results. The [Dart load tests](../../../../../test/pages/editor_load_test.dart) cover loading,
CRLF clean state, and save/undo transitions. The [completion tests](../../../../../test/features/editor_completion_test.dart)
cover the Dart YAML and script completion contract. These call sites still use the existing native bridge. Switch and
exercise them through the Rust host before removing `plugins/go_api/native/editor` or its FFI dispatch.

## Local verification

```shell
cargo test --offline --locked --manifest-path rewrite/Cargo.toml -p flclash-config-data --test document_queries
cargo test --offline --locked --manifest-path rewrite/Cargo.toml -p flclash-config-data --test document_compat
cargo test --offline --locked --manifest-path rewrite/Cargo.toml -p flclash-config-data --release --test document_compat -- --ignored --nocapture
```

[`document_queries.rs`](../../tests/document_queries.rs) ports the Go fixture and exercises the source-derived query
boundaries on the Rust API. With Rust 1.100.0 and Go and gomobile absent from `PATH`, all 13 cases failed on query
stubs and passed after the implementation was added.

[`document_compat.rs`](../../tests/document_compat.rs) ports the Go storage cases and adds UTF-16, upload cleanup,
release, editable forks, and 4,000 edits against a flat UTF-16 reference. The release fixture streams a synthetic YAML
profile with 33,554,409 input bytes. On Windows with Rust 1.100.0, one run took 60 ms to upload and open it and 34 ms
for 4,000 edits with viewport reads and 40 retained snapshots. The test process peaked at approximately 113 MiB of
working set, including the generated input fixture. That run measures the Rust storage layer.

With Go and gomobile absent from `PATH`, the Dart completion suite and offset/codec probes pass with the native build
hooks temporarily disabled. The stock editor page suite requires the Go native library and stops in its build hook.
