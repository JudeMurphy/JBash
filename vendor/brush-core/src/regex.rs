#![allow(clippy::needless_pass_by_value)]

use std::borrow::Cow;
use std::cell::RefCell;
use std::sync::Arc;

use crate::error;

/// JBash: a compiled regex. It is shared, since a clone would build all that a search keeps for
/// the next one anew.
struct Compiled {
    /// The pattern, whether it is case-insensitive, and whether it is multiline.
    key: (String, bool, bool),
    regex: Arc<fancy_regex::Regex>,
    /// Whether it may keep something from a search.
    used: bool,
}

/// JBash: what this thread has compiled.
struct RegexCache {
    /// The last used one is the last.
    regexes: Vec<Compiled>,
    /// How much text they have searched since only the last one kept anything, see `count`.
    searched: usize,
}

impl RegexCache {
    /// How many regexes stay compiled.
    const MOST: usize = 64;
    /// What a regex keeps grows with the text that it searches, for some to megabytes. After this
    /// many bytes of text in short lines, or a few long texts, all but the last one start anew.
    const TEXT: usize = 128 << 10;

    fn get(
        &mut self,
        key: &(String, bool, bool),
        length: usize,
    ) -> Option<Arc<fancy_regex::Regex>> {
        let at = self.regexes.iter().rposition(|other| other.key == *key)?;
        self.regexes[at..].rotate_left(1);
        self.count(length);
        Some(self.regexes.last()?.regex.clone())
    }

    fn add(&mut self, key: (String, bool, bool), regex: Arc<fancy_regex::Regex>, length: usize) {
        if self.regexes.len() == Self::MOST {
            self.regexes.remove(0);
        }
        let used = false;
        self.regexes.push(Compiled { key, regex, used });
        self.count(length);
    }

    /// Notes that the last one is to search a text of this length.
    fn count(&mut self, length: usize) {
        let Some((last, others)) = self.regexes.split_last_mut() else {
            return;
        };
        last.used = true;
        // Lines often repeat and build little. A long text counts more, for each KB as a whole.
        let length = length * length.div_ceil(1 << 10);
        self.searched += length;
        if self.searched > Self::TEXT {
            self.searched = length;
            for other in others.iter_mut().filter(|other| other.used) {
                // A clone shares what is compiled and keeps nothing yet.
                other.regex = Arc::new(fancy_regex::Regex::clone(&other.regex));
                other.used = false;
            }
        }
    }
}

thread_local! {
    static REGEX_CACHE: RefCell<RegexCache> = const {
        RefCell::new(RegexCache { regexes: vec![], searched: 0 })
    };
}

/// Represents a piece of a regular expression.
#[derive(Clone, Debug)]
pub(crate) enum RegexPiece {
    /// A pattern that should be interpreted as a regular expression.
    Pattern(String),
    /// A literal string that should be matched exactly.
    Literal(String),
}

impl RegexPiece {
    fn to_regex_str(&self) -> Cow<'_, str> {
        match self {
            Self::Pattern(s) => Cow::Borrowed(s.as_str()),
            Self::Literal(s) => escape_literal_regex_piece(s.as_str()),
        }
    }
}

type RegexWord = Vec<RegexPiece>;

/// Encapsulates a regular expression usable in the shell.
#[derive(Clone, Debug)]
pub struct Regex {
    pieces: RegexWord,
    case_insensitive: bool,
    multiline: bool,
}

impl From<RegexWord> for Regex {
    fn from(pieces: RegexWord) -> Self {
        Self {
            pieces,
            case_insensitive: false,
            multiline: false,
        }
    }
}

impl Regex {
    /// Sets the regular expression's case sensitivity.
    ///
    /// # Arguments
    ///
    /// * `value` - The new case sensitivity value.
    pub const fn set_case_insensitive(mut self, value: bool) -> Self {
        self.case_insensitive = value;
        self
    }

    /// Enables (or disables) multiline support for this pattern: `.` then also matches
    /// newline characters. `^` and `$` always anchor to the whole string, as in POSIX
    /// regular expressions, which have no line anchors.
    ///
    /// # Arguments
    ///
    /// * `value` - The new multiline value.
    pub const fn set_multiline(mut self, value: bool) -> Self {
        self.multiline = value;
        self
    }

    /// Computes if the regular expression matches the given string.
    ///
    /// # Arguments
    ///
    /// * `value` - The string to check for a match.
    pub fn matches(&self, value: &str) -> Result<Option<Vec<Option<String>>>, error::Error> {
        let regex_pattern: String = self
            .pieces
            .iter()
            .map(|piece| piece.to_regex_str())
            .collect();

        let re = compile_regex(
            regex_pattern,
            self.case_insensitive,
            self.multiline,
            value.len(),
        )?;

        Ok(re.captures(value)?.map(|captures| {
            captures
                .iter()
                .map(|c| c.map(|m| m.as_str().to_owned()))
                .collect()
        }))
    }
}

/// Compiles a regex, or takes the one from before.
///
/// # Arguments
///
/// * `length` - The length of the text that it is to search.
pub(crate) fn compile_regex(
    regex_str: String,
    case_insensitive: bool,
    multiline: bool,
    length: usize,
) -> Result<Arc<fancy_regex::Regex>, error::Error> {
    // Move regex_str into the key to avoid cloning on cache-hit path.
    let key = (regex_str, case_insensitive, multiline);

    if let Some(re) = REGEX_CACHE.with_borrow_mut(|cache| cache.get(&key, length)) {
        return Ok(re);
    }

    // Handle identified cases where a shell-supported regex isn't supported directly by
    // `fancy_regex` -- specifically, adding missing escape characters.
    let mut regex_str = add_missing_escape_chars_to_regex(key.0.as_str());

    // Handle multiline enablement.
    if multiline {
        // The fancy_regex crate internally seems to have flags that can be used
        // to enable multiline support, but they're not exposed via its
        // RegexBuilder. We instead just prefix with the right flags.
        let updated_str = std::format!("(?s){regex_str}");
        regex_str = updated_str.into();
    }

    let mut builder = fancy_regex::RegexBuilder::new(regex_str.as_ref());
    builder.case_insensitive(case_insensitive);

    let re = match builder.build() {
        Ok(re) => Arc::new(re),
        Err(e) => return Err(error::ErrorKind::InvalidRegexError(e, regex_str.to_string()).into()),
    };

    // Release borrow on key.0 before moving key into the cache.
    drop(regex_str);

    REGEX_CACHE.with_borrow_mut(|cache| cache.add(key, re.clone(), length));

    Ok(re)
}

fn add_missing_escape_chars_to_regex(s: &str) -> Cow<'_, str> {
    // We may see a character class with an unescaped '[' (open bracket) character. We need
    // to escape that character.
    let mut in_escape = false;
    let mut in_brackets = false;
    // A ']' in the first member position of a bracket expression (immediately after the
    // opening '[' or after the leading '^' that negates it) is a member of the
    // expression, not its terminator.
    let mut at_first_member = false;
    let mut insertion_positions = vec![];

    let mut peekable = s.char_indices().peekable();
    while let Some((byte_offset, c)) = peekable.next() {
        let next_is_colon = peekable.peek().is_some_and(|(_, c)| *c == ':');
        let was_at_first_member = at_first_member;
        at_first_member = false;

        match c {
            '[' if !in_escape && !in_brackets => {
                in_brackets = true;
                // A '^' here negates the expression; it isn't a member itself, so the
                // first member position is the one after it. Any later '^' is an
                // ordinary member.
                let _ = peekable.next_if(|(_, c)| *c == '^');
                at_first_member = true;
            }
            '[' if !in_escape && in_brackets && !next_is_colon => {
                // Need to escape.
                insertion_positions.push(byte_offset);
            }
            ']' if !in_escape && in_brackets && was_at_first_member => {
                // `fancy_regex` doesn't implement the rule that this ']' is a member;
                // escape it so it's a member there too, and so it can be the low end
                // of a range (e.g. `[]-a]`).
                insertion_positions.push(byte_offset);
            }
            ']' if !in_escape && in_brackets => {
                in_brackets = false;
            }
            _ => (),
        }

        in_escape = !in_escape && c == '\\';
    }

    if insertion_positions.is_empty() {
        return s.into();
    }

    let mut updated = s.to_owned();
    for pos in insertion_positions.iter().rev() {
        updated.insert(*pos, '\\');
    }

    updated.into()
}

fn escape_literal_regex_piece(s: &str) -> Cow<'_, str> {
    let mut result = String::new();

    for c in s.chars() {
        match c {
            c if regex_char_is_special(c) => {
                result.push('\\');
                result.push(c);
            }
            c => result.push(c),
        }
    }

    result.into()
}

pub(crate) const fn regex_char_is_special(c: char) -> bool {
    matches!(
        c,
        '\\' | '^' | '$' | '.' | '|' | '?' | '*' | '+' | '(' | ')' | '[' | ']' | '{' | '}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each use got a clone, which built all that a search keeps for the next one anew.
    #[test]
    fn a_compiled_regex_is_shared() {
        let compile = || compile_regex("a[0-9]".to_owned(), false, false, 1 << 20).unwrap();
        assert!(Arc::ptr_eq(&compile(), &compile()));
    }

    /// All 64 kept what their searches had built, some patterns 169 MB together.
    #[test]
    fn after_much_text_only_the_last_regex_keeps_what_it_built() {
        let compile = |length| {
            let regexes = (1..=12).map(|n| format!("a[0-9]{{{n}}}"));
            let compile = |regex| compile_regex(regex, false, false, length).unwrap();
            regexes.map(compile).collect::<Vec<_>>()
        };
        let kept = |old: &[Arc<_>], new: &[Arc<_>]| {
            let same = old.iter().zip(new).map(|(old, new)| Arc::ptr_eq(old, new));
            same.collect::<Vec<_>>()
        };
        // Each of these counts as 16 KB, so the ninth is too much.
        let some = compile(4 << 10);
        let again = compile(0);
        assert_eq!(kept(&some, &again), [[false; 4], [false; 4], [true; 4]].concat());
        // One long text is enough.
        let long = compile(60_000);
        assert_eq!(kept(&long, &compile(0)), [false; 12]);
        // Lines leave them as they are.
        let lines = compile(100);
        assert_eq!(kept(&lines, &compile(100)), [true; 12]);
    }

    #[test]
    fn test_add_missing_escape_chars_to_regex() {
        // Negative cases -- where we don't need to escape.
        assert_eq!(add_missing_escape_chars_to_regex("a[b]"), "a[b]");
        assert_eq!(add_missing_escape_chars_to_regex(r"a\[b\]"), r"a\[b\]");
        assert_eq!(add_missing_escape_chars_to_regex(r"a[b\[]"), r"a[b\[]");

        // Positive case -- where we need to escape.
        assert_eq!(add_missing_escape_chars_to_regex(r"a[b[]"), r"a[b\[]");
        assert_eq!(add_missing_escape_chars_to_regex(r"a[[]"), r"a[\[]");
    }

    #[test]
    fn test_leading_close_bracket_in_bracket_expression() {
        // A ']' in the first member position (after any '^') is a member of the bracket
        // expression, not its terminator, so the expression is still open after it.
        // It's escaped as well, since `fancy_regex` doesn't implement that rule; that
        // also makes it the low end of a range in `[]-a]`, as it is in a shell pattern.
        assert_eq!(add_missing_escape_chars_to_regex("[]]"), r"[\]]");
        assert_eq!(add_missing_escape_chars_to_regex("[^]]"), r"[^\]]");
        assert_eq!(add_missing_escape_chars_to_regex("[][]"), r"[\]\[]");
        assert_eq!(add_missing_escape_chars_to_regex("[^][]"), r"[^\]\[]");
        assert_eq!(add_missing_escape_chars_to_regex("[]a[]"), r"[\]a\[]");
        assert_eq!(add_missing_escape_chars_to_regex("[]-a]"), r"[\]-a]");

        // The rule only applies in the first member position: the ']' in `[a]` and the
        // already-escaped one in `[\]]` both close their expressions.
        assert_eq!(add_missing_escape_chars_to_regex("[a][]x]"), r"[a][\]x]");
        assert_eq!(add_missing_escape_chars_to_regex(r"[\]][]x]"), r"[\]][\]x]");

        // Only the '^' that negates the expression is skipped over; a later one is an
        // ordinary member, so the ']' after it terminates the expression.
        assert_eq!(add_missing_escape_chars_to_regex("[^^][ab]"), "[^^][ab]");
        assert_eq!(add_missing_escape_chars_to_regex("[^^][b[]"), r"[^^][b\[]");

        // A '^' outside a bracket expression doesn't open one.
        assert_eq!(add_missing_escape_chars_to_regex("^[a[]"), r"^[a\[]");
    }
}
