//! Single-line search editing. Layout uses UTF-8 bytes, platform input uses UTF-16
//! code units and keyboard operations move by extended grapheme clusters.
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Default)]
pub struct Search {
    text: String,
    anchor: usize,
    caret: usize,
    composition: Option<Composition>,
}

// Successive IME updates may target different spans. Keep the initial query
// and both endpoints until the platform confirms or cancels the preedit.
struct Composition {
    range: Range<usize>,
    original: String,
    anchor: usize,
    caret: usize,
}

#[derive(Clone, Copy)]
pub enum Step {
    Character,
    Word,
    Line,
}

fn byte_offset(text: &str, units: usize) -> usize {
    let mut offset = 0;
    for (i, ch) in text.char_indices() {
        if offset >= units {
            return i;
        }
        offset += ch.len_utf16();
    }
    text.len()
}

fn bytes(text: &str, range: Range<usize>) -> Range<usize> {
    let start = byte_offset(text, range.start);
    start..byte_offset(text, range.end).max(start)
}

impl Search {
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn anchor(&self) -> usize {
        self.anchor
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.composition.as_ref().map(|c| c.range.clone())
    }

    pub fn unmark(&mut self) {
        if self.composition.take().is_some() {
            self.normalize_selection();
        }
    }

    pub fn cancel_composition(&mut self) {
        if let Some(previous) = self.composition.take() {
            self.text = previous.original;
            self.anchor = previous.anchor;
            self.caret = previous.caret;
        }
    }

    fn next_boundary(&self, index: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .find(|&(i, _)| i >= index)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn normalize_selection(&mut self) {
        // A deletion can join clusters on opposite sides of the edit. Move
        // a collapsed caret past the new cluster and expand ranges outwards.
        let selection = self.selection();
        let end = self.next_boundary(selection.end);
        let start = if selection.is_empty() {
            end
        } else {
            self.hit_boundary(selection.start)
        };
        (self.anchor, self.caret) = if self.anchor > self.caret {
            (end, start)
        } else {
            (start, end)
        };
    }

    pub fn from_utf16(&self, range: Range<usize>) -> Range<usize> {
        bytes(&self.text, range)
    }

    pub fn utf16(&self, range: Range<usize>) -> Range<usize> {
        let start = self.text[..range.start].encode_utf16().count();
        start..start + self.text[range].encode_utf16().count()
    }

    pub fn select(&mut self, range: Range<usize>) {
        self.anchor = range.start;
        self.caret = range.end;
        if self.composition.is_none() {
            self.normalize_selection();
        }
    }

    pub fn replace(
        &mut self,
        range: Option<Range<usize>>,
        input: &str,
        composing: bool,
        relative_selection: Option<Range<usize>>,
    ) {
        // Windows can also signal cancellation with an implicit empty commit.
        // An explicit deletion, or a deletion outside composition, is an edit.
        if input.is_empty() && (composing || (range.is_none() && self.composition.is_some())) {
            self.cancel_composition();
            return;
        }
        let target = range
            .map(|r| self.from_utf16(r))
            .or_else(|| self.marked())
            .unwrap_or_else(|| self.selection());
        // Keep offsets stable even when pasting a tab or a line break.
        let input = input
            .replace(['\n', '\r', '\t', '\u{2028}', '\u{2029}'], " ")
            .replace(char::is_control, "");
        let start = target.start;
        let end = start + input.len();
        if composing {
            let composition = self.composition.get_or_insert_with(|| Composition {
                range: start..end,
                original: self.text.clone(),
                anchor: self.anchor,
                caret: self.caret,
            });
            composition.range = start..end;
        } else {
            self.composition = None;
        }
        self.text.replace_range(target, &input);
        self.select(
            relative_selection
                .map(|r| {
                    let r = bytes(&input, r);
                    start + r.start..start + r.end
                })
                .unwrap_or(end..end),
        );
    }

    /// Shaping may give a glyph inside a multi-codepoint emoji or combining sequence.
    pub fn hit_boundary(&self, index: usize) -> usize {
        if index >= self.text.len() {
            return self.text.len();
        }
        self.text
            .grapheme_indices(true)
            .rev()
            .find(|&(i, _)| i <= index)
            .map_or(0, |(i, _)| i)
    }

    pub fn select_word(&mut self) {
        let mut segments = self.text.split_word_bound_indices();
        if let Some((i, word)) = segments.find(|(i, word)| {
            let end = i + word.len();
            self.caret < end || end == self.text.len()
        }) {
            self.select(i..i + word.len());
        }
    }

    pub fn move_to(&mut self, index: usize, extend: bool) {
        self.unmark();
        self.caret = self.hit_boundary(index);
        if !extend {
            self.anchor = self.caret;
        }
    }

    pub fn navigate(&mut self, forward: bool, step: Step, extend: bool) {
        let range = self.selection();
        let pos = self.caret;
        let dest = match step {
            Step::Line => {
                if forward {
                    self.text.len()
                } else {
                    0
                }
            }
            Step::Word if forward => self
                .text
                .unicode_word_indices()
                .map(|(i, word)| i + word.len())
                .find(|&i| i > pos)
                .unwrap_or(self.text.len()),
            Step::Word => self
                .text
                .unicode_word_indices()
                .rev()
                .find(|&(i, _)| i < pos)
                .map_or(0, |(i, _)| i),
            Step::Character if !extend && !range.is_empty() => {
                if forward {
                    range.end
                } else {
                    range.start
                }
            }
            Step::Character if forward => self
                .text
                .grapheme_indices(true)
                .find(|&(i, _)| i > pos)
                .map_or(self.text.len(), |(i, _)| i),
            Step::Character => self
                .text
                .grapheme_indices(true)
                .rev()
                .find(|&(i, _)| i < pos)
                .map_or(0, |(i, _)| i),
        };
        self.move_to(dest, extend);
    }

    pub fn delete(&mut self, forward: bool, step: Step) {
        if self.selection().is_empty() {
            self.navigate(forward, step, true);
        }
        self.replace(None, "", false, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composition_replaces_only_the_marked_span() {
        let mut q = Search::default();
        q.replace(None, "🥝xy", false, None);
        q.replace(Some(2..3), "に", true, None);
        q.replace(None, "日本🦔", true, Some(2..4));
        assert_eq!(q.text(), "🥝日本🦔y");
        assert_eq!(q.utf16(q.marked().unwrap()), 2..6);
        assert_eq!(q.utf16(q.selection()), 4..6);
        q.replace(None, "日", false, None);
        assert_eq!(q.text(), "🥝日y");
        assert!(q.marked().is_none());
        assert_eq!(q.utf16(q.from_utf16(1..usize::MAX)), 2..4);
    }

    #[test]
    fn cancellation_restores_a_reversed_selection_but_deletion_and_commit_do_not() {
        let mut q = Search::default();
        q.replace(None, "🥝abc", false, None);
        q.navigate(false, Step::Character, false);
        q.navigate(false, Step::Character, true);
        for marked in [true, false] {
            q.replace(None, "に", true, None);
            q.replace(None, "日本", true, Some(1..2));
            q.replace(None, "", marked, None);
            assert_eq!(q.text(), "🥝abc");
            assert_eq!(q.utf16(q.selection()), 3..4);
            assert_eq!(q.caret(), q.selection().start);
            assert!(q.marked().is_none());
        }
        q.replace(None, "に", true, None);
        q.replace(None, "日", false, None);
        q.cancel_composition();
        assert_eq!(q.text(), "🥝a日c");
        q.replace(Some(3..4), "に", true, None);
        q.replace(Some(3..4), "", false, None);
        assert_eq!(q.text(), "🥝ac");
        q.delete(false, Step::Character);
        assert_eq!(q.text(), "🥝c");
    }

    #[test]
    fn joining_clusters_keeps_the_caret_after_the_new_grapheme() {
        let mut q = Search::default();
        for keyboard in [true, false] {
            q.replace(None, "🇳x🇴", false, None);
            if keyboard {
                q.navigate(false, Step::Line, false);
                q.navigate(true, Step::Character, false);
                q.delete(true, Step::Character);
            } else {
                q.replace(Some(2..3), "", false, None);
            }
            assert_eq!(q.text(), "🇳🇴");
            assert_eq!(q.caret(), q.text().len());
            q.delete(false, Step::Character);
            assert_eq!(q.text(), "");
        }
    }

    #[test]
    fn preedit_keeps_exact_offsets_until_unmarked() {
        let mut q = Search::default();
        q.replace(None, "e\u{301}x", true, Some(1..1));
        assert_eq!(q.selection(), 1..1);
        q.unmark();
        assert_eq!(q.utf16(q.selection()), 2..2);
        q.select(q.from_utf16(1..3));
        assert_eq!(q.utf16(q.selection()), 0..3);
        assert_eq!(&q.text()[q.from_utf16(1..2)], "\u{301}");
    }

    #[test]
    fn graphemes_and_reversed_selection() {
        let mut q = Search::default();
        q.replace(None, "a\u{301}👨‍👩‍👧‍👦🇳🇴", false, None);
        q.delete(false, Step::Character);
        q.navigate(false, Step::Character, true);
        assert_eq!(&q.text()[q.selection()], "👨‍👩‍👧‍👦");
        assert_eq!(q.caret(), q.selection().start);
        q.navigate(false, Step::Character, false);
        q.delete(true, Step::Character);
        q.delete(false, Step::Character);
        assert_eq!(q.text(), "");
    }

    #[test]
    fn hit_testing_preserves_graphemes_and_selects_words() {
        let mut q = Search::default();
        q.replace(None, "🌐 a\u{301}bc", false, None);
        assert_eq!(q.hit_boundary(6), 5);
        q.move_to(q.hit_boundary(6), false);
        q.select_word();
        assert_eq!(&q.text()[q.selection()], "a\u{301}bc");
    }

    #[test]
    fn paste_and_word_edits_stay_on_one_line() {
        let mut q = Search::default();
        q.replace(None, "blå\ngrønn\t🌱\0", false, None);
        assert_eq!(q.text(), "blå grønn 🌱");
        q.navigate(false, Step::Word, false);
        q.navigate(true, Step::Word, true);
        q.replace(None, "gul", false, None);
        assert_eq!(q.text(), "blå gul 🌱");
        q.navigate(false, Step::Line, false);
        q.delete(true, Step::Word);
        assert_eq!(q.text(), " gul 🌱");
    }

    #[test]
    fn unmark_keeps_text_and_cancellation_removes_preedit() {
        let mut q = Search::default();
        q.replace(None, "ø", true, None);
        q.unmark();
        q.replace(None, "a", true, Some(1..99));
        q.replace(None, "", true, None);
        assert_eq!(q.text(), "ø");
        assert!(q.marked().is_none());
    }
}
