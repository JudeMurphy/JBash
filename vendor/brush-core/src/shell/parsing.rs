//! Parsing for shell instances.

use std::io::Read;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use crate::{Shell, extensions, trace_categories};

/// Whether any code so far has the name of a variable with a process number.
static NAMES_PROCESSES: AtomicBool = AtomicBool::new(false);

fn note_names(text: &[u8]) {
    let has = |name: &str| memchr::memmem::find(text, name.as_bytes()).is_some();
    if has("PID") && (has("BASHPID") || has("PPID")) {
        NAMES_PROCESSES.store(true, Ordering::Relaxed);
    }
}

/// JBash: whether somebody may compare or signal the processes of subshells.
pub(crate) fn names_processes() -> bool {
    NAMES_PROCESSES.load(Ordering::Relaxed)
}

impl<SE: extensions::ShellExtensions> Shell<SE> {
    /// Parses the given reader as a shell program, returning the resulting Abstract Syntax Tree
    /// for the program.
    pub fn parse<R: Read>(
        &self,
        mut reader: R,
    ) -> Result<brush_parser::ast::Program, brush_parser::ParseError> {
        let mut text = Vec::new();
        let _ = reader.read_to_end(&mut text);
        note_names(&text);
        // After an error the parser meets it again.
        let mut parser = create_parser(text.chain(reader), &self.parser_options());

        tracing::debug!(target: trace_categories::PARSE, "Parsing reader as program...");
        parser.parse_program()
    }

    /// JBash: parses a file as [`Self::parse`] does, from its text and a reader that tells
    /// again what ended it. After an error there's also the program of the lines before it.
    pub(crate) fn parse_file<R: Read>(
        &self,
        text: &[u8],
        reader: R,
    ) -> (
        Result<brush_parser::ast::Program, brush_parser::ParseError>,
        Option<brush_parser::ast::Program>,
    ) {
        let parsed = self.parse(text.chain(reader));
        let before = parsed.is_err().then(|| self.parse_before_error(text));
        (parsed, before)
    }

    /// JBash: the lines before the one that can't be parsed.
    pub(crate) fn parse_before_error(&self, mut text: &[u8]) -> brush_parser::ast::Program {
        // The reader stops at bytes that aren't UTF-8 before it has passed on the newline in
        // front of them, as in a script with packed data after its `exit`.
        if let Err(error) = std::str::from_utf8(text) {
            let lines = text[..error.valid_up_to()]
                .iter()
                .rposition(|byte| *byte == b'\n');
            text = &text[..lines.map_or(0, |at| at + 1)];
        }
        create_parser(text, &self.parser_options()).parse_program_before_error()
    }

    /// Parses a whole command string. As in bash, a here document whose end word is missing
    /// takes the rest of the string, with a warning.
    ///
    /// # Arguments
    ///
    /// * `text` - The command string.
    /// * `stderr` - Where to write the warning.
    pub fn parse_command_string(
        &self,
        text: &str,
        stderr: &mut impl std::io::Write,
    ) -> Result<brush_parser::ast::Program, brush_parser::ParseError> {
        self.parse(text.as_bytes()).or_else(|err| {
            let brush_parser::ParseError::Tokenizing {
                inner: brush_parser::TokenizerError::UnterminatedHereDocuments(words, _),
                ..
            } = &err
            else {
                return Err(err);
            };
            let words = words
                .replace(['`', '"', '\'', '\\'], "")
                .replace(", ", "\n");
            let line_end = if text.ends_with('\n') { "" } else { "\n" };
            let Ok(program) = self.parse(format!("{text}{line_end}{words}\n").as_bytes()) else {
                return Err(err);
            };
            let _ = writeln!(
                stderr,
                "warning: here document ended by the end of the command (wanted `{}')",
                words.replace('\n', ", ")
            );
            Ok(program)
        })
    }

    /// Parses the given string as a shell program, returning the resulting Abstract Syntax Tree
    /// for the program.
    ///
    /// # Arguments
    ///
    /// * `s` - The string to parse as a program.
    pub fn parse_string<S: Into<String>>(
        &self,
        s: S,
    ) -> Result<brush_parser::ast::Program, brush_parser::ParseError> {
        self.parse_shared_string(&s.into())
            .map(Arc::unwrap_or_clone)
    }

    /// Shares the immutable parsed program for repeated execution with the
    /// same parser options. Each execution still uses the current shell state.
    pub fn parse_shared_string(
        &self,
        s: &str,
    ) -> Result<Arc<brush_parser::ast::Program>, brush_parser::ParseError> {
        parse_string_impl(s, &self.parser_options())
    }

    /// Returns the options that should be used for parsing shell programs; reflects
    /// the current configuration state of the shell and may change over time.
    pub const fn parser_options(&self) -> brush_parser::ParserOptions {
        brush_parser::ParserOptions {
            enable_extended_globbing: self.options.extended_globbing,
            posix_mode: self.options.posix_mode,
            sh_mode: self.options.sh_mode,
            tilde_expansion_at_word_start: true,
            tilde_expansion_after_colon: false,
            parser_impl: self.parser_impl,
        }
    }
}

#[cached::macros::cached(
    max_size = 64,
    key = "(String, brush_parser::ParserOptions)",
    convert = r#"{ (s.to_owned(), parser_options.to_owned()) }"#
)]
fn parse_string_impl(
    s: &str,
    parser_options: &brush_parser::ParserOptions,
) -> Result<Arc<brush_parser::ast::Program>, brush_parser::ParseError> {
    note_names(s.as_bytes());
    let mut parser = create_parser(s.as_bytes(), parser_options);

    tracing::debug!(target: trace_categories::PARSE, "Parsing string as program...");
    parser.parse_program().map(Arc::new)
}

pub(super) fn create_parser<R: Read>(
    r: R,
    parser_options: &brush_parser::ParserOptions,
) -> brush_parser::Parser<std::io::BufReader<R>> {
    let reader = std::io::BufReader::new(r);
    brush_parser::Parser::new(reader, parser_options)
}
