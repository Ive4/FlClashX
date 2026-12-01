use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

use flclash_config_data::{
    MAX_PROFILE_BYTES,
    document::{
        DocumentId, DocumentStore, DocumentView, MAX_COMPLETION_WORD_BYTES, PreparedDocument,
        Utf16Offset,
    },
};
use flclash_contracts::{
    model::{AppError, ErrorCode, ProfileId, ProfileRevision, RequestId},
    wire::{
        EditorAction, EditorDocumentId, EditorFold, EditorGuide, EditorQuery, EditorReadReply,
        EditorWriteReply, ProfileQuery, ProfileReadReply, ReadReply, ReadRequest,
    },
};
use flclash_desktop_host::AttachmentCredential;
use uuid::Uuid;

use crate::AppCommandService;

const RELEASE_HISTORY: usize = 512;
const MAX_INDEX_LINES: u16 = 1024;
const MAX_TAB_SIZE: u8 = 16;

#[derive(Clone, Default)]
pub(crate) struct EditorDocuments(Arc<Mutex<Option<WindowDocuments>>>);

#[derive(Default)]
struct WindowDocuments {
    identity: Uuid,
    viewer: Option<AttachmentCredential>,
    page: Option<Uuid>,
    previous_pages: HashSet<Uuid>,
    store: DocumentStore,
    editors: HashMap<EditorDocumentId, Editor>,
    released: VecDeque<EditorDocumentId>,
}

pub struct EditorNavigation {
    documents: EditorDocuments,
    identity: Uuid,
}

impl EditorNavigation {
    pub fn attest(&self, page: Uuid) -> bool {
        let mut docs = self.documents.0.lock().unwrap();
        let Some(window) = docs
            .as_mut()
            .filter(|window| window.identity == self.identity)
        else {
            return false;
        };
        if let Some(current) = window.page {
            return current == page;
        }
        // A cancelled WebView2 navigation can report completion while the outgoing page is still visible.
        if !window.previous_pages.insert(page) {
            return false;
        }
        window.page = Some(page);
        true
    }
}

struct Editor {
    profile: ProfileId,
    revision: ProfileRevision,
    stage: EditorStage,
}

enum EditorStage {
    Opening(Uuid),
    Live(LiveEditor),
}

struct LiveEditor {
    id: DocumentId,
    original: DocumentView,
    generations: [u32; QueryKind::SameText as usize + 1],
}

impl LiveEditor {
    fn register(store: &mut DocumentStore, prepared: PreparedDocument) -> Result<Self, AppError> {
        let id = store.register_prepared(prepared).map_err(|_| invalid())?;
        let original = store.view(id).map_err(|_| stale())?;
        Ok(Self {
            id,
            original,
            generations: Default::default(),
        })
    }
}

#[derive(Clone, Copy)]
enum QueryKind {
    Bracket,
    Folds,
    Guides,
    WordCompletions,
    SameText,
}

#[derive(Clone)]
struct QueryKey {
    document: EditorDocumentId,
    version: u32,
    generation: u32,
    kind: QueryKind,
}

impl From<&EditorQuery> for QueryKey {
    fn from(query: &EditorQuery) -> Self {
        let (document, version, generation, kind) = match query {
            EditorQuery::MatchingBracket {
                document,
                version,
                generation,
                ..
            } => (document, version, generation, QueryKind::Bracket),
            EditorQuery::Folds {
                document,
                version,
                generation,
                ..
            } => (document, version, generation, QueryKind::Folds),
            EditorQuery::Guides {
                document,
                version,
                generation,
                ..
            } => (document, version, generation, QueryKind::Guides),
            EditorQuery::WordCompletions {
                document,
                version,
                generation,
                ..
            } => (document, version, generation, QueryKind::WordCompletions),
            EditorQuery::SameText {
                document,
                version,
                generation,
                ..
            } => (document, version, generation, QueryKind::SameText),
        };
        Self {
            document: document.clone(),
            version: *version,
            generation: *generation,
            kind,
        }
    }
}

#[derive(Clone)]
pub(crate) struct EditorWindow {
    documents: EditorDocuments,
    identity: Uuid,
}

impl EditorDocuments {
    pub(crate) fn open(&self, viewer: Option<AttachmentCredential>) {
        *self.0.lock().unwrap() = Some(WindowDocuments {
            identity: Uuid::new_v4(),
            viewer,
            ..Default::default()
        });
    }

    pub(crate) fn close(&self) {
        *self.0.lock().unwrap() = None;
    }

    pub(crate) fn navigation_started(&self, viewer: Option<AttachmentCredential>) {
        let mut docs = self.0.lock().unwrap();
        if let Some(window) = docs.as_mut().filter(|window| window.viewer == viewer) {
            window.identity = Uuid::new_v4();
            window.page = None;
            window.store = DocumentStore::default();
            window.editors.clear();
            window.released.clear();
        }
    }

    pub(crate) fn navigation(
        &self,
        viewer: Option<AttachmentCredential>,
    ) -> Option<EditorNavigation> {
        let docs = self.0.lock().unwrap();
        let identity = docs
            .as_ref()
            .filter(|window| window.viewer == viewer)?
            .identity;
        Some(EditorNavigation {
            documents: self.clone(),
            identity,
        })
    }

    pub(crate) fn window(
        &self,
        viewer: Option<AttachmentCredential>,
        page: Uuid,
    ) -> Result<EditorWindow, AppError> {
        let docs = self.0.lock().unwrap();
        let identity = docs
            .as_ref()
            .filter(|window| window.viewer == viewer && window.page == Some(page))
            .ok_or_else(stale)?
            .identity;
        Ok(EditorWindow {
            documents: self.clone(),
            identity,
        })
    }
}

impl EditorWindow {
    fn with_window<T>(
        &self,
        run: impl FnOnce(&mut WindowDocuments) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let mut docs = self.documents.0.lock().unwrap();
        let window = docs
            .as_mut()
            .filter(|window| window.identity == self.identity)
            .ok_or_else(stale)?;
        run(window)
    }

    pub(crate) async fn write(
        &self,
        service: &dyn AppCommandService,
        request: RequestId,
        action: EditorAction,
    ) -> Result<EditorWriteReply, AppError> {
        match action {
            EditorAction::Open { id, expected } => self.open(service, request, id, expected).await,
            EditorAction::Replace {
                document,
                version,
                start,
                end,
                text,
            } => {
                let window = self.clone();
                tokio::task::spawn_blocking(move || {
                    let text = textarea_text(text);
                    window
                        .with_window(|window| window.replace(document, version, start, end, &text))
                })
                .await
                .map_err(|_| stale())?
            }
            EditorAction::Release { document } => self.with_window(|window| {
                if let Some(editor) = window.editors.remove(&document)
                    && let EditorStage::Live(editor) = editor.stage
                {
                    window.store.release(editor.id);
                }
                if !window.released.contains(&document) {
                    if window.released.len() == RELEASE_HISTORY {
                        window.released.pop_front();
                    }
                    window.released.push_back(document.clone());
                }
                Ok(EditorWriteReply::Released { document })
            }),
        }
    }

    async fn open(
        &self,
        service: &dyn AppCommandService,
        request: RequestId,
        profile: ProfileId,
        revision: ProfileRevision,
    ) -> Result<EditorWriteReply, AppError> {
        let document = EditorDocumentId(request.0);
        let opening = Uuid::new_v4();
        let replay = self.with_window(|window| {
            if window.released.contains(&document) {
                return Err(stale());
            }
            if let Some(editor) = window.editors.get(&document) {
                if editor.profile != profile || editor.revision != revision {
                    return Err(invalid());
                }
                return match editor.stage {
                    EditorStage::Opening(_) => Err(conflict()),
                    EditorStage::Live(_) => Ok(true),
                };
            }
            window.editors.insert(
                document.clone(),
                Editor {
                    profile: profile.clone(),
                    revision: revision.clone(),
                    stage: EditorStage::Opening(opening),
                },
            );
            Ok(false)
        })?;
        if !replay {
            let prepared = prepare_profile(service, profile, revision).await;
            self.with_window(|window| {
                let editor = window.editors.get_mut(&document).ok_or_else(stale)?;
                if !matches!(editor.stage, EditorStage::Opening(pending) if pending == opening) {
                    return Err(stale());
                }
                let result =
                    prepared.and_then(|prepared| LiveEditor::register(&mut window.store, prepared));
                match result {
                    Ok(live) => editor.stage = EditorStage::Live(live),
                    Err(error) => {
                        window.editors.remove(&document);
                        return Err(error);
                    }
                }
                Ok(())
            })?;
        }
        Ok(EditorWriteReply::Opened {
            document,
            version: 0,
        })
    }

    pub(crate) async fn read(&self, query: EditorQuery) -> Result<EditorReadReply, AppError> {
        validate_query(&query)?;
        let key = QueryKey::from(&query);
        let (id, view, original) = self.with_window(|window| window.query(&key, &query))?;
        let window = self.clone();
        let worker_key = key.clone();
        let reply = tokio::task::spawn_blocking(move || -> Result<_, AppError> {
            window.with_window(|window| window.check_query(&worker_key, id))?;
            Ok(run_query(worker_key, query, &view, &original))
        })
        .await
        .map_err(|_| stale())??;
        self.with_window(|window| window.check_query(&key, id))?;
        Ok(reply)
    }
}

impl WindowDocuments {
    fn view(
        &mut self,
        document: &EditorDocumentId,
        version: u32,
    ) -> Result<(DocumentView, &mut LiveEditor), AppError> {
        let editor = self.editors.get_mut(document).ok_or_else(stale)?;
        let EditorStage::Live(live) = &mut editor.stage else {
            return Err(stale());
        };
        let view = self.store.view(live.id).map_err(|_| stale())?;
        if view.version() != u64::from(version) {
            return Err(conflict());
        }
        Ok((view, live))
    }

    fn replace(
        &mut self,
        document: EditorDocumentId,
        version: u32,
        start: u32,
        end: u32,
        text: &str,
    ) -> Result<EditorWriteReply, AppError> {
        let (view, live) = self.view(&document, version)?;
        let id = live.id;
        let (start, end, removed) = replacement_range(&view, start, end)?;
        if view.utf16_to_byte(view.len_utf16()) - removed + text.len() > MAX_PROFILE_BYTES
            || version == u32::MAX
        {
            return Err(invalid());
        }
        self.store
            .replace(id, start, end, text)
            .map_err(|_| invalid())?;
        let version = self.store.view(id).map_err(|_| stale())?.version() as u32;
        Ok(EditorWriteReply::Replaced { document, version })
    }

    fn query(
        &mut self,
        key: &QueryKey,
        query: &EditorQuery,
    ) -> Result<(DocumentId, DocumentView, DocumentView), AppError> {
        let (view, live) = self.view(&key.document, key.version)?;
        if let EditorQuery::SameText { start, end, .. } = query {
            replacement_range(&view, *start, *end)?;
        }
        let current = &mut live.generations[key.kind as usize];
        if key.generation <= *current {
            return Err(stale());
        }
        *current = key.generation;
        Ok((live.id, view, live.original.clone()))
    }

    fn check_query(&mut self, key: &QueryKey, id: DocumentId) -> Result<(), AppError> {
        let (_, live) = self.view(&key.document, key.version)?;
        if id != live.id || key.generation != live.generations[key.kind as usize] {
            return Err(stale());
        }
        Ok(())
    }
}

fn replacement_range(
    view: &DocumentView,
    start: u32,
    end: u32,
) -> Result<(Utf16Offset, Utf16Offset, usize), AppError> {
    let start = Utf16Offset(i64::from(start));
    let end = Utf16Offset(i64::from(end));
    let start_byte = view.utf16_to_byte(start);
    let end_byte = view.utf16_to_byte(end);
    if start > end
        || view.byte_to_utf16(start_byte) != Ok(start)
        || view.byte_to_utf16(end_byte) != Ok(end)
    {
        return Err(invalid());
    }
    Ok((start, end, end_byte - start_byte))
}

fn validate_query(query: &EditorQuery) -> Result<(), AppError> {
    match query {
        EditorQuery::Folds {
            line_count,
            tab_size,
            ..
        }
        | EditorQuery::Guides {
            line_count,
            tab_size,
            ..
        } if !(1..=MAX_INDEX_LINES).contains(line_count) || *tab_size > MAX_TAB_SIZE => {
            Err(invalid())
        }
        EditorQuery::WordCompletions { prefix, .. } if prefix.len() > MAX_COMPLETION_WORD_BYTES => {
            Err(invalid())
        }
        EditorQuery::SameText { text, .. } if text.len() > MAX_PROFILE_BYTES => Err(invalid()),
        _ => Ok(()),
    }
}

fn run_query(
    key: QueryKey,
    query: EditorQuery,
    view: &DocumentView,
    original: &DocumentView,
) -> EditorReadReply {
    let QueryKey {
        document,
        version,
        generation,
        ..
    } = key;
    match query {
        EditorQuery::MatchingBracket { offset, .. } => EditorReadReply::MatchingBracket {
            document,
            version,
            generation,
            offset: view
                .matching_bracket(Utf16Offset(i64::from(offset)))
                .map(|offset| offset.0 as u32),
        },
        EditorQuery::Folds {
            first_line,
            line_count,
            tab_size,
            ..
        } => {
            let first = first_line as usize;
            let end = first.saturating_add(usize::from(line_count));
            let folds = view
                .folds_in_lines(first..end, i64::from(tab_size))
                .into_iter()
                .map(|fold| EditorFold {
                    start_line: fold.start_line as u32,
                    end_line: fold.end_line as u32,
                })
                .collect();
            EditorReadReply::Folds {
                document,
                version,
                generation,
                folds,
            }
        }
        EditorQuery::Guides {
            first_line,
            line_count,
            tab_size,
            ..
        } => {
            let first = i64::from(first_line);
            let last = first + i64::from(line_count) - 1;
            let guides = view
                .guides(first, last, i64::from(tab_size))
                .into_iter()
                .map(|guide| EditorGuide {
                    start_line: guide.start_line as u32,
                    end_line: guide.end_line as u32,
                    indent_level: guide.indent_level as u32,
                    leading_spaces: guide.leading_spaces as u32,
                })
                .collect();
            EditorReadReply::Guides {
                document,
                version,
                generation,
                guides,
            }
        }
        EditorQuery::WordCompletions { prefix, .. } => EditorReadReply::WordCompletions {
            document,
            version,
            generation,
            words: view.word_completions(&prefix),
        },
        EditorQuery::SameText {
            start, end, text, ..
        } => EditorReadReply::SameText {
            document,
            version,
            generation,
            same: view.same_text_after_replace(
                original,
                Utf16Offset(i64::from(start)),
                Utf16Offset(i64::from(end)),
                &textarea_text(text),
            ),
        },
    }
}

async fn prepare_profile(
    service: &dyn AppCommandService,
    id: ProfileId,
    revision: ProfileRevision,
) -> Result<PreparedDocument, AppError> {
    let ReadReply::Profiles {
        reply: ProfileReadReply::Detail { detail },
    } = service
        .read(ReadRequest::Profiles {
            query: ProfileQuery::Detail { id },
        })
        .await?
    else {
        return Err(invalid());
    };
    if detail.summary.draft_revision != revision {
        return Err(conflict());
    }
    tokio::task::spawn_blocking(move || {
        let content = detail.draft.content;
        if content.len() > MAX_PROFILE_BYTES {
            return Err(invalid());
        }
        let content = textarea_text(content);
        PreparedDocument::from_utf8(content.as_bytes()).map_err(|_| invalid())
    })
    .await
    .map_err(|_| stale())?
}

fn textarea_text(text: String) -> String {
    if text.contains('\r') {
        return text.replace("\r\n", "\n").replace('\r', "\n");
    }
    text
}

fn stale() -> AppError {
    AppError::new(ErrorCode::StaleSession)
}

fn conflict() -> AppError {
    AppError::new(ErrorCode::VersionConflict)
}

fn invalid() -> AppError {
    AppError::new(ErrorCode::ValidationFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_captured_query_loses_its_fence_on_newer_work_and_window_close() {
        let documents = EditorDocuments::default();
        documents.open(None);
        let page = Uuid::new_v4();
        assert!(documents.navigation(None).unwrap().attest(page));
        let window = documents.window(None, page).unwrap();
        let handle = EditorDocumentId(Uuid::new_v4());
        let bracket = |generation| EditorQuery::MatchingBracket {
            document: handle.clone(),
            version: 0,
            generation,
            offset: 2,
        };
        let first = bracket(1);
        let first_key = QueryKey::from(&first);
        let second = bracket(2);
        let second_key = QueryKey::from(&second);
        let words = EditorQuery::WordCompletions {
            document: handle.clone(),
            version: 0,
            generation: 1,
            prefix: String::new(),
        };
        let words_key = QueryKey::from(&words);
        let (id, captured, _) = window
            .with_window(|window| {
                let prepared = PreparedDocument::from_utf8("😃[ ]".as_bytes()).unwrap();
                let live = LiveEditor::register(&mut window.store, prepared)?;
                window.editors.insert(
                    handle.clone(),
                    Editor {
                        profile: ProfileId("1".into()),
                        revision: ProfileRevision("0".into()),
                        stage: EditorStage::Live(live),
                    },
                );
                window.query(&first_key, &first)
            })
            .unwrap();
        window
            .with_window(|window| {
                window.query(&words_key, &words)?;
                window.query(&second_key, &second)?;
                assert_eq!(window.check_query(&first_key, id), Err(stale()));
                assert_eq!(window.check_query(&words_key, id), Ok(()));
                window.replace(handle.clone(), 0, 3, 4, "x")?;
                assert_eq!(window.check_query(&second_key, id), Err(conflict()));
                assert_eq!(window.check_query(&words_key, id), Err(conflict()));

                let prepared = PreparedDocument::from_utf8(b"[reopened]").unwrap();
                let reopened = LiveEditor::register(&mut window.store, prepared)?;
                window.store.release(id);
                window.editors.get_mut(&handle).unwrap().stage = EditorStage::Live(reopened);
                let (new_id, _, _) = window.query(&second_key, &second)?;
                assert_eq!(window.check_query(&second_key, id), Err(stale()));
                assert_eq!(window.check_query(&second_key, new_id), Ok(()));
                Ok(())
            })
            .unwrap();
        documents.close();
        documents.open(None);
        assert_eq!(
            captured.matching_bracket(Utf16Offset(2)),
            Some(Utf16Offset(4))
        );
        assert_eq!(
            window.with_window(|window| window.check_query(&second_key, id)),
            Err(stale())
        );
    }
}
