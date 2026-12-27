//! JBash: how `read` splits a line.
use std::ops::Range;

/// Splits a line at the characters of `IFS`, except at protected ones.
pub struct Words<'a> {
    text: &'a str,
    /// The places of protected characters, in order.
    protected: &'a [usize],
    ifs: &'a str,
    at: usize,
}

impl<'a> Words<'a> {
    /// Starts with the first word.
    pub fn new(text: &'a str, protected: &'a [usize], ifs: &'a str) -> Self {
        let mut words = Self {
            text,
            protected,
            ifs,
            at: 0,
        };
        words.skip_blanks();
        words
    }

    /// The character at a place that separates words, and whether it is a blank.
    fn separator(&self, at: usize) -> Option<(char, bool)> {
        let c = self.text[at..].chars().next()?;
        (self.ifs.contains(c) && self.protected.binary_search(&at).is_err())
            .then_some((c, matches!(c, ' ' | '\t' | '\n')))
    }

    fn skip_blanks(&mut self) {
        while let Some((_, true)) = self.separator(self.at) {
            self.at += 1;
        }
    }

    fn range(&mut self) -> Option<Range<usize>> {
        let text = self.text;
        if self.at == text.len() {
            return None;
        }
        let start = self.at;
        let mut end = text.len();
        for (at, c) in text[start..].char_indices() {
            if self.ifs.contains(c)
                && let Some((c, blank)) = self.separator(start + at)
            {
                end = start + at;
                self.at = end + c.len_utf8();
                self.skip_blanks();
                // Blanks around another separator belong to it.
                if blank && let Some((c, false)) = self.separator(self.at) {
                    self.at += c.len_utf8();
                    self.skip_blanks();
                }
                return Some(start..end);
            }
        }
        self.at = end;
        Some(start..end)
    }

    /// The next word.
    pub fn next_word(&mut self) -> Option<&'a str> {
        self.range().map(|range| &self.text[range])
    }

    /// The last variable gets all that is left, without the separator after a last word.
    pub fn rest(&mut self) -> &'a str {
        let start = self.at;
        let Some(word) = self.range() else {
            return "";
        };
        if self.at == self.text.len() {
            return &self.text[word];
        }
        // Here a backslash protects no blank.
        let blank = |c| matches!(c, ' ' | '\t' | '\n') && self.ifs.contains(c);
        self.text[start..].trim_end_matches(blank)
    }
}
