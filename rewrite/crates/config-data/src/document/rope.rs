// Based on the code_forge editor rope under plugins/code_forge/LICENSE (MIT).
use std::ops::Range;
use std::sync::Arc;

use super::BRACKETS;

const CHUNK_BYTES: usize = 2048;

type Link = Option<Arc<Node>>;

#[derive(Clone)]
pub(super) struct Rope(Link);

struct Node {
    content: Content,
    measures: Measures,
    height: usize,
    has_brackets: bool,
    has_content: bool,
}

enum Content {
    Leaf(Box<str>),
    Branch(Arc<Node>, Arc<Node>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Unit {
    Bytes,
    Scalars,
    Utf16,
    LineBreaks,
}

#[derive(Clone, Copy)]
pub(super) enum Scan {
    Forward,
    BracketsForward,
    BracketsBackward,
    LineBreaksForward,
    NonBlankBackward,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Measures {
    pub bytes: usize,
    pub scalars: usize,
    pub utf16: usize,
    pub line_breaks: usize,
}

impl Measures {
    fn of_text(text: &str) -> Self {
        let mut measures = Self::default();
        for character in text.chars() {
            measures.push(character);
        }
        measures
    }

    fn push(&mut self, character: char) {
        self.bytes += character.len_utf8();
        self.scalars += 1;
        self.utf16 += character.len_utf16();
        self.line_breaks += usize::from(character == '\n');
    }

    fn count(self, unit: Unit) -> usize {
        match unit {
            Unit::Bytes => self.bytes,
            Unit::Scalars => self.scalars,
            Unit::Utf16 => self.utf16,
            Unit::LineBreaks => self.line_breaks,
        }
    }

    fn concat(self, other: Self) -> Self {
        Self {
            bytes: self.bytes + other.bytes,
            scalars: self.scalars + other.scalars,
            utf16: self.utf16 + other.utf16,
            line_breaks: self.line_breaks + other.line_breaks,
        }
    }
}

impl Rope {
    pub(super) fn from_text(text: &str) -> Self {
        Self::build(text, false)
    }

    pub(super) fn from_loaded_text(text: &str) -> Self {
        Self::build(text, true)
    }

    fn build(text: &str, normalize_crlf: bool) -> Self {
        Self((!text.is_empty()).then(|| Node::build(text, normalize_crlf)))
    }

    pub(super) fn measures(&self) -> Measures {
        self.0
            .as_ref()
            .map_or_else(Measures::default, |node| node.measures)
    }

    pub(super) fn at(&self, unit: Unit, index: usize) -> Measures {
        let Some(node) = &self.0 else {
            return Measures::default();
        };
        if index > node.measures.count(unit) {
            return node.measures;
        }
        node.at(unit, index)
    }

    pub(super) fn byte_at(&self, index: usize) -> u8 {
        self.0
            .as_ref()
            .expect("byte in nonempty rope")
            .byte_at(index)
    }

    pub(super) fn text(&self, range: Range<usize>) -> String {
        let mut result = String::with_capacity(range.len());
        self.visit_chunks(range, Scan::Forward, |_, text| {
            result.push_str(text);
            true
        });
        result
    }

    pub(super) fn visit_chunks(
        &self,
        range: Range<usize>,
        scan: Scan,
        mut visit: impl FnMut(usize, &str) -> bool,
    ) {
        if let Some(node) = &self.0 {
            node.visit(range, 0, scan, &mut |offset, text, part| {
                visit(offset, &text[part])
            });
        }
    }

    pub(super) fn replace(&self, range: Range<usize>, text: &str) -> Self {
        let (before, rest) = split(self.0.clone(), range.start);
        let (_, after) = split(rest, range.len());
        Self(join(join(before, Self::from_text(text).0), after))
    }

    pub(super) fn equal_bytes(
        &self,
        start: usize,
        other: &Self,
        other_start: usize,
        length: usize,
    ) -> bool {
        length == 0
            || Node::equal_bytes(
                self.0.as_deref().expect("range in nonempty rope"),
                start,
                other.0.as_deref().expect("range in nonempty rope"),
                other_start,
                length,
            )
    }

    pub(super) fn matches_bytes(&self, start: usize, mut expected: &[u8]) -> bool {
        expected.is_empty()
            || self.0.as_ref().expect("range in nonempty rope").visit(
                start..start + expected.len(),
                0,
                Scan::Forward,
                &mut |_, text, part| {
                    let Some(rest) = expected.strip_prefix(&text.as_bytes()[part]) else {
                        return false;
                    };
                    expected = rest;
                    true
                },
            )
    }
}

impl Node {
    fn build(text: &str, normalize_crlf: bool) -> Arc<Self> {
        if text.len() <= CHUNK_BYTES {
            let text = if normalize_crlf && text.contains("\r\n") {
                text.replace("\r\n", "\n").into_boxed_str()
            } else {
                text.into()
            };
            return Self::leaf(text);
        }
        let mut middle = text.ceil_char_boundary(text.len() / 2);
        // Keep each CRLF in one leaf so normalization needs no whole-file copy.
        if normalize_crlf && text.as_bytes()[middle - 1..=middle] == *b"\r\n" {
            middle += 1;
        }
        Self::branch(
            Self::build(&text[..middle], normalize_crlf),
            Self::build(&text[middle..], normalize_crlf),
        )
    }

    fn leaf(text: Box<str>) -> Arc<Self> {
        Arc::new(Self {
            measures: Measures::of_text(&text),
            height: 1,
            has_brackets: text.bytes().any(|byte| BRACKETS.contains(&byte)),
            has_content: text.chars().any(|ch| !ch.is_whitespace()),
            content: Content::Leaf(text),
        })
    }

    fn branch(left: Arc<Self>, right: Arc<Self>) -> Arc<Self> {
        Arc::new(Self {
            measures: left.measures.concat(right.measures),
            height: 1 + left.height.max(right.height),
            has_brackets: left.has_brackets || right.has_brackets,
            has_content: left.has_content || right.has_content,
            content: Content::Branch(left, right),
        })
    }

    fn children(&self) -> (&Arc<Self>, &Arc<Self>) {
        let Content::Branch(left, right) = &self.content else {
            unreachable!("an internal rope node has two children");
        };
        (left, right)
    }

    fn join(left: Arc<Self>, right: Arc<Self>) -> Arc<Self> {
        if left.height > right.height + 1 {
            let (head, tail) = left.children();
            return Self::balance(head.clone(), Self::join(tail.clone(), right));
        }
        if right.height > left.height + 1 {
            let (head, tail) = right.children();
            return Self::balance(Self::join(left, head.clone()), tail.clone());
        }
        if let (Content::Leaf(head), Content::Leaf(tail)) = (&left.content, &right.content)
            && head.len() + tail.len() <= CHUNK_BYTES
        {
            let mut text = String::with_capacity(head.len() + tail.len());
            text.push_str(head);
            text.push_str(tail);
            return Self::leaf(text.into_boxed_str());
        }
        Self::branch(left, right)
    }

    fn balance(left: Arc<Self>, right: Arc<Self>) -> Arc<Self> {
        if left.height > right.height + 1 {
            let (a, b) = left.children();
            if a.height >= b.height {
                return Self::branch(a.clone(), Self::branch(b.clone(), right));
            }
            let (middle_left, middle_right) = b.children();
            return Self::branch(
                Self::branch(a.clone(), middle_left.clone()),
                Self::branch(middle_right.clone(), right),
            );
        }
        if right.height > left.height + 1 {
            let (a, b) = right.children();
            if b.height >= a.height {
                return Self::branch(Self::branch(left, a.clone()), b.clone());
            }
            let (middle_left, middle_right) = a.children();
            return Self::branch(
                Self::branch(left, middle_left.clone()),
                Self::branch(middle_right.clone(), b.clone()),
            );
        }
        Self::branch(left, right)
    }

    fn at(&self, unit: Unit, index: usize) -> Measures {
        if index == 0 {
            return Measures::default();
        }
        if unit != Unit::LineBreaks && index == self.measures.count(unit) {
            return self.measures;
        }
        match &self.content {
            Content::Branch(left, right) => {
                let left_count = left.measures.count(unit);
                if index <= left_count {
                    left.at(unit, index)
                } else {
                    left.measures.concat(right.at(unit, index - left_count))
                }
            }
            Content::Leaf(text) => {
                let mut prefix = Measures::default();
                for character in text.chars() {
                    prefix.push(character);
                    if prefix.count(unit) >= index {
                        break;
                    }
                }
                prefix
            }
        }
    }

    fn byte_at(&self, index: usize) -> u8 {
        match &self.content {
            Content::Branch(left, _) if index < left.measures.bytes => left.byte_at(index),
            Content::Branch(left, right) => right.byte_at(index - left.measures.bytes),
            Content::Leaf(text) => text.as_bytes()[index],
        }
    }

    fn visit(
        &self,
        range: Range<usize>,
        base: usize,
        scan: Scan,
        visit: &mut impl FnMut(usize, &str, Range<usize>) -> bool,
    ) -> bool {
        let skip = match scan {
            Scan::Forward => false,
            Scan::BracketsForward | Scan::BracketsBackward => !self.has_brackets,
            Scan::LineBreaksForward => self.measures.line_breaks == 0,
            Scan::NonBlankBackward => !self.has_content,
        };
        if range.is_empty() || skip {
            return true;
        }
        match &self.content {
            Content::Leaf(text) => visit(base + range.start, text, range),
            Content::Branch(left, right) => {
                let middle = left.measures.bytes;
                let head = range.start..range.end.min(middle);
                let tail = range.start.saturating_sub(middle)..range.end.saturating_sub(middle);
                let mut parts = [(left, base, head), (right, base + middle, tail)];
                if matches!(scan, Scan::BracketsBackward | Scan::NonBlankBackward) {
                    parts.swap(0, 1);
                }
                parts
                    .into_iter()
                    .all(|(node, base, range)| node.visit(range, base, scan, visit))
            }
        }
    }

    fn containing_range(&self, mut start: usize, length: usize) -> (&Self, usize) {
        let mut node = self;
        while let Content::Branch(left, right) = &node.content {
            let middle = left.measures.bytes;
            if start >= middle {
                node = right;
                start -= middle;
            } else if length <= middle - start {
                node = left;
            } else {
                break;
            }
        }
        (node, start)
    }

    fn equal_bytes(
        left: &Self,
        left_start: usize,
        right: &Self,
        right_start: usize,
        length: usize,
    ) -> bool {
        let (left, left_start) = left.containing_range(left_start, length);
        let (right, right_start) = right.containing_range(right_start, length);
        if std::ptr::eq(left, right) && left_start == right_start {
            return true;
        }
        let first = match (&left.content, &right.content) {
            (Content::Leaf(left_text), Content::Leaf(right_text)) => {
                return left_text.as_bytes()[left_start..left_start + length]
                    == right_text.as_bytes()[right_start..right_start + length];
            }
            (Content::Branch(child, _), _) => child.measures.bytes - left_start,
            (_, Content::Branch(child, _)) => child.measures.bytes - right_start,
        };
        Self::equal_bytes(left, left_start, right, right_start, first)
            && Self::equal_bytes(
                left,
                left_start + first,
                right,
                right_start + first,
                length - first,
            )
    }
}

fn split(root: Link, offset: usize) -> (Link, Link) {
    if offset == 0 {
        return (None, root);
    }
    let root = root.expect("positive split offset in nonempty rope");
    if offset == root.measures.bytes {
        return (Some(root), None);
    }
    match &root.content {
        Content::Leaf(text) => (
            Some(Node::leaf(text[..offset].into())),
            Some(Node::leaf(text[offset..].into())),
        ),
        Content::Branch(left, right) => {
            let middle = left.measures.bytes;
            if offset < middle {
                let (before, after) = split(Some(left.clone()), offset);
                (before, join(after, Some(right.clone())))
            } else {
                let (before, after) = split(Some(right.clone()), offset - middle);
                (join(Some(left.clone()), before), after)
            }
        }
    }
}

fn join(left: Link, right: Link) -> Link {
    match (left, right) {
        (Some(left), Some(right)) => Some(Node::join(left, right)),
        (None, tree) | (tree, None) => tree,
    }
}
