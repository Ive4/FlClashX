mod queries;
mod rope;

use std::collections::HashMap;
use std::fmt;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

pub use queries::{FoldRange, GuideBlock, MAX_COMPLETION_WORD_BYTES};
use rope::{Measures, Rope, Unit};

const BRACKETS: [u8; 6] = *b"{}[]()";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DocumentId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct UploadId(u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Utf16Offset(pub i64);

impl Utf16Offset {
    fn from_index(index: usize) -> Self {
        Self(index.try_into().expect("document offsets fit in i64"))
    }

    fn index(self) -> usize {
        nonnegative_index(self.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LinePosition {
    pub line: usize,
    pub column: Utf16Offset,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DocumentError {
    InvalidUtf8,
    DisposedDocument,
    ReadOnlySnapshot,
    InvalidByteOffset(usize),
    InvalidUploadLength,
    UnexpectedUploadChunk,
    IncompleteUpload,
    UploadAllocation,
    IdExhausted,
    VersionExhausted,
}

impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::InvalidUtf8 => "document is not valid UTF-8",
            Self::DisposedDocument => "editor document is disposed",
            Self::ReadOnlySnapshot => "editor snapshot is read-only",
            Self::InvalidByteOffset(offset) => {
                return write!(f, "invalid editor UTF-8 byte offset {offset}");
            }
            Self::InvalidUploadLength => "invalid editor upload length",
            Self::UnexpectedUploadChunk => "unexpected editor upload chunk",
            Self::IncompleteUpload => "incomplete editor upload",
            Self::UploadAllocation => "could not allocate editor upload buffer",
            Self::IdExhausted => "editor handle IDs exhausted",
            Self::VersionExhausted => "editor document versions exhausted",
        })
    }
}

impl std::error::Error for DocumentError {}

#[derive(Default)]
pub struct DocumentStore {
    documents: HashMap<DocumentId, Entry>,
    uploads: HashMap<UploadId, Upload>,
}

struct Entry {
    view: DocumentView,
    read_only: bool,
}

struct Upload {
    expected: usize,
    bytes: Vec<u8>,
}

#[derive(Clone)]
pub struct DocumentView {
    rope: Rope,
    version: u64,
}

pub struct PreparedDocument(Rope);

impl PreparedDocument {
    pub fn from_utf8(bytes: &[u8]) -> Result<Self, DocumentError> {
        let text = std::str::from_utf8(bytes).map_err(|_| DocumentError::InvalidUtf8)?;
        Ok(Self(Rope::from_loaded_text(text)))
    }
}

impl DocumentStore {
    pub fn create(&mut self, text: &str) -> Result<DocumentId, DocumentError> {
        self.register_new(Rope::from_text(text))
    }

    pub fn open_utf8(&mut self, bytes: &[u8]) -> Result<DocumentId, DocumentError> {
        self.register_prepared(PreparedDocument::from_utf8(bytes)?)
    }

    pub fn register_prepared(
        &mut self,
        document: PreparedDocument,
    ) -> Result<DocumentId, DocumentError> {
        self.register_new(document.0)
    }

    pub fn begin_upload(&mut self, length: i64) -> Result<UploadId, DocumentError> {
        let expected = usize::try_from(length)
            .ok()
            .filter(|length| *length <= isize::MAX as usize)
            .ok_or(DocumentError::InvalidUploadLength)?;
        let id = UploadId(next_id()?);
        self.uploads.insert(
            id,
            Upload {
                expected,
                bytes: Vec::new(),
            },
        );
        Ok(id)
    }

    pub fn upload_chunk(&mut self, id: UploadId, bytes: &[u8]) -> Result<(), DocumentError> {
        let upload = self
            .uploads
            .get_mut(&id)
            .ok_or(DocumentError::UnexpectedUploadChunk)?;
        if bytes.len() > upload.expected - upload.bytes.len() {
            return Err(DocumentError::UnexpectedUploadChunk);
        }
        upload
            .bytes
            .try_reserve(bytes.len())
            .map_err(|_| DocumentError::UploadAllocation)?;
        upload.bytes.extend_from_slice(bytes);
        Ok(())
    }

    pub fn take_upload(&mut self, id: UploadId) -> Result<Vec<u8>, DocumentError> {
        self.uploads
            .remove(&id)
            .filter(|upload| upload.bytes.len() == upload.expected)
            .map(|upload| upload.bytes)
            .ok_or(DocumentError::IncompleteUpload)
    }

    pub fn finish_upload(&mut self, id: UploadId) -> Result<DocumentId, DocumentError> {
        let bytes = self.take_upload(id)?;
        self.open_utf8(&bytes)
    }

    pub fn discard_upload(&mut self, id: UploadId) {
        self.uploads.remove(&id);
    }

    pub fn view(&self, id: DocumentId) -> Result<DocumentView, DocumentError> {
        self.documents
            .get(&id)
            .map(|entry| entry.view.clone())
            .ok_or(DocumentError::DisposedDocument)
    }

    pub fn snapshot(&mut self, id: DocumentId) -> Result<DocumentId, DocumentError> {
        self.register(self.view(id)?, true)
    }

    pub fn fork(&mut self, id: DocumentId) -> Result<DocumentId, DocumentError> {
        self.register(self.view(id)?, false)
    }

    pub fn replace(
        &mut self,
        id: DocumentId,
        start: Utf16Offset,
        end: Utf16Offset,
        text: &str,
    ) -> Result<(), DocumentError> {
        let entry = self
            .documents
            .get_mut(&id)
            .ok_or(DocumentError::DisposedDocument)?;
        if entry.read_only {
            return Err(DocumentError::ReadOnlySnapshot);
        }
        let range = entry.view.byte_range(start, end);
        if range.is_empty() && text.is_empty() {
            return Ok(());
        }
        let version = entry
            .view
            .version
            .checked_add(1)
            .ok_or(DocumentError::VersionExhausted)?;
        entry.view = DocumentView {
            rope: entry.view.rope.replace(range, text),
            version,
        };
        Ok(())
    }

    pub fn release(&mut self, id: DocumentId) {
        self.documents.remove(&id);
    }

    fn register_new(&mut self, rope: Rope) -> Result<DocumentId, DocumentError> {
        self.register(DocumentView { rope, version: 0 }, false)
    }

    fn register(
        &mut self,
        view: DocumentView,
        read_only: bool,
    ) -> Result<DocumentId, DocumentError> {
        let id = DocumentId(next_id()?);
        self.documents.insert(id, Entry { view, read_only });
        Ok(id)
    }
}

impl DocumentView {
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn len_utf16(&self) -> Utf16Offset {
        Utf16Offset::from_index(self.rope.measures().utf16)
    }

    pub fn utf16_to_byte(&self, offset: Utf16Offset) -> usize {
        self.rope.at(Unit::Utf16, offset.index()).bytes
    }

    pub fn byte_to_utf16(&self, offset: usize) -> Result<Utf16Offset, DocumentError> {
        let position = self.rope.at(Unit::Bytes, offset);
        if position.bytes != offset {
            return Err(DocumentError::InvalidByteOffset(offset));
        }
        Ok(Utf16Offset::from_index(position.utf16))
    }

    pub fn scalar_to_utf16(&self, offset: i64) -> Utf16Offset {
        Utf16Offset::from_index(self.rope.at(Unit::Scalars, nonnegative_index(offset)).utf16)
    }

    pub fn utf16_to_scalar(&self, offset: Utf16Offset) -> usize {
        self.rope.at(Unit::Utf16, offset.index()).scalars
    }

    pub fn text(&self) -> String {
        self.rope.text(0..self.rope.measures().bytes)
    }

    pub fn utf8_bytes(&self) -> Vec<u8> {
        self.text().into_bytes()
    }

    pub fn slice(&self, start: Utf16Offset, end: Utf16Offset) -> String {
        self.rope.text(self.byte_range(start, end))
    }

    pub fn line_count(&self) -> usize {
        self.rope.measures().line_breaks + 1
    }

    pub fn line_at_offset(&self, offset: Utf16Offset) -> usize {
        self.rope.at(Unit::Utf16, offset.index()).line_breaks
    }

    pub fn line_start_offset(&self, line: i64) -> Utf16Offset {
        Utf16Offset::from_index(self.rope.at(Unit::LineBreaks, self.clamp_line(line)).utf16)
    }

    pub fn line(&self, line: i64) -> String {
        let (start, end) = self.line_content_bounds(self.clamp_line(line));
        self.rope.text(start.bytes..end)
    }

    pub fn lines(&self, start: i64, end: i64) -> Vec<String> {
        let start = nonnegative_index(start);
        let end = nonnegative_index(end).min(self.line_count());
        if start >= end {
            return Vec::new();
        }
        let first = self.rope.at(Unit::LineBreaks, start).bytes;
        let last = self.rope.at(Unit::LineBreaks, end).bytes;
        self.rope
            .text(first..last)
            .lines()
            .chain(std::iter::once(""))
            .take(end - start)
            .map(str::to_owned)
            .collect()
    }

    pub fn position(&self, offset: Utf16Offset) -> LinePosition {
        let at = self.rope.at(Unit::Utf16, offset.index());
        let line = at.line_breaks;
        let (start, end) = self.line_content_bounds(line);
        let visible = self.clamp_to_content_end(at, end);
        LinePosition {
            line,
            column: Utf16Offset::from_index(visible.utf16 - start.utf16),
        }
    }

    pub fn offset_at_position(&self, line: i64, column: Utf16Offset) -> Utf16Offset {
        let (start, end) = self.line_content_bounds(self.clamp_line(line));
        let at = self
            .rope
            .at(Unit::Utf16, start.utf16.saturating_add(column.index()));
        Utf16Offset::from_index(self.clamp_to_content_end(at, end).utf16)
    }

    pub fn same_text(&self, original: &Self) -> bool {
        self.same_text_after_replace(original, Utf16Offset(0), Utf16Offset(0), "")
    }

    pub fn same_text_after_replace(
        &self,
        original: &Self,
        start: Utf16Offset,
        end: Utf16Offset,
        text: &str,
    ) -> bool {
        let range = self.byte_range(start, end);
        let current_size = self.rope.measures().bytes;
        let original_size = original.rope.measures().bytes;
        if original_size.checked_sub(text.len()) != Some(current_size - range.len()) {
            return false;
        }
        self.rope.equal_bytes(0, &original.rope, 0, range.start)
            && original.rope.matches_bytes(range.start, text.as_bytes())
            && self.rope.equal_bytes(
                range.end,
                &original.rope,
                range.start + text.len(),
                current_size - range.end,
            )
    }

    fn byte_range(&self, start: Utf16Offset, end: Utf16Offset) -> Range<usize> {
        self.utf16_to_byte(start)..self.utf16_to_byte(end.max(start))
    }

    fn clamp_line(&self, line: i64) -> usize {
        nonnegative_index(line).min(self.rope.measures().line_breaks)
    }

    fn line_content_bounds(&self, line: usize) -> (Measures, usize) {
        let start = self.rope.at(Unit::LineBreaks, line);
        let mut end = self.rope.at(Unit::LineBreaks, line + 1).bytes;
        if line < self.rope.measures().line_breaks {
            end -= 1;
            if end > start.bytes && self.rope.byte_at(end - 1) == b'\r' {
                end -= 1;
            }
        }
        (start, end)
    }

    fn clamp_to_content_end(&self, at: Measures, end: usize) -> Measures {
        if at.bytes > end {
            self.rope.at(Unit::Bytes, end)
        } else {
            at
        }
    }
}

fn nonnegative_index(index: i64) -> usize {
    index.max(0).try_into().unwrap_or(usize::MAX)
}

fn next_id() -> Result<u64, DocumentError> {
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);
    NEXT_ID
        .try_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .map_err(|_| DocumentError::IdExhausted)
}
