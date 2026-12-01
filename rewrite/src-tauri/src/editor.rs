use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex},
};

use flclash_config_data::{
    MAX_PROFILE_BYTES,
    document::{DocumentId, DocumentStore, DocumentView, PreparedDocument, Utf16Offset},
};
use flclash_contracts::{
    model::{AppError, ErrorCode, ProfileId, ProfileRevision, RequestId},
    wire::{
        EditorAction, EditorDocumentId, EditorQuery, EditorReadReply, EditorWriteReply,
        ProfileQuery, ProfileReadReply, ReadReply, ReadRequest,
    },
};
use flclash_desktop_host::AttachmentCredential;
use uuid::Uuid;

use crate::AppCommandService;

const RELEASE_HISTORY: usize = 512;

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
    Live { id: DocumentId, generation: u32 },
}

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
                let window = Self {
                    documents: self.documents.clone(),
                    identity: self.identity,
                };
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
                    && let EditorStage::Live { id, .. } = editor.stage
                {
                    window.store.release(id);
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
                    EditorStage::Live { .. } => Ok(true),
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
                let result = prepared.and_then(|prepared| {
                    window
                        .store
                        .register_prepared(prepared)
                        .map_err(|_| invalid())
                });
                match result {
                    Ok(id) => editor.stage = EditorStage::Live { id, generation: 0 },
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
        let EditorQuery::MatchingBracket {
            document,
            version,
            generation,
            offset,
        } = query;
        let view = self.with_window(|window| window.query(&document, version, generation))?;
        let matched = tokio::task::spawn_blocking(move || {
            view.matching_bracket(Utf16Offset(i64::from(offset)))
                .map(|offset| offset.0 as u32)
        })
        .await
        .map_err(|_| stale())?;
        self.with_window(|window| window.check_query(&document, version, generation))?;
        Ok(EditorReadReply::MatchingBracket {
            document,
            version,
            generation,
            offset: matched,
        })
    }
}

impl WindowDocuments {
    fn view(
        &mut self,
        document: &EditorDocumentId,
        version: u32,
    ) -> Result<(DocumentId, DocumentView, &mut u32), AppError> {
        let editor = self.editors.get_mut(document).ok_or_else(stale)?;
        let EditorStage::Live { id, generation } = &mut editor.stage else {
            return Err(stale());
        };
        let view = self.store.view(*id).map_err(|_| stale())?;
        if view.version() != u64::from(version) {
            return Err(conflict());
        }
        Ok((*id, view, generation))
    }

    fn replace(
        &mut self,
        document: EditorDocumentId,
        version: u32,
        start: u32,
        end: u32,
        text: &str,
    ) -> Result<EditorWriteReply, AppError> {
        let (id, view, _) = self.view(&document, version)?;
        let start = Utf16Offset(i64::from(start));
        let end = Utf16Offset(i64::from(end));
        let start_byte = view.utf16_to_byte(start);
        let end_byte = view.utf16_to_byte(end);
        if start > end
            || view.byte_to_utf16(start_byte) != Ok(start)
            || view.byte_to_utf16(end_byte) != Ok(end)
            || view.utf16_to_byte(view.len_utf16()) - (end_byte - start_byte) + text.len()
                > MAX_PROFILE_BYTES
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
        document: &EditorDocumentId,
        version: u32,
        generation: u32,
    ) -> Result<DocumentView, AppError> {
        let (_, view, current) = self.view(document, version)?;
        if generation <= *current {
            return Err(stale());
        }
        *current = generation;
        Ok(view)
    }

    fn check_query(
        &mut self,
        document: &EditorDocumentId,
        version: u32,
        generation: u32,
    ) -> Result<(), AppError> {
        let (_, _, current) = self.view(document, version)?;
        if generation != *current {
            return Err(stale());
        }
        Ok(())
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
        let captured = window
            .with_window(|window| {
                let id = window.store.create("😃[ ]").unwrap();
                window.editors.insert(
                    handle.clone(),
                    Editor {
                        profile: ProfileId("1".into()),
                        revision: ProfileRevision("0".into()),
                        stage: EditorStage::Live { id, generation: 0 },
                    },
                );
                window.query(&handle, 0, 1)
            })
            .unwrap();
        window
            .with_window(|window| {
                window.query(&handle, 0, 2)?;
                assert_eq!(window.check_query(&handle, 0, 1), Err(stale()));
                window.replace(handle.clone(), 0, 3, 4, "x")?;
                assert_eq!(window.check_query(&handle, 0, 2), Err(conflict()));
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
            window.with_window(|window| window.check_query(&handle, 0, 2)),
            Err(stale())
        );
    }
}
