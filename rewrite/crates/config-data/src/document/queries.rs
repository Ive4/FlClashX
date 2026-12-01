// Based on the code_forge editor queries under plugins/code_forge/LICENSE (MIT).
use std::collections::{HashMap, HashSet};
use std::ops::Range;

use super::rope::{Measures, Rope, Scan, Unit};
use super::{BRACKETS, DocumentView, Utf16Offset, nonnegative_index};

const GUIDE_LOOKBEHIND: usize = 500;
const WORD_LIMIT: usize = 5000;
const COMPLETION_LIMIT: usize = 100;
pub const MAX_COMPLETION_WORD_BYTES: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FoldRange {
    pub start_line: usize,
    pub end_line: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GuideBlock {
    pub start_line: usize,
    pub end_line: usize,
    pub indent_level: usize,
    pub leading_spaces: usize,
}

impl DocumentView {
    /// Scan the snapshot for folds with inclusive end lines. Use a worker for large documents.
    pub fn folds(&self, tab_size: i64) -> Vec<FoldRange> {
        self.folds_in_lines(0..self.line_count(), tab_size)
    }

    pub fn folds_in_lines(&self, lines: Range<usize>, tab_size: i64) -> Vec<FoldRange> {
        if lines.is_empty() || lines.start >= self.line_count() {
            return Vec::new();
        }
        let tab_size = nonnegative_index(tab_size);
        let start = self.rope.at(Unit::LineBreaks, lines.start).bytes;
        let mut scan = FoldScan {
            line: lines.start,
            ..Default::default()
        };
        self.rope.visit_chunks(
            start..self.rope.measures().bytes,
            Scan::Forward,
            |_, chunk| {
                for ch in chunk.chars() {
                    let in_window = scan.line < lines.end;
                    if ch == '\n' {
                        scan.finish_line(in_window);
                        if scan.line >= lines.end && !scan.has_open_folds() {
                            return false;
                        }
                        continue;
                    }
                    scan.indent.read(ch, tab_size);
                    if !ch.is_whitespace() && ch != '\u{feff}' {
                        scan.last = Some(ch);
                    }
                    scan.read_bracket(ch, in_window);
                }
                true
            },
        );
        scan.finish_line(scan.line < lines.end);
        for (start, _) in scan.colons {
            record_fold(&mut scan.ends, start, scan.last_content);
        }
        let mut folds: Vec<_> = scan
            .ends
            .into_iter()
            .map(|(start_line, end_line)| FoldRange {
                start_line,
                end_line,
            })
            .collect();
        folds.sort_unstable_by_key(|fold| fold.start_line);
        folds
    }

    /// Match in UTF-16 units, advancing offsets inside a surrogate pair to the next boundary.
    pub fn matching_bracket(&self, offset: Utf16Offset) -> Option<Utf16Offset> {
        self.bracket_match(Unit::Utf16, offset.0)
            .map(|at| Utf16Offset::from_index(at.utf16))
    }

    /// Match in Unicode scalar units for CodeForge's legacy rope interface.
    pub fn matching_bracket_scalar(&self, offset: i64) -> Option<usize> {
        self.bracket_match(Unit::Scalars, offset)
            .map(|at| at.scalars)
    }

    /// Read guides for inclusive visible line bounds. Each guide's end line is exclusive.
    pub fn guides(&self, first_line: i64, last_line: i64, tab_size: i64) -> Vec<GuideBlock> {
        let scan_start = self.clamp_line(first_line).saturating_sub(GUIDE_LOOKBEHIND);
        let last_line = self.clamp_line(last_line);
        if scan_start > last_line {
            return Vec::new();
        }
        let tab_size = nonnegative_index(tab_size);
        let total = self.line_count();
        let horizon = (last_line + 2).min(total);
        let lines = guide_lines(&self.rope, scan_start, last_line, horizon, tab_size);
        let open_end = if horizon < total {
            horizon
        } else {
            lines.last().map_or(0, |line| line.number + 1)
        };

        let mut blocks = Vec::new();
        let mut dedents: Vec<usize> = Vec::new();
        for (index, line) in lines.iter().enumerate().rev() {
            let columns = line.columns;
            // Keep the nearest nonblank line at or below this indent without rescanning interiors.
            while dedents
                .last()
                .is_some_and(|&next| lines[next].columns > columns)
            {
                dedents.pop();
            }
            let dedent = dedents.last().copied();
            dedents.push(index);
            if line.number > last_line || !matches!(line.last, '{' | '[' | '(' | ':') {
                continue;
            }
            let end_line = match line.bracket_end {
                Some(mate) if dedent.is_some_and(|next| lines[next].number < mate) => continue,
                Some(mate) => mate + 1,
                None => dedent.map_or(open_end, |next| lines[next - 1].number + 1),
            };
            if end_line > line.number + 1 {
                blocks.push(GuideBlock {
                    start_line: line.number,
                    end_line,
                    indent_level: columns.checked_div(tab_size).unwrap_or(0),
                    leading_spaces: columns,
                });
            }
        }
        blocks.reverse();
        blocks
    }

    /// Scan this snapshot for the legacy word list. Use a worker for large documents.
    pub fn words(&self) -> Vec<String> {
        self.word_index("", WORD_LIMIT, usize::MAX)
    }

    pub fn word_completions(&self, prefix: &str) -> Vec<String> {
        self.word_index(prefix, COMPLETION_LIMIT, MAX_COMPLETION_WORD_BYTES)
    }

    fn word_index(&self, prefix: &str, limit: usize, max_word_bytes: usize) -> Vec<String> {
        let mut words = HashSet::new();
        let mut word = String::new();
        let mut oversized = false;
        let mut finish_word = |word: &mut String, oversized: bool| {
            if !oversized
                && word
                    .as_bytes()
                    .first()
                    .is_some_and(|byte| !byte.is_ascii_digit())
                && word.starts_with(prefix)
                && !words.contains(word.as_str())
            {
                words.insert(std::mem::take(word));
            }
            word.clear();
            words.len() < limit
        };
        self.rope
            .visit_chunks(0..self.rope.measures().bytes, Scan::Forward, |_, chunk| {
                for ch in chunk.chars() {
                    if is_word_char(ch) {
                        oversized |= word.len().saturating_add(ch.len_utf8()) > max_word_bytes;
                        if !oversized {
                            word.push(ch);
                        }
                    } else {
                        if !finish_word(&mut word, oversized) {
                            return false;
                        }
                        oversized = false;
                    }
                }
                true
            });
        finish_word(&mut word, oversized);
        let mut words: Vec<_> = words.into_iter().collect();
        words.sort_unstable();
        words
    }

    fn bracket_match(&self, unit: Unit, offset: i64) -> Option<Measures> {
        let offset = usize::try_from(offset).ok()?;
        let at = self.rope.at(unit, offset);
        let size = self.rope.measures().bytes;
        if at.bytes == size {
            return None;
        }
        let mate = find_bracket_match(&self.rope, at.bytes, size)?;
        Some(self.rope.at(Unit::Bytes, mate))
    }
}

struct Bracket {
    kind: usize,
    opening: bool,
    mate: u8,
}

impl Bracket {
    fn from_byte(byte: u8) -> Option<Self> {
        let index = BRACKETS.iter().position(|&bracket| bracket == byte)?;
        let opening = index.is_multiple_of(2);
        Some(Self {
            kind: index / 2,
            opening,
            mate: BRACKETS[if opening { index + 1 } else { index - 1 }],
        })
    }
}

#[derive(Default)]
struct FoldBrackets {
    by_line: Vec<(usize, usize)>,
    untracked_depth: usize,
}

impl FoldBrackets {
    fn open(&mut self, line: Option<usize>) {
        if let Some(line) = line {
            if let Some((_, count)) = self.by_line.last_mut().filter(|(open, _)| *open == line) {
                *count += 1;
            } else {
                self.by_line.push((line, 1));
            }
        } else if !self.by_line.is_empty() {
            self.untracked_depth += 1;
        }
    }

    fn close(&mut self) -> Option<usize> {
        if self.untracked_depth > 0 {
            self.untracked_depth -= 1;
            return None;
        }
        let (line, count) = self.by_line.last_mut()?;
        let matched_line = *line;
        *count -= 1;
        if *count == 0 {
            self.by_line.pop();
        }
        Some(matched_line)
    }
}

fn find_bracket_match(rope: &Rope, offset: usize, size: usize) -> Option<usize> {
    let start = rope.byte_at(offset);
    let bracket = Bracket::from_byte(start)?;
    let (range, scan) = if bracket.opening {
        (offset + 1..size, Scan::BracketsForward)
    } else {
        (0..offset, Scan::BracketsBackward)
    };
    let mut depth = 1;
    let mut mate = None;
    rope.visit_chunks(range, scan, |base, chunk| {
        let visit = |(index, byte)| {
            if byte == start {
                depth += 1;
            } else if byte == bracket.mate {
                depth -= 1;
                if depth == 0 {
                    mate = Some(base + index);
                    return false;
                }
            }
            true
        };
        let mut bytes = chunk.bytes().enumerate();
        if bracket.opening {
            bytes.all(visit)
        } else {
            bytes.rev().all(visit)
        }
    });
    mate
}

#[derive(Default)]
struct Indent {
    columns: usize,
    ended: bool,
}

impl Indent {
    fn read(&mut self, ch: char, tab_size: usize) {
        if self.ended {
            return;
        }
        let width = match ch {
            ' ' => 1,
            '\t' if tab_size > 0 => tab_size - self.columns % tab_size,
            '\t' => 1,
            _ => {
                self.ended = true;
                return;
            }
        };
        self.columns = self.columns.saturating_add(width);
    }
}

#[derive(Default)]
struct FoldScan {
    ends: HashMap<usize, usize>,
    brackets: [FoldBrackets; 3],
    colons: Vec<(usize, usize)>,
    line: usize,
    indent: Indent,
    last: Option<char>,
    last_content: usize,
}

impl FoldScan {
    fn has_open_folds(&self) -> bool {
        !self.colons.is_empty() || self.brackets.iter().any(|stack| !stack.by_line.is_empty())
    }

    fn read_bracket(&mut self, ch: char, in_window: bool) {
        let Some(bracket) = u8::try_from(ch).ok().and_then(Bracket::from_byte) else {
            return;
        };
        let stack = &mut self.brackets[bracket.kind];
        if bracket.opening {
            stack.open(in_window.then_some(self.line));
        } else if let Some(start) = stack.close() {
            record_fold(&mut self.ends, start, self.line);
        }
    }

    fn finish_line(&mut self, in_window: bool) {
        if let Some(last) = self.last.take() {
            let columns = self.indent.columns;
            while let Some(&(start, indent)) = self.colons.last()
                && columns <= indent
            {
                self.colons.pop();
                record_fold(&mut self.ends, start, self.last_content);
            }
            if in_window && last == ':' {
                self.colons.push((self.line, columns));
            }
            self.last_content = self.line;
        }
        self.line += 1;
        self.indent = Indent::default();
    }
}

fn record_fold(ends: &mut HashMap<usize, usize>, start: usize, end: usize) {
    if start < end {
        let previous = ends.entry(start).or_insert(end);
        *previous = (*previous).min(end);
    }
}

struct GuideLine {
    number: usize,
    columns: usize,
    last: char,
    bracket_end: Option<usize>,
}

#[derive(Default)]
struct GuideBrackets {
    // Each candidate saves the raw depth to restore when that candidate closes.
    candidates: Vec<(usize, usize)>,
    raw_depth: usize,
}

impl GuideBrackets {
    fn has_candidate(&self) -> bool {
        !self.candidates.is_empty()
    }

    fn push_candidate(&mut self, line: usize) {
        self.candidates
            .push((line, std::mem::take(&mut self.raw_depth)));
    }

    fn read_raw(&mut self, opening: bool) -> Option<usize> {
        if self.has_candidate() {
            if opening {
                self.raw_depth += 1;
            } else if self.raw_depth > 0 {
                self.raw_depth -= 1;
            } else {
                let (line, enclosing_depth) = self.candidates.pop()?;
                self.raw_depth = enclosing_depth;
                return Some(line);
            }
        }
        None
    }
}

fn guide_lines(
    rope: &Rope,
    start: usize,
    last_visible: usize,
    end: usize,
    tab_size: usize,
) -> Vec<GuideLine> {
    let start_byte = rope.at(Unit::LineBreaks, start).bytes;
    let end_byte = rope.at(Unit::LineBreaks, end).bytes;
    let mut lines: Vec<GuideLine> = Vec::new();
    let mut brackets = <[GuideBrackets; 3]>::default();
    let mut line_start = start_byte;
    let mut number = start;
    let mut finish_line = |line_end| {
        let range = line_start..line_end;
        let line_number = number;
        line_start = line_end + 1;
        number += 1;
        let Some((last_byte, last)) = guide_tail(rope, range.clone()) else {
            return;
        };
        let columns = guide_indent(rope, range.start..last_byte, tab_size);
        let candidate = match last {
            '{' | '[' | '(' if line_number <= last_visible => Bracket::from_byte(last as u8),
            _ => None,
        };

        if brackets.iter().any(GuideBrackets::has_candidate) {
            // Visit each raw bracket at most once, then register the trailing opener as a candidate.
            let scan_end = if candidate.is_some() {
                last_byte
            } else {
                last_byte + last.len_utf8()
            };
            rope.visit_chunks(range.start..scan_end, Scan::BracketsForward, |_, chunk| {
                for bracket in chunk.bytes().filter_map(Bracket::from_byte) {
                    if let Some(opening) = brackets[bracket.kind].read_raw(bracket.opening) {
                        lines[opening].bracket_end = Some(line_number);
                    }
                }
                brackets.iter().any(GuideBrackets::has_candidate)
            });
        }
        if let Some(bracket) = candidate {
            brackets[bracket.kind].push_candidate(lines.len());
        }
        lines.push(GuideLine {
            number: line_number,
            columns,
            last,
            bracket_end: None,
        });
    };

    rope.visit_chunks(
        start_byte..end_byte,
        Scan::LineBreaksForward,
        |base, chunk| {
            for (offset, _) in chunk.match_indices('\n') {
                finish_line(base + offset);
            }
            true
        },
    );
    finish_line(end_byte);
    lines
}

fn guide_tail(rope: &Rope, range: Range<usize>) -> Option<(usize, char)> {
    let mut tail = None;
    rope.visit_chunks(range, Scan::NonBlankBackward, |base, chunk| {
        tail = chunk
            .char_indices()
            .rfind(|&(_, ch)| !ch.is_whitespace())
            .map(|(offset, ch)| (base + offset, ch));
        tail.is_none()
    });
    tail
}

fn guide_indent(rope: &Rope, range: Range<usize>, tab_size: usize) -> usize {
    let mut indent = Indent::default();
    rope.visit_chunks(range, Scan::Forward, |_, chunk| {
        chunk.chars().all(|ch| {
            indent.read(ch, tab_size);
            !indent.ended
        })
    });
    indent.columns
}

fn is_word_char(ch: char) -> bool {
    matches!(
        ch,
        '0'..='9' | 'A'..='Z' | 'a'..='z' | '_'
            | '\u{0590}'..='\u{05ff}'
            | '\u{0600}'..='\u{06ff}'
            | '\u{08a0}'..='\u{08ff}'
            | '\u{3040}'..='\u{309f}'
            | '\u{30a0}'..='\u{30ff}'
            | '\u{3400}'..='\u{4dbf}'
            | '\u{4e00}'..='\u{9fff}'
            | '\u{ac00}'..='\u{d7af}'
            | '\u{f900}'..='\u{faff}'
    )
}
