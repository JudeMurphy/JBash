//! JBash: loops that mostly compute, print and read lines. After an ordinary first round a loop
//! is translated once, its variables get numbered places, and whole rounds run without looking
//! anything up. The functions it calls become a part of it.
//!
//! A round either ends or never happened. At whatever could fail, warn, leave the loop, start
//! a program or depend on something not known here, the round is undone and the interpreter runs
//! it. It also runs the last round that ended again, so everything a round leaves behind other
//! than variables (`$?`, `$_`, `$LINENO` and so on) comes from the interpreter alone.
//!
//! What the rounds print is written when others get a turn, and only files that can go back to
//! a place are read ahead.
use crate::{
    ExecutionParameters, ExecutionResult, Shell, ShellExtensions, ShellValue, commands, env,
    env::{EnvironmentLookup, EnvironmentScope},
    expansion,
    fields::Words,
    literal::literal,
    openfiles::OpenFile,
    quick,
    variables::{ShellValueLiteral, ShellVariable, ShellVariableUpdateTransform},
};
use brush_parser::ast::{
    self, ArithmeticExpr, BinaryOperator as Op, BinaryPredicate, CommandPrefixOrSuffixItem as Item,
    ExtendedTestExpr, UnaryOperator, UnaryPredicate,
};
use std::{collections::BTreeMap, fmt::Write as _, io::Write as _};

/// Commands to run before others get a turn.
const TURN: usize = 100_000;
/// Commands in one round. A loop inside of a longer one gets a turn of its own.
const ROUND: usize = 1_000_000;
/// Bytes to print before they are written.
const OUTPUT: usize = 1 << 16;
/// Commands in a translated loop, as each call of a function has its own copy.
const SIZE: usize = 2_000;

/// The parts of a loop that every round runs.
pub(crate) struct Loop<'a> {
    pub until: bool,
    pub test: Test<'a>,
    pub body: &'a ast::CompoundList,
}

pub(crate) enum Test<'a> {
    List(&'a ast::CompoundList),
    /// A `for` loop's variable.
    Next(&'a str),
    /// The end of the round before, and the condition.
    Arithmetic(Option<&'a str>, Option<&'a str>),
}

/// Decides when a loop is worth a try.
#[derive(Default)]
pub(crate) struct Attempt {
    program: Option<Program>,
    wait: usize,
    pause: usize,
    never: bool,
}

impl Attempt {
    /// Runs rounds, and returns how many. `values` are the next ones of a `for` loop. Fails when
    /// nobody reads any more what the loop prints, which ends the shell.
    pub(crate) fn run(
        &mut self,
        shell: &mut Shell<impl ShellExtensions>,
        params: &ExecutionParameters,
        code: &Loop<'_>,
        values: &[String],
    ) -> Result<usize, ExecutionResult> {
        if self.never || matches!(code.test, Test::Next(_)) && values.len() < 4 {
            return Ok(0);
        }
        if self.wait > 0 {
            self.wait -= 1;
            return Ok(0);
        }
        if self.program.is_none() {
            self.program = Compiler::compile(shell, params, code);
        }
        // The handler of a function's caller asks for the last command, which nobody notes here.
        let ready = quick::ready(shell) && !shell.traps().has_outer();
        let Some(program) = self.program.as_ref().filter(|_| ready) else {
            self.never = true;
            return Ok(0);
        };
        let foreign = program.foreign;
        let mut rounds = 0;
        if let Some(mut state) = State::load(shell, params, program) {
            rounds = state.rounds(program, values, usize::MAX);
            state.undo();
            rounds = rounds.saturating_sub(1);
            match write(params, shell, &state.output) {
                Ok(()) => state.store(shell, program),
                Err((error, _))
                    if error.kind() == std::io::ErrorKind::BrokenPipe
                        && let Some(end) = commands::broken_pipe(shell) =>
                {
                    state.store(shell, program);
                    return Err(end);
                }
                Err((_, written)) => {
                    // Up to what was written it counts. The interpreter reports the rest.
                    state.release(shell, program);
                    self.never = true;
                    rounds = 0;
                    if written > 0
                        && let Some(mut state) = State::load(shell, params, program)
                    {
                        rounds = state.rounds(program, values, written);
                        state.store(shell, program);
                    }
                    return Ok(rounds);
                }
            }
        }
        if foreign {
            // What the interpreter runs in between may change what is known here.
            self.program = None;
        }
        self.pause = if rounds < 16 { self.pause * 2 + 1 } else { 1 };
        self.wait = self.pause;
        Ok(rounds)
    }
}

/// Writes all, or tells how much of it was written before it failed.
fn write(
    params: &ExecutionParameters,
    shell: &Shell<impl ShellExtensions>,
    mut text: &[u8],
) -> Result<(), (std::io::Error, usize)> {
    let length = text.len();
    if length == 0 {
        return Ok(());
    }
    let Some(mut file) = params.try_stdout(shell) else {
        return Err((std::io::ErrorKind::NotFound.into(), 0));
    };
    while !text.is_empty() {
        match file.write(text) {
            Ok(0) => return Err((std::io::ErrorKind::WriteZero.into(), length - text.len())),
            Ok(count) => text = &text[count..],
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err((error, length - text.len())),
        }
    }
    file.flush().map_err(|error| (error, length))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
    IntegerAdd,
}

struct Program {
    /// Those without a name end with the round, such as the arguments of a function.
    names: Vec<String>,
    assigned: Vec<Access>,
    arrays: Vec<(String, bool)>,
    /// Whether a variable without a value is an error.
    nounset: bool,
    /// Whether some of it is left to the interpreter.
    foreign: bool,
    /// Whether the loop can end before its condition does.
    breaks: bool,
    next: Option<usize>,
    update: Option<Expr>,
    test: Option<List>,
    until: bool,
    body: List,
    reads: bool,
    prints: bool,
}

type List = Vec<Vec<Stage>>;

/// A command, and which status before it lets it run.
struct Stage {
    after: Option<bool>,
    bang: bool,
    strict: bool,
    step: Step,
}

enum Step {
    Set(usize, Word),
    Append(usize, Word),
    Arithmetic(Expr),
    Test(Condition),
    Status(u8),
    Leave(Leave),
    If(Vec<(List, List)>, List),
    While(bool, List, List),
    For(usize, Vec<Values>, List),
    Case(Word, Vec<Arm>, std::sync::OnceLock<Option<Box<CaseIndex>>>),
    Group(List),
    /// A function's arguments, and what it does.
    Call(Vec<(usize, Word)>, List),
    Local(Vec<(usize, Option<Word>)>),
    /// Without a status it's that of the command before.
    Return(Option<Word>),
    SetElement(usize, Key, Word),
    /// `a=(...)` or `a+=(...)`.
    Fill(usize, bool, Vec<Values>),
    Echo(Vec<Values>),
    /// Optional destination for '-v', then literal text interleaved with fields.
    Printf(Option<usize>, Vec<(String, Option<(Word, Field)>)>),
    Read {
        names: Vec<usize>,
        /// Without names all of the line goes to `REPLY`.
        whole: bool,
        raw: bool,
        nul: bool,
        ifs: String,
    },
}

enum Values {
    One(Word),
    /// The words in a variable.
    Split(usize),
    Range(i64, i64),
    /// The elements of an array, and whether they stand outside of quotes.
    All(usize, bool),
}

/// Which element of an array. Finding out changes nothing.
enum Key {
    Index(Expr),
    Text(Word),
}

#[derive(Clone, Debug)]
enum Place {
    Index(u64),
    Text(String),
}

enum Array {
    Indexed(BTreeMap<u64, String>),
    Named(BTreeMap<String, String>),
}

impl Array {
    fn get(&self, place: &Place) -> Option<&String> {
        match (self, place) {
            (Self::Indexed(map), Place::Index(key)) => map.get(key),
            (Self::Named(map), Place::Text(key)) => map.get(key),
            _ => None,
        }
    }

    /// Returns what was there before.
    fn put(&mut self, place: &Place, text: Option<String>) -> Option<String> {
        match (self, place, text) {
            (Self::Indexed(map), Place::Index(key), Some(text)) => map.insert(*key, text),
            (Self::Indexed(map), Place::Index(key), None) => map.remove(key),
            (Self::Named(map), Place::Text(key), Some(text)) => map.insert(key.clone(), text),
            (Self::Named(map), Place::Text(key), None) => map.remove(key),
            _ => None,
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Indexed(map) => map.len(),
            Self::Named(map) => map.len(),
        }
    }
}

enum Condition {
    And(Box<Self>, Box<Self>),
    Or(Box<Self>, Box<Self>),
    Not(Box<Self>),
    Empty(Word),
    Same(Word, Word),
    /// In `[ ]` a number may have a sign or zeros in front.
    Compare(Op, Word, Word, bool),
    Match(Word, Pattern),
}

/// A pattern of plain text, `*`, `?` and simple sets such as `[a-z_]`.
type Pattern = Vec<Piece>;

type Arm = (Vec<Pattern>, List);

/// Skip impossible arms in long case lists with literal prefixes or suffixes.
/// The ordinary matcher still checks the first candidate and everything after it.
struct CaseIndex {
    suffix: bool,
    ascii_only: bool,
    width: usize,
    fallback: usize,
    first: std::collections::HashMap<Vec<u8>, usize>,
}

impl CaseIndex {
    fn new(items: &[Arm]) -> Option<Box<Self>> {
        if items.len() < 16 {
            return None;
        }
        // Leave the last arm (often a catch-all) to the ordinary matcher.
        let (_, arms) = items.split_last()?;
        let suffix = matches!(arms.first()?.0.first()?.first()?, Piece::Any);
        let mut width = usize::MAX;
        let mut ascii_only = false;
        let mut literals = Vec::new();
        for (i, (patterns, _)) in arms.iter().enumerate() {
            for pattern in patterns {
                let edge = if suffix { pattern.last() } else { pattern.first() };
                let Piece::Text(text) = edge? else {
                    return None;
                };
                ascii_only |= pattern.iter().any(Piece::character);
                width = width.min(text.len());
                literals.push((text.as_bytes(), i));
            }
        }
        let mut index = Box::new(Self {
            suffix,
            ascii_only,
            width,
            fallback: arms.len(),
            first: std::collections::HashMap::new(),
        });
        for (text, i) in literals {
            let key = index.key(text)?.to_vec();
            index.first.entry(key).or_insert(i);
        }
        (index.first.len() >= 8).then_some(index)
    }

    fn key<'a>(&self, bytes: &'a [u8]) -> Option<&'a [u8]> {
        if self.suffix {
            bytes.get(bytes.len().checked_sub(self.width)?..)
        } else {
            bytes.get(..self.width)
        }
    }

    fn start(&self, text: &str) -> usize {
        self.key(text.as_bytes())
            .and_then(|key| self.first.get(key).copied())
            .unwrap_or(self.fallback)
    }
}

enum Piece {
    Text(String),
    Any,
    One,
    /// One of these ASCII characters.
    Set(u128),
}

impl Piece {
    /// Whether it stands for one character of any length.
    const fn character(&self) -> bool {
        matches!(self, Self::One | Self::Set(_))
    }
}

/// How `printf` writes an argument.
struct Field {
    kind: char,
    left: bool,
    zero: bool,
    width: usize,
}

impl Field {
    /// Returns `None` when only the general `printf` can tell.
    fn write(&self, text: &str, output: &mut Vec<u8>) -> Option<()> {
        // Match the builtin's bare %q, including commas inside brace expansions.
        if self.kind == 'q' {
            let options = crate::escape::QuoteOptions::builder()
                .preferred_mode(crate::escape::QuoteMode::BackslashEscape)
                .quote_commas(true)
                .build();
            output.extend_from_slice(crate::escape::quote(text, &options).as_bytes());
            return Some(());
        }
        // How wide a character is depends on the locale.
        if self.width > 0 && !text.is_ascii() {
            return None;
        }
        let digits;
        let text = if self.kind == 's' {
            text
        } else {
            let number = canonical(text)?;
            digits = match self.kind {
                'd' | 'i' => None,
                kind => {
                    let number = u64::try_from(number).ok()?;
                    match kind {
                        'x' => Some(format!("{number:x}")),
                        'X' => Some(format!("{number:X}")),
                        'o' => Some(format!("{number:o}")),
                        _ => None,
                    }
                }
            };
            digits.as_deref().unwrap_or(text)
        };
        let fill = self.width.saturating_sub(text.len());
        let (sign, rest) = text.split_at(usize::from(self.zero && text.starts_with('-')));
        if !self.left && !self.zero {
            output.resize(output.len() + fill, b' ');
        }
        output.extend_from_slice(sign.as_bytes());
        if self.zero {
            output.resize(output.len() + fill, b'0');
        }
        output.extend_from_slice(rest.as_bytes());
        if self.left {
            output.resize(output.len() + fill, b' ');
        }
        Some(())
    }
}

// One signed decimal field between literal filename fragments. Reuse the loop
// formatter's number checks and padding, including the position of a minus sign.
pub(crate) fn decimal_output(format: &str, value: &str) -> Option<String> {
    if format.len() > 4095 || format.starts_with('-') {
        return None;
    }
    let (prefix, field) = format.split_once('%')?;
    let (width, suffix) = field.split_once('d')?;
    if width.len() > 3
        || !width.bytes().all(|b| b.is_ascii_digit())
        || [prefix, suffix]
            .iter()
            .any(|s| !s.is_empty() && !literal(s.as_bytes()))
    {
        return None;
    }
    let field = Field {
        kind: 'd',
        left: false,
        zero: width.starts_with('0'),
        width: match width {
            "" => 0,
            width => width.parse().ok()?,
        },
    };
    let mut out = prefix.as_bytes().to_vec();
    field.write(value, &mut out)?;
    if out.len() + suffix.len() > 4095 {
        return None;
    }
    out.extend_from_slice(suffix.as_bytes());
    String::from_utf8(out).ok()
}

enum Word {
    Fixed(Value),
    Parts(Vec<Part>),
}

enum Part {
    Text(String),
    /// A variable. Outside of quotes it has to be exactly one plain word.
    Variable(usize, bool),
    /// `${name:-word}` where word is a literal.
    Default(usize, String, bool),
    Length(usize),
    Number(Expr),
    /// `${a[i]}`, and whether it stands outside of quotes.
    Element(usize, Key, bool),
    /// `${#a[@]}`.
    Count(usize),
    /// `${x:1:2}`.
    Slice(usize, Expr, Option<Expr>, bool),
    /// `${x#*s}` and its three relatives.
    Cut {
        from: usize,
        bare: bool,
        cut: expansion::Cut,
        mark: String,
    },
    /// `${x/a/b}`, or `${x//a/b}` for all places.
    Swap {
        from: usize,
        bare: bool,
        all: bool,
        old: String,
        new: String,
    },
}

enum Expr {
    Number(i64),
    Variable(usize),
    /// `$x` puts a text in. After a sign, one of a negative number would make another operator.
    Text(usize, bool),
    Unary(UnaryOperator, Box<Self>),
    Binary(Op, Box<Self>, Box<Self>),
    Choose(Box<Self>, Box<Self>, Box<Self>),
    Set(usize, Option<Op>, Box<Self>),
    /// `x++` and its relatives, with whether the value is the old one.
    Step(usize, i64, bool),
    /// `a[i]`, or `${a[i]}` with whether it comes after a sign.
    Element(usize, Box<Self>, Option<bool>),
    SetElement(usize, Box<Self>, Option<Op>, Box<Self>),
    StepElement(usize, Box<Self>, i64, bool),
}

impl Expr {
    /// Whether it only computes, so that nobody can tell when it does.
    fn pure(&self) -> bool {
        match self {
            Self::Number(_) | Self::Variable(_) | Self::Text(..) => true,
            Self::Unary(_, a) | Self::Element(_, a, _) => a.pure(),
            Self::Binary(_, a, b) => a.pure() && b.pure(),
            Self::Choose(a, b, c) => a.pure() && b.pure() && c.pure(),
            Self::Set(..) | Self::Step(..) | Self::SetElement(..) | Self::StepElement(..) => false,
        }
    }
}

impl Word {
    fn pure(&self) -> bool {
        match self {
            Self::Fixed(_) => true,
            Self::Parts(parts) => parts.iter().all(|part| match part {
                Part::Number(expr) => expr.pure(),
                Part::Slice(_, from, length, _) => {
                    from.pure() && length.as_ref().is_none_or(Expr::pure)
                }
                _ => true,
            }),
        }
    }

    /// Neither split nor searched for files.
    fn quote(&mut self) {
        if let Self::Parts(parts) = self {
            for part in parts {
                if let Part::Variable(_, bare)
                | Part::Default(_, _, bare)
                | Part::Element(_, _, bare)
                | Part::Slice(_, _, _, bare)
                | Part::Cut { bare, .. }
                | Part::Swap { bare, .. } = part
                {
                    *bare = false;
                }
            }
        }
    }
}

#[derive(Clone)]
enum Value {
    Unset,
    Number(i64),
    Text(String),
}

/// Why the commands after this one don't run.
#[derive(Clone, Copy)]
enum Leave {
    Undo,
    Break(usize),
    Continue(usize),
    Return(u8),
}

/// A decimal number just as the shell prints it, so never an octal one.
fn canonical(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.starts_with('0') && text != "0" || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

/// Whether an expansion outside of quotes stays the one word it is.
fn plain(text: &str) -> bool {
    !text.is_empty()
        && !text
            .bytes()
            .any(|b| matches!(b, b' ' | b'\t' | b'\n' | b'*' | b'?' | b'[' | b'\\' | b'('))
}

fn value(text: &str) -> Value {
    canonical(text).map_or_else(|| Value::Text(text.to_owned()), Value::Number)
}

fn line_value(line: &str, spare: &mut String) -> Value {
    if let Some(n) = canonical(line) {
        return Value::Number(n);
    }
    line.clone_into(spare);
    Value::Text(std::mem::take(spare))
}

/// Whether a value is all there is to a variable.
fn simple(var: &ShellVariable) -> bool {
    !var.is_treated_as_integer() && untransformed(var)
}

fn untransformed(var: &ShellVariable) -> bool {
    !var.is_treated_as_nameref()
        && !var.is_trace_enabled()
        && matches!(
            var.get_update_transform(),
            ShellVariableUpdateTransform::None
        )
}

fn is_array(var: &ShellVariable) -> bool {
    simple(var)
        && matches!(
            var.value(),
            ShellValue::IndexedArray(_) | ShellValue::AssociativeArray(_)
        )
}

/// Whether setting this variable does more than that, or its value changes by itself.
pub(crate) fn special(name: &str) -> bool {
    ["BASH", "LC_", "HIST", "COMP", "EPOCH", "OPT", "PS", "MAIL"]
        .iter()
        .any(|start| name.starts_with(start))
        || matches!(
            name,
            "_" | "IFS"
                | "PATH"
                | "LANG"
                | "HOME"
                | "PWD"
                | "OLDPWD"
                | "TMOUT"
                | "RANDOM"
                | "SRANDOM"
                | "SECONDS"
                | "LINENO"
                | "FUNCNAME"
                | "FUNCNEST"
                | "GROUPS"
                | "GLOBIGNORE"
                | "GLOBSORT"
                | "EXECIGNORE"
                | "SHELLOPTS"
                | "SHLVL"
                | "UID"
                | "EUID"
                | "POSIXLY_CORRECT"
                | "IGNOREEOF"
                | "TIMEFORMAT"
                | "CHILD_MAX"
                | "CDPATH"
                | "LINES"
                | "COLUMNS"
                | "TZ"
        )
}

struct Compiler<'a, SE: ShellExtensions> {
    shell: &'a Shell<SE>,
    names: Vec<String>,
    known: Known,
    strict: bool,
    nounset: bool,
    foreign: bool,
    breaks: bool,
    /// Commands so far.
    size: usize,
    /// The functions around the command.
    frames: Vec<Frame>,
    /// The loops around the command inside its function.
    loops: Option<usize>,
}

/// What the loop needs, besides its names.
#[derive(Clone, Default)]
struct Known {
    assigned: Vec<Access>,
    arrays: Vec<(String, bool)>,
    reads: bool,
    prints: bool,
}

struct Frame {
    function: String,
    args: Vec<usize>,
    locals: Vec<(String, usize)>,
}

/// Where a list stands.
#[derive(Clone, Copy, PartialEq)]
enum At {
    /// Every round gets here.
    Round,
    /// The commands of a function, in their order.
    Function,
    Inside,
}

/// The end of the `$(( ))` or `${ }` whose inside starts `text`.
fn end_of(text: &str, close: &str) -> Option<usize> {
    let mut depth = 0_usize;
    for (at, byte) in text.bytes().enumerate() {
        if depth == 0 && text[at..].starts_with(close) {
            return Some(at);
        }
        match byte {
            b'(' | b'{' => depth += 1,
            b')' | b'}' => depth = depth.checked_sub(1)?,
            // An escaped slash cannot affect nesting. Only literal_swap accepts it.
            b'\\' if close == "}" && text[at + 1..].starts_with('/') => {}
            0x80.. | b'\'' | b'"' | b'\\' | b'`' => return None,
            _ => {}
        }
    }
    None
}

fn name_length(text: &str) -> usize {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    if text.as_bytes().first().is_none_or(u8::is_ascii_digit) {
        return 0;
    }
    text.bytes().position(|b| !word(b)).unwrap_or(text.len())
}

impl<SE: ShellExtensions> Compiler<'_, SE> {
    fn compile(
        shell: &Shell<SE>,
        params: &ExecutionParameters,
        code: &Loop<'_>,
    ) -> Option<Program> {
        if shell.options().case_insensitive_conditionals
            || shell.options().echo_builtin_expands_escape_sequences
        {
            return None;
        }
        if shell
            .env()
            .get("IFS")
            .is_some_and(|(_, ifs)| !matches!(ifs.value(), ShellValue::String(s) if s == " \t\n"))
        {
            return None;
        }
        let mut c = Compiler {
            shell,
            names: Vec::new(),
            known: Known::default(),
            strict: shell.options().exit_on_nonzero_command_exit,
            nounset: shell.options().treat_unset_variables_as_error,
            foreign: false,
            breaks: false,
            size: 0,
            frames: Vec::new(),
            loops: None,
        };
        let mut next = None;
        let mut update = None;
        let test = match code.test {
            Test::List(list) => Some(c.items(list, true, At::Round)?),
            Test::Next(name) => {
                next = Some(c.set(name)?);
                None
            }
            Test::Arithmetic(step, test) => {
                let filled = |text: &&str| !text.is_empty();
                if let Some(step) = step.filter(filled) {
                    update = Some(c.arithmetic(step)?);
                }
                match test.filter(filled) {
                    Some(test) => Some(vec![vec![Stage {
                        after: None,
                        bang: false,
                        strict: false,
                        step: Step::Arithmetic(c.arithmetic(test)?),
                    }]]),
                    None => None,
                }
            }
        };
        let body = c.items(code.body, params.suppress_errexit, At::Round)?;
        Some(Program {
            next,
            update,
            test,
            until: code.until,
            body,
            reads: c.known.reads,
            prints: c.known.prints,
            names: c.names,
            assigned: c.known.assigned,
            arrays: c.known.arrays,
            nounset: c.nounset,
            foreign: c.foreign,
            breaks: c.breaks,
        })
    }

    /// The place of a variable, or in a function that of `$1` and so on.
    fn slot(&mut self, name: &str) -> Option<usize> {
        if let [digit @ b'1'..=b'9'] = name.as_bytes() {
            let at = usize::from(digit - b'1');
            let slot = self.frames.last()?.args.get(at).copied();
            // One that wasn't given is never set.
            return Some(slot.unwrap_or_else(|| self.place("")));
        }
        if !env::valid_variable_name(name) || matches!(name, "_" | "BASH_COMMAND") {
            return None;
        }
        if let Some(slot) = self.local(name) {
            return Some(slot);
        }
        if let Some(var) = self.shell.env_var(name)
            && !(untransformed(var) && matches!(var.value(), ShellValue::String(_)))
        {
            return None;
        }
        let known = self.names.iter().position(|known| known == name);
        Some(known.unwrap_or_else(|| self.place(name)))
    }

    /// A local variable of the functions around the command.
    fn local(&self, name: &str) -> Option<usize> {
        let locals = self.frames.iter().rev().flat_map(|frame| &frame.locals);
        locals
            .into_iter()
            .find_map(|(known, slot)| (known == name).then_some(*slot))
    }

    fn place(&mut self, name: &str) -> usize {
        self.names.push(name.to_owned());
        self.known.assigned.push(Access::Read);
        self.names.len() - 1
    }

    fn set(&mut self, name: &str) -> Option<usize> {
        self.write_slot(name, Access::Write)
    }

    fn write_slot(&mut self, name: &str, access: Access) -> Option<usize> {
        if special(name) || !env::valid_variable_name(name) {
            return None;
        }
        let slot = self.slot(name)?;
        if self.local(name).is_none()
            && let Some(var) = self.shell.env_var(name)
            && (var.is_readonly() || var.is_treated_as_integer() != (access == Access::IntegerAdd))
        {
            return None;
        }
        self.known.assigned[slot] = access;
        Some(slot)
    }

    fn array(&mut self, name: &str, assigned: bool) -> Option<usize> {
        if assigned && special(name) || self.local(name).is_some() {
            return None;
        }
        let var = self.shell.env_var(name)?;
        if !is_array(var) || assigned && var.is_readonly() {
            return None;
        }
        let arrays = &mut self.known.arrays;
        let at = arrays.iter().position(|(known, _)| known == name);
        let at = at.unwrap_or_else(|| {
            arrays.push((name.to_owned(), false));
            arrays.len() - 1
        });
        arrays[at].1 |= assigned;
        Some(at)
    }

    /// The array and the place in it of `a[i]`.
    fn element(&mut self, text: &str, assigned: bool) -> Option<(usize, Key)> {
        let (name, key) = text.strip_suffix(']')?.split_once('[')?;
        let array = self.array(name, assigned)?;
        Some((array, self.key(name, key)?))
    }

    fn key(&mut self, name: &str, key: &str) -> Option<Key> {
        let named = matches!(
            self.shell.env_var(name)?.value(),
            ShellValue::AssociativeArray(_)
        );
        if matches!(key, "@" | "*") {
            return None;
        }
        Some(if named {
            let mut key = self.word(key).filter(Word::pure)?;
            key.quote();
            Key::Text(key)
        } else {
            Key::Index(self.arithmetic(key).filter(Expr::pure)?)
        })
    }

    fn list(&mut self, list: &ast::CompoundList, suppress: bool) -> Option<List> {
        self.items(list, suppress, At::Inside)
    }

    fn items(&mut self, list: &ast::CompoundList, suppress: bool, at: At) -> Option<List> {
        let mut items = Vec::with_capacity(list.0.len());
        for ast::CompoundListItem(and_or, separator) in &list.0 {
            if matches!(separator, ast::SeparatorOperator::Async) {
                return None;
            }
            let count = and_or.additional.len();
            let at = if count > 0 && at == At::Function {
                At::Inside
            } else {
                at
            };
            let start = items.is_empty();
            let mut stages =
                vec![self.stage(&and_or.first, None, suppress || count > 0, start, at)?];
            for (index, next) in and_or.additional.iter().enumerate() {
                let (pipeline, after) = match next {
                    ast::AndOr::And(pipeline) => (pipeline, true),
                    ast::AndOr::Or(pipeline) => (pipeline, false),
                };
                let suppress = suppress || index + 1 < count;
                stages.push(self.stage(pipeline, Some(after), suppress, false, At::Inside)?);
            }
            items.push(stages);
        }
        Some(items)
    }

    fn stage(
        &mut self,
        pipeline: &ast::Pipeline,
        after: Option<bool>,
        suppress: bool,
        start: bool,
        at: At,
    ) -> Option<Stage> {
        self.size += 1;
        if self.size > SIZE {
            return None;
        }
        let known = (self.names.len(), self.known.clone());
        let suppress = suppress || pipeline.bang;
        let counted = matches!(pipeline.seq.as_slice(), [ast::Command::Compound(command, _)] if !crate::interp::fails_itself(command));
        let step = match pipeline.seq.as_slice() {
            _ if pipeline.timed.is_some() => None,
            [ast::Command::Simple(command)] => self.simple(command, start, at, suppress),
            [ast::Command::Compound(command, None)] => self.compound(command, suppress),
            _ => None,
        };
        let step = match step {
            Some(step) => step,
            None if at == At::Round => return None,
            None => {
                // A round that gets here is one for the interpreter.
                self.names.truncate(known.0);
                self.known = known.1;
                self.foreign = true;
                Step::Leave(Leave::Undo)
            }
        };
        Some(Stage {
            after,
            bang: pipeline.bang,
            strict: self.strict && !suppress && !counted,
            step,
        })
    }

    fn simple(
        &mut self,
        command: &ast::SimpleCommand,
        start: bool,
        at: At,
        suppress: bool,
    ) -> Option<Step> {
        let Some(name) = &command.word_or_name else {
            let [Item::AssignmentWord(assignment, _)] = command.prefix.as_ref()?.0.as_slice()
            else {
                return None;
            };
            if command.suffix.is_some() {
                return None;
            }
            return self.assignment(assignment);
        };
        let name = name.value.as_str();
        let args = command.suffix.as_ref().map_or(&[][..], |s| s.0.as_slice());
        if command.prefix.is_some() && (name != "read" || self.shell.funcs().get(name).is_some()) {
            return None;
        }
        if self.shell.funcs().get(name).is_none() && !self.shell.builtins().get(name)?.is_enabled()
        {
            return None;
        }
        if name == "local" && at == At::Function && self.shell.funcs().get(name).is_none() {
            return self.locals(args);
        }
        let args = args
            .iter()
            .map(|arg| match arg {
                Item::Word(word) | Item::AssignmentWord(_, word) => Some(word.value.as_str()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        if self.shell.funcs().get(name).is_some() {
            return self.call(name, &args, suppress);
        }
        self.breaks |= name == "break" || name == "continue" && !args.is_empty();
        Some(match (name, args.as_slice()) {
            ("[", [args @ .., "]"]) | ("test", args) => Step::Test(self.test(args)?),
            (":" | "true", []) => Step::Status(0),
            ("false", []) => Step::Status(1),
            ("echo", args) => {
                self.known.prints = true;
                Step::Echo(self.arguments(args)?)
            }
            ("printf", ["-v", name, format, args @ ..]) => {
                Step::Printf(Some(self.set(name)?), self.format(format, args, false)?)
            }
            ("printf", [format, args @ ..]) => {
                self.known.prints = true;
                Step::Printf(None, self.format(format, args, true)?)
            }
            ("return", [status]) if !self.frames.is_empty() => {
                Step::Return(Some(self.word(status)?))
            }
            // It would need the status of a command further away.
            ("return", []) if !self.frames.is_empty() && !start => Step::Return(None),
            ("read", args) => self.read(command.prefix.as_ref(), args)?,
            ("break", []) if self.loops != Some(0) => Step::Leave(Leave::Break(1)),
            ("continue", []) if self.loops != Some(0) => Step::Leave(Leave::Continue(1)),
            ("break" | "continue", [levels]) if self.loops != Some(0) => {
                let levels = usize::try_from(canonical(levels)?)
                    .ok()
                    .filter(|n| *n > 0)?;
                let levels = levels.min(self.loops.unwrap_or(levels));
                Step::Leave(if name == "break" {
                    Leave::Break(levels)
                } else {
                    Leave::Continue(levels)
                })
            }
            _ => return None,
        })
    }

    /// A function's commands, with places of their own for its arguments and local variables.
    fn call(&mut self, name: &str, args: &[&str], suppress: bool) -> Option<Step> {
        if self.frames.iter().any(|frame| frame.function == name)
            || self.shell.options().max_function_call_depth.is_some()
        {
            return None;
        }
        let shell = self.shell;
        let ast::FunctionBody(ast::CompoundCommand::BraceGroup(body), None) =
            &shell.funcs().get(name)?.definition().body
        else {
            return None;
        };
        let words = self.arguments(args)?.into_iter().map(|arg| match arg {
            Values::One(word) => Some(word),
            Values::Split(slot) => Some(Word::Parts(vec![Part::Variable(slot, true)])),
            // How many there are isn't known here.
            Values::Range(..) | Values::All(..) => None,
        });
        let words = words.collect::<Option<Vec<_>>>()?;
        let args: Vec<_> = words.iter().map(|_| self.place("")).collect();
        self.frames.push(Frame {
            function: name.to_owned(),
            args: args.clone(),
            locals: Vec::new(),
        });
        let loops = self.loops.replace(0);
        let body = self.items(&body.list, suppress, At::Function);
        self.loops = loops;
        self.frames.pop();
        Some(Step::Call(args.into_iter().zip(words).collect(), body?))
    }

    fn locals(&mut self, args: &[Item]) -> Option<Step> {
        if args.is_empty() || self.shell.options().local_vars_inherit_value_and_attrs {
            return None;
        }
        // The values are those from before any of them.
        let mut new = Vec::new();
        for arg in args {
            let (name, word) = match arg {
                Item::Word(word) => (word.value.as_str(), None),
                Item::AssignmentWord(assignment, _) => {
                    match (&assignment.name, &assignment.value) {
                        (
                            ast::AssignmentName::VariableName(name),
                            ast::AssignmentValue::Scalar(word),
                        ) if !assignment.append => (name.as_str(), Some(self.quoted(&word.value)?)),
                        _ => return None,
                    }
                }
                _ => return None,
            };
            // What is known of one outside, such as that it's an integer, may count here too.
            let var = self.shell.env_var(name);
            let plain = var.is_none_or(|var| simple(var) && !var.is_readonly());
            let again = self
                .frames
                .last()?
                .locals
                .iter()
                .any(|(old, _)| old == name);
            if special(name) || !env::valid_variable_name(name) || !plain || again {
                return None;
            }
            new.push((name.to_owned(), word));
        }
        let mut steps = Vec::new();
        for (name, word) in new {
            let slot = self.place("");
            self.frames.last_mut()?.locals.push((name, slot));
            steps.push((slot, word));
        }
        Some(Step::Local(steps))
    }

    fn arguments(&mut self, texts: &[&str]) -> Option<Vec<Values>> {
        let mut all = Vec::with_capacity(texts.len());
        for text in texts {
            if *text == "\"$@\"" {
                if let Some(frame) = self.frames.last() {
                    let args = frame.args.iter();
                    all.extend(
                        args.map(|slot| {
                            Values::One(Word::Parts(vec![Part::Variable(*slot, false)]))
                        }),
                    );
                } else {
                    let args = self.shell.current_shell_args().iter();
                    all.extend(args.map(|arg| Values::One(Word::Fixed(value(arg)))));
                }
            } else {
                all.push(self.values(text)?);
            }
        }
        Some(all)
    }

    /// A format used one or more times, with one argument for each field.
    fn format(
        &mut self,
        format: &str,
        args: &[&str],
        direct: bool,
    ) -> Option<Vec<(String, Option<(Word, Field)>)>> {
        let Word::Fixed(Value::Text(format)) = self.word(format)? else {
            return None;
        };
        if format.starts_with('-') {
            return None;
        }
        let mut args = args.iter();
        let mut parts = Vec::new();
        let mut text = String::new();
        let mut chars = format.chars();
        loop {
            let Some(c) = chars.next() else {
                if args.len() == 0 {
                    break;
                }
                // Repeat only a format that consumed arguments. Bound the extra
                // literal text and leave incomplete final groups to the builtin.
                if parts.is_empty()
                    || !self.shell.options().fuse_pipelines
                    || args.len() > SIZE
                    || format.len().saturating_mul(args.len()) > OUTPUT
                {
                    return None;
                }
                chars = format.chars();
                continue;
            };
            match c {
                '\\' => text.push(match chars.next()? {
                    // A bare NUL separator is safe in output. Keep -v and octal
                    // escapes on the builtin's path.
                    '0' if direct
                        && self.shell.options().fuse_pipelines
                        && !chars.as_str().starts_with(|c: char| c.is_ascii_digit()) =>
                    {
                        '\0'
                    }
                    'n' => '\n',
                    't' => '\t',
                    '\\' => '\\',
                    _ => return None,
                }),
                '%' => {
                    let rest = chars.as_str();
                    let (flag, rest) = rest.split_at(usize::from(rest.starts_with(['-', '0'])));
                    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
                    let (width, rest) = rest.split_at(digits);
                    chars = rest.chars();
                    let field = Field {
                        kind: chars.next()?,
                        left: flag == "-",
                        zero: flag == "0",
                        width: match width {
                            "" => 0,
                            width => width.parse().ok().filter(|width| *width < 1000)?,
                        },
                    };
                    match field.kind {
                        '%' if flag.is_empty() && width.is_empty() => {
                            text.push('%');
                            continue;
                        }
                        'd' | 'i' | 'u' | 'x' | 'X' | 'o' => {}
                        's' if !field.zero => {}
                        'q' if flag.is_empty()
                            && width.is_empty()
                            && self.shell.options().fuse_pipelines => {}
                        _ => return None,
                    }
                    let word = self.word(args.next()?)?;
                    parts.push((std::mem::take(&mut text), Some((word, field))));
                }
                c => text.push(c),
            }
        }
        parts.push((text, None));
        Some(parts)
    }

    fn read(&mut self, prefix: Option<&ast::CommandPrefix>, args: &[&str]) -> Option<Step> {
        self.known.reads = true;
        let ifs = match prefix.map(|prefix| prefix.0.as_slice()) {
            None => " \t\n".to_owned(),
            Some([Item::AssignmentWord(assignment, _)]) if !assignment.append => {
                let (ast::AssignmentName::VariableName(name), ast::AssignmentValue::Scalar(word)) =
                    (&assignment.name, &assignment.value)
                else {
                    return None;
                };
                let readonly = self
                    .shell
                    .env_var("IFS")
                    .is_some_and(|ifs| ifs.is_readonly());
                if name != "IFS" || readonly {
                    return None;
                }
                match self.word(&word.value)? {
                    Word::Fixed(Value::Text(text)) => text,
                    Word::Fixed(Value::Number(number)) => number.to_string(),
                    _ => return None,
                }
            }
            Some(_) => return None,
        };
        let (raw, nul, names) = match args {
            // A separate, quoted empty argument makes NUL the delimiter. With
            // -d'' the next word would instead supply the delimiter.
            ["-r", "-d", "''" | "\"\"", names @ ..]
            | ["-rd", "''" | "\"\"", names @ ..]
            | ["-d", "''" | "\"\"", "-r", names @ ..]
                if self.shell.options().fuse_pipelines && self.shell.env_var("TMOUT").is_none() =>
            {
                (true, true, names)
            }
            ["-r", names @ ..] => (true, false, names),
            names => (false, false, names),
        };
        let slots = names.iter().map(|name| self.set(name));
        let mut slots = slots.collect::<Option<Vec<_>>>()?;
        if names.is_empty() {
            slots.push(self.set("REPLY")?);
        }
        Some(Step::Read {
            names: slots,
            // With one target and no separators the split result is the line itself.
            whole: names.is_empty() || (names.len() == 1 && ifs.is_empty()),
            raw,
            nul,
            ifs,
        })
    }

    fn assignment(&mut self, assignment: &ast::Assignment) -> Option<Step> {
        let (name, word) = match (&assignment.name, &assignment.value) {
            (ast::AssignmentName::VariableName(name), ast::AssignmentValue::Scalar(word)) => {
                (name, word)
            }
            (ast::AssignmentName::VariableName(name), ast::AssignmentValue::Array(items)) => {
                let array = self.array(name, true)?;
                let words = items
                    .iter()
                    .map(|(key, word)| key.is_none().then_some(word.value.as_str()));
                let words = self.arguments(&words.collect::<Option<Vec<_>>>()?)?;
                return Some(Step::Fill(array, assignment.append, words));
            }
            (
                ast::AssignmentName::ArrayElementName(name, key),
                ast::AssignmentValue::Scalar(word),
            ) => {
                let array = self.array(name, true)?;
                let key = self.key(name, key)?;
                let word = self.quoted(&word.value).filter(Word::pure)?;
                return (!assignment.append).then_some(Step::SetElement(array, key, word));
            }
            _ => return None,
        };
        if assignment.append
            && self.local(name).is_none()
            && self
                .shell
                .env_var(name)
                .is_some_and(ShellVariable::is_treated_as_integer)
        {
            // Only literal decimal increments. Expressions and octal need the interpreter.
            let add = canonical(&word.value)?;
            let slot = self.write_slot(name, Access::IntegerAdd)?;
            let sum = Expr::Binary(
                Op::Add,
                Box::new(Expr::Variable(slot)),
                Box::new(Expr::Number(add)),
            );
            // Assignment succeeds even when the sum is zero.
            return Some(Step::Set(slot, Word::Parts(vec![Part::Number(sum)])));
        }
        let slot = self.set(name)?;
        let mut word = self.quoted(&word.value)?;
        if assignment.append {
            return Some(Step::Append(slot, word));
        }
        // `x=$x...` only adds to it.
        if let Word::Parts(parts) = &mut word
            && matches!(parts.first(), Some(Part::Variable(first, _)) if *first == slot)
            && !parts[1..].iter().any(|part| match part {
                Part::Text(_) => false,
                Part::Variable(other, _)
                | Part::Default(other, ..)
                | Part::Length(other)
                | Part::Cut { from: other, .. }
                | Part::Swap { from: other, .. } => *other == slot,
                Part::Count(_) => false,
                Part::Number(_) | Part::Element(..) | Part::Slice(..) => true,
            })
        {
            parts.remove(0);
            return Some(Step::Append(slot, word));
        }
        Some(Step::Set(slot, word))
    }

    fn compound(&mut self, command: &ast::CompoundCommand, suppress: bool) -> Option<Step> {
        use ast::CompoundCommand as C;
        Some(match command {
            C::Arithmetic(command) => Step::Arithmetic(self.arithmetic(&command.expr.value)?),
            C::BraceGroup(group) => Step::Group(self.list(&group.list, suppress)?),
            C::ExtendedTest(test) => Step::Test(self.extended(&test.expr)?),
            C::IfClause(command) => {
                let mut branches = vec![(
                    self.list(&command.condition, true)?,
                    self.list(&command.then, suppress)?,
                )];
                let mut last = Vec::new();
                for clause in command.elses.iter().flatten() {
                    let body = self.list(&clause.body, suppress)?;
                    match &clause.condition {
                        Some(condition) => branches.push((self.list(condition, true)?, body)),
                        None => last = body,
                    }
                }
                Step::If(branches, last)
            }
            C::WhileClause(inner) | C::UntilClause(inner) => {
                self.loops = self.loops.map(|loops| loops + 1);
                let step = Step::While(
                    matches!(command, C::UntilClause(_)),
                    self.list(&inner.0, true)?,
                    self.list(&inner.1.list, suppress)?,
                );
                self.loops = self.loops.map(|loops| loops - 1);
                step
            }
            C::ForClause(command) => {
                let texts: Vec<_> = match &command.values {
                    Some(words) => words.iter().map(|word| word.value.as_str()).collect(),
                    None => vec!["\"$@\""],
                };
                let values = self.arguments(&texts)?;
                let slot = self.set(&command.variable_name)?;
                self.loops = self.loops.map(|loops| loops + 1);
                let body = self.list(&command.body.list, suppress)?;
                self.loops = self.loops.map(|loops| loops - 1);
                Step::For(slot, values, body)
            }
            C::CaseClause(command) => {
                let word = self.quoted(&command.value.value)?;
                let mut items = Vec::new();
                for item in &command.cases {
                    if !matches!(item.post_action, ast::CaseItemPostAction::ExitCase) {
                        return None;
                    }
                    let patterns = item
                        .patterns
                        .iter()
                        .map(|pattern| pattern_of(&pattern.value))
                        .collect::<Option<Vec<_>>>()?;
                    let body = match &item.cmd {
                        Some(body) => self.list(body, suppress)?,
                        None => Vec::new(),
                    };
                    items.push((patterns, body));
                }
                Step::Case(word, items, std::sync::OnceLock::new())
            }
            _ => return None,
        })
    }

    fn values(&mut self, text: &str) -> Option<Values> {
        if let Some(name) = text.strip_prefix('$')
            && env::valid_variable_name(name)
        {
            return Some(Values::Split(self.slot(name)?));
        }
        let quoted = text.strip_prefix('"').and_then(|t| t.strip_suffix('"'));
        if let Some(name) = quoted
            .unwrap_or(text)
            .strip_prefix("${")
            .and_then(|text| text.strip_suffix("[@]}"))
            && env::valid_variable_name(name)
        {
            return Some(Values::All(self.array(name, false)?, quoted.is_none()));
        }
        if let Some((from, to)) = text
            .strip_prefix('{')
            .and_then(|text| text.strip_suffix('}'))
            .and_then(|text| text.split_once(".."))
            && self.shell.options().perform_brace_expansion
        {
            let (from, to) = (canonical(from)?, canonical(to)?);
            return (to.checked_sub(from)?.unsigned_abs() < 100_000)
                .then_some(Values::Range(from, to));
        }
        Some(Values::One(self.word(text)?))
    }

    fn test(&mut self, args: &[&str]) -> Option<Condition> {
        Some(match args {
            [word] => Condition::Not(Box::new(Condition::Empty(self.word(word)?))),
            ["-n", word] => Condition::Not(Box::new(Condition::Empty(self.word(word)?))),
            ["-z", word] => Condition::Empty(self.word(word)?),
            ["!", "-n", word] if self.shell.options().fuse_pipelines => {
                Condition::Empty(self.word(word)?)
            }
            ["!", "-z", word] if self.shell.options().fuse_pipelines => {
                Condition::Not(Box::new(Condition::Empty(self.word(word)?)))
            }
            [left, op, right] => {
                let left = self.word(left)?;
                let right = self.word(right)?;
                match *op {
                    "=" | "==" => Condition::Same(left, right),
                    "!=" => Condition::Not(Box::new(Condition::Same(left, right))),
                    op => {
                        let op = match op {
                            "-eq" => Op::Equals,
                            "-ne" => Op::NotEquals,
                            "-lt" => Op::LessThan,
                            "-le" => Op::LessThanOrEqualTo,
                            "-gt" => Op::GreaterThan,
                            "-ge" => Op::GreaterThanOrEqualTo,
                            _ => return None,
                        };
                        Condition::Compare(op, left, right, true)
                    }
                }
            }
            ["!", rest @ ..] if matches!(rest.len(), 1 | 3) => {
                Condition::Not(Box::new(self.test(rest)?))
            }
            _ => return None,
        })
    }

    fn extended(&mut self, test: &ExtendedTestExpr) -> Option<Condition> {
        use ExtendedTestExpr as E;
        Some(match test {
            E::And(a, b) => {
                Condition::And(Box::new(self.extended(a)?), Box::new(self.extended(b)?))
            }
            E::Or(a, b) => Condition::Or(Box::new(self.extended(a)?), Box::new(self.extended(b)?)),
            E::Not(test) => Condition::Not(Box::new(self.extended(test)?)),
            E::Parenthesized(test) => self.extended(test)?,
            E::UnaryTest(kind, word) => {
                let empty = Condition::Empty(self.quoted(&word.value)?);
                match kind {
                    UnaryPredicate::StringHasZeroLength => empty,
                    UnaryPredicate::StringHasNonZeroLength => Condition::Not(Box::new(empty)),
                    _ => return None,
                }
            }
            E::BinaryTest(kind, left, right) => {
                let (left, right) = (left.value.as_str(), right.value.as_str());
                let op = match kind {
                    BinaryPredicate::StringExactlyMatchesPattern
                    | BinaryPredicate::StringExactlyMatchesString => {
                        return self.matches(left, right);
                    }
                    BinaryPredicate::StringDoesNotExactlyMatchPattern
                    | BinaryPredicate::StringDoesNotExactlyMatchString => {
                        return Some(Condition::Not(Box::new(self.matches(left, right)?)));
                    }
                    BinaryPredicate::ArithmeticEqualTo => Op::Equals,
                    BinaryPredicate::ArithmeticNotEqualTo => Op::NotEquals,
                    BinaryPredicate::ArithmeticLessThan => Op::LessThan,
                    BinaryPredicate::ArithmeticLessThanOrEqualTo => Op::LessThanOrEqualTo,
                    BinaryPredicate::ArithmeticGreaterThan => Op::GreaterThan,
                    BinaryPredicate::ArithmeticGreaterThanOrEqualTo => Op::GreaterThanOrEqualTo,
                    _ => return None,
                };
                Condition::Compare(op, self.quoted(left)?, self.quoted(right)?, false)
            }
        })
    }

    fn matches(&mut self, left: &str, right: &str) -> Option<Condition> {
        let left = self.quoted(left)?;
        // A pattern in a variable isn't known here. In quotes it's only a text.
        if right.starts_with('"') {
            return Some(Condition::Same(left, self.word(right)?));
        }
        Some(Condition::Match(left, pattern_of(right)?))
    }

    /// A word that is neither split nor searched for files.
    fn quoted(&mut self, text: &str) -> Option<Word> {
        let mut word = self.word(text)?;
        word.quote();
        Some(word)
    }

    /// Takes in one word of a command, or the value of an assignment.
    fn word(&mut self, text: &str) -> Option<Word> {
        // A single ANSI-C quoted word is constant, including IFS=$'\t' before read.
        // Leave escaped quotes, continuations and adjacent pieces to the full parser.
        if let Some(body) = text.strip_prefix("$'").and_then(|s| s.strip_suffix('\''))
            && self.shell.options().fuse_pipelines
        {
            if body.contains(['\'', '\n']) {
                return None;
            }
            let (bytes, _) = crate::escape::expand_backslash_escapes(
                body,
                crate::escape::EscapeExpansionMode::AnsiCQuotes,
            )
            .ok()?;
            return Some(Word::Fixed(value(std::str::from_utf8(&bytes).ok()?)));
        }
        let mut parts = Vec::new();
        let mut fixed = String::new();
        let mut rest = text;
        let mut quoted = false;
        while let Some(first) = rest.chars().next() {
            match first {
                '"' => {
                    quoted = !quoted;
                    rest = &rest[1..];
                }
                '\'' if !quoted => {
                    let (inside, after) = rest[1..].split_once('\'')?;
                    fixed.push_str(inside);
                    rest = after;
                }
                '$' => {
                    if !fixed.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut fixed)));
                    }
                    rest = self.expansion(&rest[1..], quoted, &mut parts, &mut fixed)?;
                }
                '`' => return None,
                '\\' => {
                    let next = rest[1..].chars().next()?;
                    if !quoted || next == '\n' {
                        return None;
                    }
                    if !matches!(next, '$' | '`' | '"' | '\\') {
                        fixed.push('\\');
                    }
                    fixed.push(next);
                    rest = &rest[1 + next.len_utf8()..];
                }
                _ if quoted || literal(&rest.as_bytes()[..1]) => {
                    fixed.push(first);
                    rest = &rest[first.len_utf8()..];
                }
                _ => return None,
            }
        }
        if quoted {
            return None;
        }
        if parts.is_empty() {
            return Some(Word::Fixed(value(&fixed)));
        }
        if !fixed.is_empty() {
            parts.push(Part::Text(fixed));
        }
        Some(Word::Parts(parts))
    }

    /// Takes in what follows a `$`, and returns the text after it.
    fn expansion<'t>(
        &mut self,
        text: &'t str,
        quoted: bool,
        parts: &mut Vec<Part>,
        fixed: &mut String,
    ) -> Option<&'t str> {
        if let Some(inside) = text.strip_prefix("((") {
            let end = end_of(inside, "))")?;
            parts.push(Part::Number(self.arithmetic(&inside[..end])?));
            return Some(&inside[end + 2..]);
        }
        if let Some(inside) = text.strip_prefix('{') {
            let end = end_of(inside, "}")?;
            let (inside, after) = (&inside[..end], &inside[end + 1..]);
            if inside == "#" {
                return self.count(after, parts);
            }
            if let Some(name) = inside.strip_prefix('#') {
                parts.push(match name.strip_suffix("[@]") {
                    Some(name) => Part::Count(self.array(name, false)?),
                    None => Part::Length(self.slot(name)?),
                });
                return Some(after);
            }
            if inside.ends_with(']') {
                let (array, key) = self.element(inside, false)?;
                parts.push(Part::Element(array, key, !quoted));
                return Some(after);
            }
            let length = match inside.as_bytes().first() {
                Some(b'1'..=b'9') if self.frames.is_empty() => {
                    fixed.push_str(self.fixed(inside, quoted)?);
                    return Some(after);
                }
                Some(b'1'..=b'9') => 1,
                _ => name_length(inside),
            };
            let (name, cut) = inside.split_at(length);
            let from = self.slot(name)?;
            if cut.is_empty() {
                parts.push(Part::Variable(from, !quoted));
                return Some(after);
            }
            if let Some(default) = cut.strip_prefix(":-") {
                if !literal(default.as_bytes()) {
                    return None;
                }
                parts.push(Part::Default(from, default.to_owned(), !quoted));
                return Some(after);
            }
            if let Some(cut) = cut.strip_prefix(':') {
                if cut.starts_with(['-', '=', '?', '+']) || cut.contains('?') {
                    return None;
                }
                let (start, length) = match cut.split_once(':') {
                    Some((start, length)) => {
                        let length = self.arithmetic(length).filter(Expr::pure)?;
                        (start, Some(length))
                    }
                    None => (cut, None),
                };
                let start = self.arithmetic(start).filter(Expr::pure)?;
                parts.push(Part::Slice(from, start, length, !quoted));
                return Some(after);
            }
            if cut.starts_with('/') {
                let (all, old, new) = expansion::literal_swap(cut)?;
                parts.push(Part::Swap {
                    from,
                    bare: !quoted,
                    all,
                    old: old.to_owned(),
                    new: new.to_owned(),
                });
                return Some(after);
            }
            let (cut, mark) = expansion::Cut::parse(cut)?;
            if !literal(mark.as_bytes()) {
                return None;
            }
            parts.push(Part::Cut {
                from,
                bare: !quoted,
                cut,
                mark: mark.to_owned(),
            });
            return Some(after);
        }
        if let Some(after) = text.strip_prefix('#') {
            return self.count(after, parts);
        }
        if let Some(b'1'..=b'9') = text.bytes().next() {
            let (digit, after) = text.split_at(1);
            if self.frames.is_empty() {
                fixed.push_str(self.fixed(digit, quoted)?);
            } else {
                parts.push(Part::Variable(self.slot(digit)?, !quoted));
            }
            return Some(after);
        }
        let end = name_length(text);
        parts.push(Part::Variable(self.slot(&text[..end])?, !quoted));
        Some(&text[end..])
    }

    /// `$#`.
    fn count<'t>(&self, after: &'t str, parts: &mut Vec<Part>) -> Option<&'t str> {
        let count = match self.frames.last() {
            Some(frame) => frame.args.len(),
            None => self.shell.current_shell_args().len(),
        };
        parts.push(Part::Number(Expr::Number(i64::try_from(count).ok()?)));
        Some(after)
    }

    /// `$1` and so on outside of functions, which nothing in the loop changes.
    fn fixed(&self, digit: &str, quoted: bool) -> Option<&str> {
        let [digit] = digit.as_bytes() else {
            return None;
        };
        let args = self.shell.current_shell_args();
        let arg = args.get(usize::from(digit - b'1'))?;
        (quoted || !arg.is_empty() && literal(arg.as_bytes())).then_some(arg)
    }

    fn arithmetic(&mut self, text: &str) -> Option<Expr> {
        // `$x` puts a text in, so it isn't `x` for all that follows.
        const MARK: &str = "jbash_text_";
        if text.len() > 1024
            || text.contains(MARK)
            || text.trim().is_empty()
            || !text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" \t_+-*/%()<>=!&|^~?:,${}[]".contains(&b))
        {
            return None;
        }
        let mut plain = String::with_capacity(text.len() + 16);
        self.texts(text, &mut plain, MARK)?;
        if plain.contains(['{', '}']) {
            return None;
        }
        let expr = brush_parser::arithmetic::parse(&plain).ok()?;
        self.expression(&expr, MARK)
    }

    /// `$x` becomes a variable with another name, if nothing can grow together with it.
    fn texts(&mut self, text: &str, plain: &mut String, mark: &str) -> Option<()> {
        let mut rest = text;
        while let Some(at) = rest.find('$') {
            let joins = |b: Option<u8>| {
                b.is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'}'))
            };
            plain.push_str(&rest[..at]);
            let before = plain.bytes().last();
            if joins(before) {
                return None;
            }
            let signed = u8::from(matches!(before, Some(b'+' | b'-')));
            let inside = &rest[at + 1..];
            let (name, after) = match inside.strip_prefix('{') {
                Some(inside) => {
                    let end = end_of(inside, "}")?;
                    (&inside[..end], &inside[end + 1..])
                }
                None if inside.starts_with(|c: char| c.is_ascii_digit()) => inside.split_at(1),
                None => inside.split_at(name_length(inside)),
            };
            // `$x[1]` is a text in front of `[1]`, not a place in an array.
            if joins(after.bytes().next()) || after.trim_start().starts_with('[') {
                return None;
            }
            if matches!(name.as_bytes(), [b'1'..=b'9']) && self.frames.is_empty() {
                let arg = canonical(self.fixed(name, true)?)?;
                write!(plain, "{}", u32::try_from(arg).ok()?).ok()?;
            } else if let Some((name, key)) = name.split_once('[') {
                let array = self.array(name, false)?;
                write!(plain, "{mark}{signed}{array}[").ok()?;
                self.texts(key.strip_suffix(']')?, plain, mark)?;
                plain.push(']');
            } else {
                let slot = self.slot(name)?;
                write!(plain, "{mark}{signed}{slot}").ok()?;
            }
            rest = after;
        }
        plain.push_str(rest);
        Some(())
    }

    /// The array and the place in it, and whether `${a[i]}` was meant and came after a sign.
    fn item(
        &mut self,
        target: &ast::ArithmeticTarget,
        assigned: bool,
        mark: &str,
    ) -> Option<(usize, Box<Expr>, Option<bool>)> {
        let ast::ArithmeticTarget::ArrayElement(name, key) = target else {
            return None;
        };
        let (array, text) = match name.strip_prefix(mark) {
            Some(_) if assigned => return None,
            Some(array) => {
                let (signed, array) = array.split_at(1);
                (array.parse().ok()?, Some(signed == "1"))
            }
            None => (self.array(name, assigned)?, None),
        };
        let name = &self.known.arrays.get(array)?.0;
        if !matches!(
            self.shell.env_var(name)?.value(),
            ShellValue::IndexedArray(_)
        ) {
            return None;
        }
        let key = brush_parser::arithmetic::parse(key).ok()?;
        let key = self.expression(&key, mark).filter(Expr::pure)?;
        Some((array, Box::new(key), text))
    }

    fn expression(&mut self, expr: &ArithmeticExpr, mark: &str) -> Option<Expr> {
        use ArithmeticExpr as A;
        let target = |target: &ast::ArithmeticTarget| match target {
            ast::ArithmeticTarget::Variable(name) => Some(name.clone()),
            ast::ArithmeticTarget::ArrayElement(..) => None,
        };
        let element =
            |name: &ast::ArithmeticTarget| matches!(name, ast::ArithmeticTarget::ArrayElement(..));
        Some(match expr {
            A::Literal(number) => Expr::Number(*number),
            A::Reference(name) if element(name) => {
                let (array, key, text) = self.item(name, false, mark)?;
                Expr::Element(array, key, text)
            }
            A::Assignment(name, value) | A::BinaryAssignment(_, name, value) if element(name) => {
                let op = match expr {
                    A::BinaryAssignment(op, ..) => Some(*op),
                    _ => None,
                };
                let (array, key, _) = self.item(name, true, mark)?;
                let value = self.expression(value, mark).filter(Expr::pure)?;
                Expr::SetElement(array, key, op, Box::new(value))
            }
            A::UnaryAssignment(op, name) if element(name) => {
                let (array, key, _) = self.item(name, true, mark)?;
                let (add, old) = step(op);
                Expr::StepElement(array, key, add, old)
            }
            A::Reference(name) => {
                let name = target(name)?;
                if let Some(slot) = name.strip_prefix(mark) {
                    let (signed, slot) = slot.split_at(1);
                    return Some(Expr::Text(slot.parse().ok()?, signed == "1"));
                }
                Expr::Variable(self.slot(&name)?)
            }
            A::UnaryOp(op, inner) => Expr::Unary(*op, Box::new(self.expression(inner, mark)?)),
            A::BinaryOp(op, left, right) => Expr::Binary(
                *op,
                Box::new(self.expression(left, mark)?),
                Box::new(self.expression(right, mark)?),
            ),
            A::Conditional(test, yes, no) => Expr::Choose(
                Box::new(self.expression(test, mark)?),
                Box::new(self.expression(yes, mark)?),
                Box::new(self.expression(no, mark)?),
            ),
            A::Assignment(name, value) => {
                let slot = self
                    .set(target(name)?.as_str())
                    .filter(|_| !marked(name, mark))?;
                Expr::Set(slot, None, Box::new(self.expression(value, mark)?))
            }
            A::BinaryAssignment(op, name, value) => {
                let slot = self
                    .set(target(name)?.as_str())
                    .filter(|_| !marked(name, mark))?;
                Expr::Set(slot, Some(*op), Box::new(self.expression(value, mark)?))
            }
            A::UnaryAssignment(op, name) => {
                let slot = self
                    .set(target(name)?.as_str())
                    .filter(|_| !marked(name, mark))?;
                let (add, old) = step(op);
                Expr::Step(slot, add, old)
            }
        })
    }
}

/// What `x++` and its relatives add, and whether their value is the old one.
const fn step(op: &ast::UnaryAssignmentOperator) -> (i64, bool) {
    use ast::UnaryAssignmentOperator as U;
    match op {
        U::PrefixIncrement => (1, false),
        U::PrefixDecrement => (-1, false),
        U::PostfixIncrement => (1, true),
        U::PostfixDecrement => (-1, true),
    }
}

fn marked(target: &ast::ArithmeticTarget, mark: &str) -> bool {
    matches!(target, ast::ArithmeticTarget::Variable(name) if name.starts_with(mark))
}

fn pattern_of(text: &str) -> Option<Pattern> {
    let mut pieces = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let piece = match first {
            '*' => Piece::Any,
            '?' => Piece::One,
            '[' => {
                let (inside, after) = rest[1..].split_once(']')?;
                // The loop below skips the `]`.
                rest = &rest[rest.len() - after.len() - 1..];
                Piece::Set(set_of(inside)?)
            }
            '\'' | '"' => {
                let (inside, after) = rest[1..].split_once(first)?;
                if first == '"' && inside.contains(['$', '`', '\\']) {
                    return None;
                }
                plain.push_str(inside);
                rest = after;
                continue;
            }
            _ if literal(&rest.as_bytes()[..1]) => {
                plain.push(first);
                rest = &rest[1..];
                continue;
            }
            _ => return None,
        };
        if !plain.is_empty() {
            pieces.push(Piece::Text(std::mem::take(&mut plain)));
        }
        pieces.push(piece);
        rest = &rest[1..];
    }
    if !plain.is_empty() {
        pieces.push(Piece::Text(plain));
    }
    Some(pieces)
}

/// The inside of `[...]`: letters, digits, their ranges and a few signs.
fn set_of(inside: &str) -> Option<u128> {
    let members = inside.strip_prefix(['!', '^']);
    let bytes = members.unwrap_or(inside).as_bytes();
    let mut set = 0;
    let mut at = 0;
    while let Some(from) = bytes.get(at) {
        at += if bytes.get(at + 1) == Some(&b'-') { 2 } else { 0 };
        let to = bytes.get(at)?;
        at += 1;
        let both = |kind: fn(&u8) -> bool| kind(from) && kind(to);
        let known = from == to && b"_.,:+=@%/".contains(from)
            || both(u8::is_ascii_digit)
            || both(u8::is_ascii_lowercase)
            || both(u8::is_ascii_uppercase);
        if !known || from > to {
            return None;
        }
        set |= (*from..=*to).fold(0, |set, b| set | 1 << b);
    }
    match (set, members) {
        (0, _) => None,
        (set, Some(_)) => Some(!set),
        (set, None) => Some(set),
    }
}

/// With `?` or a set the text has to be ASCII.
fn matches(mut pattern: &[Piece], mut text: &str) -> bool {
    // What follows the last `*`, and the text it was tried on. Those before stay where they
    // fitted first: they leave the most to the rest.
    let mut last: Option<(&[Piece], &str)> = None;
    loop {
        let next = match pattern {
            [Piece::Any] => return true,
            [Piece::Any, Piece::Text(plain)] => return text.ends_with(plain.as_str()),
            [Piece::Any, Piece::Text(plain), Piece::Any] => {
                return text.contains(plain.as_str());
            }
            [Piece::Any, rest @ ..] => {
                last = Some((rest, text));
                Some((rest, text))
            }
            [Piece::Text(plain), rest @ ..] => {
                text.strip_prefix(plain.as_str()).map(|text| (rest, text))
            }
            [Piece::One, rest @ ..] => text.get(1..).map(|text| (rest, text)),
            [Piece::Set(set), rest @ ..] => {
                let first = text.bytes().next();
                first.filter(|b| set >> b & 1 == 1).map(|_| (rest, &text[1..]))
            }
            [] if text.is_empty() => return true,
            [] => None,
        };
        (pattern, text) = if let Some(next) = next {
            next
        } else {
            let Some((rest, tried)) = &mut last else {
                return false;
            };
            let Some(first) = tried.chars().next() else {
                return false;
            };
            *tried = &tried[first.len_utf8()..];
            if let [Piece::Text(plain), ..] = rest {
                let Some(at) = tried.find(plain.as_str()) else {
                    return false;
                };
                *tried = &tried[at..];
            }
            (*rest, *tried)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_reads_keep_the_buffer_across_numbers() {
        let mut spare = String::with_capacity(64);
        let allocation = spare.as_ptr();
        assert!(matches!(line_value("-7", &mut spare), Value::Number(-7)));
        let Value::Text(text) = line_value("007", &mut spare) else {
            panic!("leading zeros must be preserved");
        };
        assert_eq!(text, "007");
        assert_eq!(text.as_ptr(), allocation);
    }

    #[test]
    fn case_index_skips_only_impossible_arms() {
        for rule in ["pkg#/*", "*.pkg#"] {
            let mut items = (0..32)
                .map(|n| {
                    let pattern = rule.replace('#', &format!("{n:02}"));
                    (vec![pattern_of(&pattern).unwrap()], Vec::new())
                })
                .collect::<Vec<_>>();
            items.push((vec![pattern_of("*").unwrap()], Vec::new()));
            let index = CaseIndex::new(&items).unwrap();
            assert_eq!(index.start("pkg17/file.pkg17"), 17);
            assert_eq!(index.start("short"), 32);
            items[1].0.push(pattern_of("*").unwrap());
            assert!(CaseIndex::new(&items).is_none());
        }
    }

    /// The plain way: every `*` tries every place.
    fn slowly(pattern: &[Piece], text: &str) -> bool {
        match pattern {
            [] => text.is_empty(),
            [Piece::Text(plain), rest @ ..] => text
                .strip_prefix(plain.as_str())
                .is_some_and(|text| slowly(rest, text)),
            [Piece::One, rest @ ..] => text.get(1..).is_some_and(|text| slowly(rest, text)),
            [Piece::Set(set), rest @ ..] => text
                .bytes()
                .next()
                .is_some_and(|b| set >> b & 1 == 1 && slowly(rest, &text[1..])),
            [Piece::Any, rest @ ..] => (0..=text.len()).any(|at| slowly(rest, &text[at..])),
        }
    }

    #[test]
    fn patterns_match_as_if_all_places_were_tried() {
        let words = |letters: &[&str], most: u32| {
            let count = letters.len();
            (0..=most)
                .flat_map(move |length| (0..count.pow(length)).map(move |n| (length, n)))
                .map(|(length, n)| {
                    let letter = |at| letters[n / count.pow(at) % count];
                    (0..length).map(letter).collect::<String>()
                })
                .collect::<Vec<_>>()
        };
        let texts = words(&["a", "b"], 6);
        let pieces = ["a", "b", "*", "?", "[b]", "[!b]"];
        for pattern in words(&pieces, 4).into_iter().chain(words(&pieces[..4], 5)) {
            let pieces = pattern_of(&pattern).unwrap();
            for text in &texts {
                assert_eq!(
                    matches(&pieces, text),
                    slowly(&pieces, text),
                    "{pattern} {text}"
                );
            }
        }
        // This took hours.
        let pieces = pattern_of(&"*a".repeat(40)).unwrap();
        assert!(!matches(&pieces, &format!("{}b", "a".repeat(1000))));
        assert!(matches(&pattern_of("'é'*'é'*").unwrap(), "éaéé"));
    }
}

/// Whether files may get as long as they want.
fn unlimited() -> bool {
    #[cfg(unix)]
    {
        use nix::sys::resource::{RLIM_INFINITY, Resource, getrlimit};
        getrlimit(Resource::RLIMIT_FSIZE).is_ok_and(|(now, _)| now == RLIM_INFINITY)
    }
    #[cfg(not(unix))]
    true
}

enum Undo {
    Whole(usize, Value),
    /// Only the end is new.
    End(usize, usize),
    Element(usize, Place, Option<String>),
    Array(usize, Array),
}

#[derive(Clone, Copy, Default)]
struct Mark {
    undo: usize,
    output: usize,
    input: usize,
}

/// What a loop has read of a pipe ahead of its lines. Only for one that [`reads_all`] knows.
#[cfg(target_os = "macos")]
pub(crate) struct Ahead {
    pipe: std::sync::Arc<std::io::PipeReader>,
    data: std::sync::Mutex<(Vec<u8>, usize)>,
}

#[cfg(target_os = "macos")]
impl Ahead {
    /// Most bytes to take from the pipe at once, which is all that fits into one.
    const BLOCK: usize = 1 << 16;
    /// When to hand over to the interpreter, which makes room.
    const MOST: usize = 1 << 20;

    fn lock(&self) -> std::sync::MutexGuard<'_, (Vec<u8>, usize)> {
        let data = self.data.lock();
        data.unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Whether the file is the pipe.
    pub(crate) fn is_for(&self, file: &OpenFile) -> bool {
        matches!(file, OpenFile::PipeReader(pipe) if std::sync::Arc::ptr_eq(pipe, &self.pipe))
    }

    /// Gives the next bytes. `read` gets more from the pipe and may wait.
    pub(crate) fn read(
        &self,
        buf: &mut [u8],
        read: impl FnOnce(&mut [u8]) -> std::io::Result<usize>,
    ) -> std::io::Result<usize> {
        let (data, at) = &mut *self.lock();
        if *at == data.len() {
            *at = 0;
            data.resize(Self::BLOCK, 0);
            let count = read(data);
            data.truncate(*count.as_ref().unwrap_or(&0));
            count?;
        }
        let count = buf.len().min(data.len() - *at);
        buf[..count].copy_from_slice(&data[*at..*at + count]);
        *at += count;
        Ok(count)
    }

    /// Adds what has arrived, here and to `copy`, and never waits. Returns whether that is any.
    fn more(&self, copy: &mut Vec<u8>) -> Option<()> {
        use std::os::fd::AsRawFd as _;
        let mut arrived: i32 = 0;
        // SAFETY: the pipe is open, and this only fills in the number.
        let known =
            unsafe { libc::ioctl(self.pipe.as_raw_fd(), libc::FIONREAD, &raw mut arrived) } == 0;
        if !known || arrived <= 0 {
            return None;
        }
        let length = copy.len();
        copy.resize(length + Self::BLOCK, 0);
        let count = std::io::Read::read(&mut self.pipe.as_ref(), &mut copy[length..]);
        copy.truncate(length + count.unwrap_or(0));
        self.lock().0.extend_from_slice(&copy[length..]);
        (copy.len() > length).then_some(())
    }
}

/// Lets a loop read a pipe ahead, if nobody else can miss what it takes: all of its commands are
/// known here, so none is a program, and it goes on to the end of the input. Without this each
/// byte takes a call of the system, as others may read on after any line.
///
/// # Arguments
///
/// * `watched` - Whether the script can see how the program that writes to the pipe ends.
#[cfg(target_os = "macos")]
pub(crate) fn reads_all(
    shell: &Shell<impl ShellExtensions>,
    params: &ExecutionParameters,
    clause: &ast::WhileOrUntilClauseCommand,
    watched: bool,
) -> Option<std::sync::Arc<Ahead>> {
    let OpenFile::PipeReader(pipe) = params.try_stdin(shell)? else {
        return None;
    };
    let options = shell.options();
    // Then an error ends the loop early, and the program with SIGPIPE.
    let strict = options.exit_on_nonzero_command_exit || options.treat_unset_variables_as_error;
    let [ast::CompoundListItem(test, _)] = clause.0.0.as_slice() else {
        return None;
    };
    let [ast::Command::Simple(read)] = test.first.seq.as_slice() else {
        return None;
    };
    // After `||` something may still take a last line without an end.
    if watched && strict
        || test.first.bang
        || !read
            .word_or_name
            .as_ref()
            .is_some_and(|name| name.value == "read")
        || shell.funcs().get("read").is_some()
        || !test
            .additional
            .iter()
            .all(|next| matches!(next, ast::AndOr::Or(_)))
        || !quick::ready(shell)
        || shell.traps().has_outer()
    {
        return None;
    }
    let code = Loop {
        until: false,
        test: Test::List(&clause.0),
        body: &clause.1.list,
    };
    let program = Compiler::compile(shell, params, &code)?;
    (!program.foreign && !program.breaks).then(|| {
        std::sync::Arc::new(Ahead {
            pipe,
            data: std::sync::Mutex::default(),
        })
    })
}

/// A file that others may read on from where this loop stops, or a pipe that only it reads.
struct Input {
    #[cfg(target_os = "macos")]
    ahead: Option<std::sync::Arc<Ahead>>,
    file: OpenFile,
    base: i64,
    size: i64,
    data: Vec<u8>,
    at: usize,
}

impl Input {
    #[cfg(unix)]
    fn open(
        file: OpenFile,
        output: Option<&OpenFile>,
        params: &ExecutionParameters,
    ) -> Option<Self> {
        use nix::sys::stat::{SFlag, fstat};
        #[cfg(not(target_os = "macos"))]
        let _ = params;
        #[cfg(target_os = "macos")]
        if let Some(ahead) = params.ahead.as_ref().filter(|ahead| ahead.is_for(&file)) {
            let (data, at) = &*ahead.lock();
            return Some(Self {
                file,
                base: 0,
                size: 0,
                data: data[*at..].to_vec(),
                at: 0,
                ahead: Some(ahead.clone()),
            });
        }
        let fd = file.try_borrow_as_fd().ok()?;
        let info = fstat(fd).ok()?;
        if info.st_mode & SFlag::S_IFMT.bits() != SFlag::S_IFREG.bits() {
            return None;
        }
        if let Some(output) = output {
            let output = fstat(output.try_borrow_as_fd().ok()?).ok()?;
            if (info.st_dev, info.st_ino) == (output.st_dev, output.st_ino) {
                return None;
            }
        }
        let base = nix::unistd::lseek(fd, 0, nix::unistd::Whence::SeekCur).ok()?;
        Some(Self {
            base,
            file,
            size: info.st_size,
            data: Vec::new(),
            at: 0,
            #[cfg(target_os = "macos")]
            ahead: None,
        })
    }

    #[cfg(not(unix))]
    fn open(_: OpenFile, _: Option<&OpenFile>, _: &ExecutionParameters) -> Option<Self> {
        None
    }

    /// Reads ahead, without a change to where others read. Returns whether there was more.
    #[cfg(unix)]
    fn more(&mut self) -> Option<()> {
        use std::os::fd::AsRawFd as _;
        const BLOCK: usize = 1 << 16;
        #[cfg(target_os = "macos")]
        if let Some(ahead) = &self.ahead {
            if self.data.len() > Ahead::MOST && self.at > 0 {
                return None;
            }
            return ahead.more(&mut self.data);
        }
        let fd = self.file.try_borrow_as_fd().ok()?.as_raw_fd();
        let length = self.data.len();
        let place = self.base.checked_add(i64::try_from(length).ok()?)?;
        // Bound only read-ahead by the size we already observed. The interpreter
        // retries the final record and can still see bytes appended in the meantime.
        if place >= self.size {
            return None;
        }
        let block = BLOCK.min(usize::try_from(self.size - place).ok()?);
        self.data.resize(length + block, 0);
        // SAFETY: the file is open as long as `self.file`, and the block is writable.
        let count =
            unsafe { libc::pread(fd, self.data[length..].as_mut_ptr().cast(), block, place) };
        let count = usize::try_from(count).unwrap_or(0);
        self.data.truncate(length + count);
        (count > 0).then_some(())
    }

    #[cfg(not(unix))]
    fn more(&mut self) -> Option<()> {
        None
    }

    /// The next complete record. With a newline delimiter, let the interpreter
    /// discard embedded NULs. With a NUL delimiter, newlines are ordinary data.
    fn line(&mut self, nul: bool) -> Option<&str> {
        let mut from = self.at;
        let end = loop {
            let bytes = &self.data[from..];
            let found = if nul {
                memchr::memchr(0, bytes)
            } else {
                memchr::memchr2(b'\n', 0, bytes)
            };
            match found {
                Some(at) if !nul && bytes[at] == 0 => return None,
                Some(at) => break from + at,
                None => {
                    from = self.data.len();
                    self.more()?;
                }
            }
        };
        let line = &self.data[self.at..end];
        self.at = end + 1;
        std::str::from_utf8(line).ok()
    }

    /// Lets others read on from here.
    #[cfg(unix)]
    fn close(&self) {
        #[cfg(target_os = "macos")]
        if let Some(ahead) = &self.ahead {
            let (data, at) = &mut *ahead.lock();
            data.drain(..*at + self.at);
            *at = 0;
            return;
        }
        if self.at > 0
            && let Ok(fd) = self.file.try_borrow_as_fd()
            && let Ok(at) = i64::try_from(self.at)
        {
            let _ = nix::unistd::lseek(fd, self.base + at, nix::unistd::Whence::SeekSet);
        }
    }

    #[cfg(not(unix))]
    fn close(&self) {}
}

fn give(shell: &mut Shell<impl ShellExtensions>, name: &str, array: Array) {
    if let Some((_, var)) = shell.env_mut().get_mut(name) {
        *var.value_mut() = match array {
            Array::Indexed(map) => ShellValue::IndexedArray(map),
            Array::Named(map) => ShellValue::AssociativeArray(map),
        };
    }
}

struct State {
    values: Vec<Value>,
    changed: Vec<bool>,
    arrays: Vec<Array>,
    nounset: bool,
    /// What it takes to undo the last two rounds.
    undo: Vec<Undo>,
    /// Where the last round that ended starts, and the one after it.
    before: Mark,
    start: Mark,
    output: Vec<u8>,
    input: Option<Input>,
    /// How each value is kept in this round: not, its end, all of it.
    kept: Vec<u8>,
    /// Commands run in this round.
    steps: usize,
    /// Failed case arms in this turn. Early matches and short loops need no index.
    misses: usize,
    spare: [String; 2],
    line: String,
}

impl State {
    fn load(
        shell: &mut Shell<impl ShellExtensions>,
        params: &ExecutionParameters,
        program: &Program,
    ) -> Option<Self> {
        // Two names can be one variable.
        if crate::variables::are_namerefs_used() && shell.env().has_namerefs() {
            return None;
        }
        let mut output = None;
        if program.prints {
            let file = params.try_stdout(shell)?;
            // What ends the interpreter at a limit has to end it at the same place.
            if let OpenFile::Stream(stream) = &file
                && (shell.is_subshell()
                    || shell.jobs().current_job().is_some()
                    || !stream.can_batch_output())
            {
                return None;
            }
            if !unlimited() || !shell.limits().same_file_size() {
                return None;
            }
            #[cfg(target_os = "macos")]
            if matches!(file, OpenFile::Stdout(_))
                && !ExecutionParameters::inherited_stdout_writable()
            {
                return None;
            }
            output = Some(file);
        }
        let input = if program.reads {
            let input = params.try_stdin(shell)?;
            // Borrowing a descriptor from a session capture creates a pipe. An
            // in-memory capture cannot alias the input, so no comparison is needed.
            let compare = match output.as_ref() {
                Some(OpenFile::Stream(stream)) => {
                    if !shell.options().fuse_pipelines
                        || !matches!(input, OpenFile::File(_))
                        || !stream.is_memory_capture()
                    {
                        return None;
                    }
                    None
                }
                other => other,
            };
            Some(Input::open(input, compare, params)?)
        } else {
            None
        };
        let plain =
            |var: &ShellVariable, assigned: bool| simple(var) && !(assigned && var.is_readonly());
        let values = program.names.iter().zip(&program.assigned);
        let values = values
            .map(|(name, assigned)| {
                if name.is_empty() {
                    return Some(Value::Unset);
                }
                let Some((_, var)) = shell.env().get(name) else {
                    return (*assigned != Access::IntegerAdd).then_some(Value::Unset);
                };
                // Recheck the declaration each time a compiled loop resumes.
                match var.value() {
                    ShellValue::String(text)
                        if var.is_treated_as_integer()
                            && untransformed(var)
                            && (*assigned == Access::Read
                                || (*assigned == Access::IntegerAdd && !var.is_readonly())) =>
                    {
                        canonical(text).map(Value::Number)
                    }
                    ShellValue::String(text)
                        if *assigned != Access::IntegerAdd
                            && plain(var, *assigned == Access::Write) =>
                    {
                        Some(value(text))
                    }
                    _ => None,
                }
            })
            .collect::<Option<Vec<_>>>()?;
        for (name, assigned) in &program.arrays {
            shell
                .env_var(name)
                .filter(|var| plain(var, *assigned) && is_array(var))?;
        }
        let mut arrays = Vec::with_capacity(program.arrays.len());
        for (name, assigned) in &program.arrays {
            // They may be long, so they're lent. If a write fails, the old ones count.
            let copy = program.prints && *assigned;
            arrays.push(match shell.env_mut().get_mut(name)?.1.value_mut() {
                ShellValue::IndexedArray(map) if copy => Array::Indexed(map.clone()),
                ShellValue::IndexedArray(map) => Array::Indexed(std::mem::take(map)),
                ShellValue::AssociativeArray(map) if copy => Array::Named(map.clone()),
                ShellValue::AssociativeArray(map) => Array::Named(std::mem::take(map)),
                _ => return None,
            });
        }
        Some(Self {
            changed: vec![false; values.len()],
            kept: vec![0; values.len()],
            values,
            arrays,
            nounset: program.nounset,
            undo: Vec::new(),
            before: Mark::default(),
            start: Mark::default(),
            output: Vec::new(),
            input,
            steps: 0,
            misses: 0,
            spare: Default::default(),
            line: String::new(),
        })
    }

    /// Gives back what was lent.
    fn release(&mut self, shell: &mut Shell<impl ShellExtensions>, program: &Program) {
        for ((name, assigned), array) in program.arrays.iter().zip(self.arrays.drain(..)) {
            if !(program.prints && *assigned) {
                give(shell, name, array);
            }
        }
    }

    fn store(self, shell: &mut Shell<impl ShellExtensions>, program: &Program) {
        if let Some(input) = &self.input {
            input.close();
        }
        for ((name, _), array) in program.arrays.iter().zip(self.arrays) {
            give(shell, name, array);
        }
        for ((name, value), changed) in program.names.iter().zip(self.values).zip(self.changed) {
            if name.is_empty() {
                continue;
            }
            let text = match value {
                Value::Number(number) if changed => number.to_string(),
                Value::Text(text) if changed => text,
                _ => continue,
            };
            if let Some((_, var)) = shell.env_mut().get_mut(name) {
                if var.is_treated_as_integer() {
                    // Both values are canonical decimal strings, so ASCII stays true.
                    *var.value_mut() = ShellValue::String(text);
                } else if let Some(old) = var.plain_text() {
                    *old = text;
                }
            } else {
                let _ = shell.env_mut().update_or_add(
                    name.as_str(),
                    ShellValueLiteral::Scalar(text),
                    |_| Ok(()),
                    EnvironmentLookup::Anywhere,
                    EnvironmentScope::Global,
                );
            }
        }
    }

    /// Runs whole rounds that print no more than `limit` bytes.
    fn rounds(&mut self, program: &Program, values: &[String], limit: usize) -> usize {
        let mut rounds = 0;
        let mut steps = 0;
        while steps < TURN && self.output.len() < OUTPUT.min(limit) {
            let next = match program.next {
                None => None,
                Some(_) if rounds + 1 >= values.len() => break,
                Some(slot) => Some((slot, value(&values[rounds]))),
            };
            if self.round(program, next).is_err() || self.output.len() > limit {
                self.back(self.start);
                break;
            }
            // This one now stands, and the one before it can't be undone any more.
            // A leading read usually owns the first undo entry. Reuse its storage
            // only once that round can no longer be rolled back.
            if self.input.is_some()
                && self.start.undo > 0
                && let Undo::Whole(_, Value::Text(old)) = &mut self.undo[0]
                && old.capacity() > self.line.capacity()
                && old.capacity() <= OUTPUT
            {
                self.line = std::mem::take(old);
            }
            self.undo.drain(..self.start.undo);
            for entry in &self.undo {
                if let Undo::Whole(slot, _) | Undo::End(slot, _) = entry {
                    self.kept[*slot] = 0;
                }
            }
            self.before = Mark {
                undo: 0,
                ..self.start
            };
            self.start = Mark {
                undo: self.undo.len(),
                output: self.output.len(),
                input: self.input.as_ref().map_or(0, |input| input.at),
            };
            rounds += 1;
            steps += self.steps + 1;
            self.steps = 0;
        }
        rounds
    }

    /// Undoes the last round that ended.
    fn undo(&mut self) {
        self.back(self.before);
    }

    fn back(&mut self, mark: Mark) {
        for entry in self.undo.drain(mark.undo..).rev() {
            match entry {
                Undo::Whole(slot, value) => self.values[slot] = value,
                Undo::End(slot, length) => {
                    if let Value::Text(text) = &mut self.values[slot] {
                        text.truncate(length);
                    }
                }
                Undo::Element(array, place, old) => {
                    self.arrays[array].put(&place, old);
                }
                Undo::Array(array, old) => self.arrays[array] = old,
            }
        }
        self.output.truncate(mark.output);
        if let Some(input) = &mut self.input {
            input.at = mark.input;
        }
    }

    fn round(&mut self, program: &Program, next: Option<(usize, Value)>) -> Result<(), Leave> {
        if let Some((slot, value)) = next {
            self.set(slot, value);
        }
        if let Some(update) = &program.update {
            self.number(update)?;
        }
        if let Some(test) = &program.test
            && (self.list(test)? == 0) == program.until
        {
            return Err(Leave::Undo);
        }
        match self.list(&program.body) {
            Ok(_) | Err(Leave::Continue(1)) => Ok(()),
            Err(leave) => Err(leave),
        }
    }

    fn set(&mut self, slot: usize, value: Value) {
        let old = std::mem::replace(&mut self.values[slot], value);
        if self.kept[slot] < 2 {
            self.kept[slot] = 2;
            self.changed[slot] = true;
            self.undo.push(Undo::Whole(slot, old));
        }
    }

    fn append(&mut self, slot: usize, more: &str) -> Result<(), Leave> {
        let text = match &mut self.values[slot] {
            Value::Text(text) => {
                if self.kept[slot] == 0 {
                    self.kept[slot] = 1;
                    self.changed[slot] = true;
                    self.undo.push(Undo::End(slot, text.len()));
                }
                text.push_str(more);
                return Ok(());
            }
            Value::Number(number) => format!("{number}{more}"),
            // `x+=1` starts a variable, but in `x=$x-` it has to be set.
            Value::Unset if self.nounset => return Err(Leave::Undo),
            Value::Unset => {
                self.set(slot, value(more));
                return Ok(());
            }
        };
        self.set(slot, Value::Text(text));
        Ok(())
    }

    fn put(&mut self, array: usize, place: Place, text: String) {
        let old = self.arrays[array].put(&place, Some(text));
        self.undo.push(Undo::Element(array, place, old));
    }

    fn place(&mut self, key: &Key) -> Result<Place, Leave> {
        Ok(match key {
            // A negative one counts from the end.
            Key::Index(expr) => {
                Place::Index(u64::try_from(self.number(expr)?).map_err(|_| Leave::Undo)?)
            }
            Key::Text(word) => {
                let text = self.text(word, 0)?;
                let odd = |b: u8| !(b.is_ascii_alphanumeric() || b" _-./:,".contains(&b));
                if text.is_empty() || text.bytes().any(odd) {
                    return Err(Leave::Undo);
                }
                Place::Text(text)
            }
        })
    }

    /// The words that take the place of one.
    fn words(&mut self, words: &Values, all: &mut Vec<Value>) -> Result<(), Leave> {
        match words {
            Values::One(word) => all.push(self.value(word)?),
            Values::Range(from, to) if from <= to => {
                all.extend((*from..=*to).map(Value::Number));
            }
            Values::Range(from, to) => all.extend((*to..=*from).rev().map(Value::Number)),
            Values::Split(slot) => match &self.values[*slot] {
                Value::Unset if self.nounset => return Err(Leave::Undo),
                Value::Unset => {}
                Value::Number(number) => all.push(Value::Number(*number)),
                Value::Text(text) => {
                    for word in text.split([' ', '\t', '\n']).filter(|w| !w.is_empty()) {
                        if !plain(word) {
                            return Err(Leave::Undo);
                        }
                        all.push(value(word));
                    }
                }
            },
            Values::All(array, bare) => {
                // The others have an order of their own.
                let Array::Indexed(map) = &self.arrays[*array] else {
                    return Err(Leave::Undo);
                };
                if *bare && !map.values().all(|text| plain(text)) {
                    return Err(Leave::Undo);
                }
                all.extend(map.values().map(|text| value(text)));
            }
        }
        Ok(())
    }

    fn list(&mut self, list: &List) -> Result<u8, Leave> {
        let mut status = 0;
        for stages in list {
            for stage in stages {
                if stage.after.is_some_and(|wanted| wanted != (status == 0)) {
                    continue;
                }
                self.steps += 1;
                if self.steps > ROUND {
                    return Err(Leave::Undo);
                }
                status = match &stage.step {
                    Step::Return(None) => return Err(Leave::Return(status)),
                    step => self.step(step)?,
                };
                if stage.bang {
                    status = u8::from(status == 0);
                }
                if stage.strict && status != 0 {
                    return Err(Leave::Undo);
                }
            }
        }
        Ok(status)
    }

    fn step(&mut self, step: &Step) -> Result<u8, Leave> {
        match step {
            Step::Set(slot, word) => {
                let value = self.value(word)?;
                self.set(*slot, value);
                Ok(0)
            }
            Step::Append(slot, word) => {
                let more = self.text(word, 0)?;
                let result = self.append(*slot, &more);
                self.spare[0] = more;
                result.map(|()| 0)
            }
            Step::Arithmetic(expr) => Ok(u8::from(self.number(expr)? == 0)),
            Step::Test(condition) => Ok(u8::from(!self.holds(condition)?)),
            Step::Status(status) => Ok(*status),
            Step::Leave(leave) => Err(*leave),
            Step::Group(list) => self.list(list),
            Step::Call(args, body) => {
                for (slot, word) in args {
                    let value = self.value(word)?;
                    self.set(*slot, value);
                }
                match self.list(body) {
                    Err(Leave::Return(status)) => Ok(status),
                    // The loop it means may be one outside of the function.
                    Err(_) => Err(Leave::Undo),
                    done => done,
                }
            }
            Step::Local(variables) => {
                let mut values = Vec::with_capacity(variables.len());
                for (_, word) in variables {
                    values.push(match word {
                        Some(word) => self.value(word)?,
                        None => Value::Unset,
                    });
                }
                for ((slot, _), value) in variables.iter().zip(values) {
                    self.set(*slot, value);
                }
                Ok(0)
            }
            Step::Return(status) => {
                let Some(status) = status else {
                    return Err(Leave::Undo);
                };
                let status = self.operand(status, false)?;
                Err(u8::try_from(status).map_or(Leave::Undo, Leave::Return))
            }
            Step::SetElement(array, key, word) => {
                let place = self.place(key)?;
                let text = self.text(word, 0)?;
                self.put(*array, place, text);
                Ok(0)
            }
            Step::Fill(array, append, words) => {
                let mut all = Vec::new();
                for word in words {
                    self.words(word, &mut all)?;
                }
                let Array::Indexed(map) = &self.arrays[*array] else {
                    return Err(Leave::Undo);
                };
                let mut next = 0;
                if *append {
                    if let Some((last, _)) = map.last_key_value() {
                        next = last.checked_add(1).ok_or(Leave::Undo)?;
                    }
                } else {
                    let new = Array::Indexed(BTreeMap::new());
                    let old = std::mem::replace(&mut self.arrays[*array], new);
                    self.undo.push(Undo::Array(*array, old));
                }
                for word in all {
                    let text = match word {
                        Value::Number(number) => number.to_string(),
                        Value::Text(text) => text,
                        Value::Unset => return Err(Leave::Undo),
                    };
                    self.put(*array, Place::Index(next), text);
                    next = next.checked_add(1).ok_or(Leave::Undo)?;
                }
                Ok(0)
            }
            Step::Echo(args) => {
                let start = self.output.len();
                let mut first = true;
                for arg in args {
                    if let Values::One(word) = arg {
                        let text = self.text(word, 0)?;
                        self.print(&text, &mut first);
                        self.spare[0] = text;
                        continue;
                    }
                    let mut all = Vec::new();
                    self.words(arg, &mut all)?;
                    for word in all {
                        match word {
                            Value::Number(number) => self.print(&number.to_string(), &mut first),
                            Value::Text(text) => self.print(&text, &mut first),
                            Value::Unset => {}
                        }
                    }
                }
                // It may be an option.
                if self.output.get(start) == Some(&b'-') {
                    return Err(Leave::Undo);
                }
                self.output.push(b'\n');
                self.printed()
            }
            Step::Printf(target, parts) => {
                let start = self.output.len();
                for (text, arg) in parts {
                    self.output.extend_from_slice(text.as_bytes());
                    if let Some((word, field)) = arg {
                        // A single quoted variable or substring in an unpadded
                        // %s needs neither splitting nor an intermediate String.
                        if field.kind == 's'
                            && field.width == 0
                            && let Word::Parts(parts) = word
                        {
                            if let [Part::Variable(slot, false)] = parts.as_slice() {
                                match &self.values[*slot] {
                                    Value::Text(s) => self.output.extend_from_slice(s.as_bytes()),
                                    Value::Number(n) => {
                                        let _ = write!(self.output, "{n}");
                                    }
                                    Value::Unset if self.nounset => return Err(Leave::Undo),
                                    Value::Unset => {}
                                }
                                continue;
                            }
                            if let [
                                Part::Cut {
                                    from,
                                    bare: false,
                                    cut,
                                    mark,
                                },
                            ] = parts.as_slice()
                                && let Value::Text(s) = &self.values[*from]
                            {
                                self.output.extend_from_slice(cut.apply(s, mark).as_bytes());
                                continue;
                            }
                        }
                        let text = self.text(word, 0)?;
                        if field.write(&text, &mut self.output).is_none() {
                            return Err(Leave::Undo);
                        }
                        self.spare[0] = text;
                    }
                }
                self.printed()?;
                if let Some(slot) = target {
                    // Reuse the output buffer. Arguments can read or update the target,
                    // so assign only after every field succeeds.
                    let text =
                        std::str::from_utf8(&self.output[start..]).map_err(|_| Leave::Undo)?;
                    let result = value(text);
                    self.output.truncate(start);
                    self.set(*slot, result);
                }
                Ok(0)
            }
            Step::Read {
                names,
                whole,
                raw,
                nul,
                ifs,
            } => {
                let Some(mut input) = self.input.take() else {
                    return Err(Leave::Undo);
                };
                let line = input.line(*nul).filter(|line| *raw || !line.contains('\\'));
                let done = line.is_some();
                if let Some(line) = line {
                    if *whole {
                        let value = line_value(line, &mut self.line);
                        self.set(names[0], value);
                    } else {
                        let mut words = Words::new(line, &[], ifs);
                        for (at, slot) in names.iter().enumerate() {
                            let word = if at + 1 < names.len() {
                                words.next_word().unwrap_or_default()
                            } else {
                                words.rest()
                            };
                            self.set(*slot, value(word));
                        }
                    }
                }
                self.input = Some(input);
                if done { Ok(0) } else { Err(Leave::Undo) }
            }
            Step::If(branches, last) => {
                for (condition, body) in branches {
                    if self.list(condition)? == 0 {
                        return self.list(body);
                    }
                }
                self.list(last)
            }
            Step::While(until, condition, body) => {
                let mut status = 0;
                // `break` in the condition belongs to this loop, not to the one around it.
                while (self.list(condition).map_err(|_| Leave::Undo)? == 0) != *until {
                    match self.inner(body)? {
                        Some(new) => status = new,
                        None => return Ok(0),
                    }
                }
                Ok(status)
            }
            Step::For(slot, words, body) => {
                let mut values = Vec::new();
                for word in words {
                    self.words(word, &mut values)?;
                }
                let mut status = 0;
                for value in values {
                    self.set(*slot, value);
                    match self.inner(body)? {
                        Some(new) => status = new,
                        None => return Ok(0),
                    }
                }
                Ok(status)
            }
            Step::Case(word, items, index) => {
                let text = self.text(word, 0)?;
                let mut body = None;
                // Without its quotes, `?` stands for a character and not for a byte.
                let ascii = text.is_ascii();
                let start = if items.len() >= 16 && self.misses >= items.len() * 8
                    && let Some(table) = index.get_or_init(|| CaseIndex::new(items))
                    && (ascii || !table.ascii_only)
                {
                    table.start(&text)
                } else {
                    0
                };
                for (patterns, list) in &items[start..] {
                    for pattern in patterns {
                        if !ascii && pattern.iter().any(Piece::character) {
                            return Err(Leave::Undo);
                        }
                        if matches(pattern, &text) {
                            body = Some(list);
                            break;
                        }
                    }
                    if body.is_some() {
                        break;
                    }
                    self.misses += 1;
                }
                self.spare[0] = text;
                body.map_or(Ok(0), |body| self.list(body))
            }
        }
    }

    fn print(&mut self, text: &str, first: &mut bool) {
        if !std::mem::take(first) {
            self.output.push(b' ');
        }
        self.output.extend_from_slice(text.as_bytes());
    }

    /// One round doesn't collect more and more.
    fn printed(&self) -> Result<u8, Leave> {
        if self.output.len() > 64 * OUTPUT {
            return Err(Leave::Undo);
        }
        Ok(0)
    }

    /// One round of a loop in the loop. `None` ends it.
    fn inner(&mut self, body: &List) -> Result<Option<u8>, Leave> {
        match self.list(body) {
            Ok(status) => Ok(Some(status)),
            Err(Leave::Continue(1)) => Ok(Some(0)),
            Err(Leave::Break(1)) => Ok(None),
            Err(Leave::Continue(levels)) => Err(Leave::Continue(levels - 1)),
            Err(Leave::Break(levels)) => Err(Leave::Break(levels - 1)),
            Err(leave) => Err(leave),
        }
    }

    fn holds(&mut self, condition: &Condition) -> Result<bool, Leave> {
        Ok(match condition {
            Condition::And(a, b) => self.holds(a)? && self.holds(b)?,
            Condition::Or(a, b) => self.holds(a)? || self.holds(b)?,
            Condition::Not(condition) => !self.holds(condition)?,
            Condition::Empty(word) => {
                let text = self.text(word, 0)?;
                let empty = text.is_empty();
                self.spare[0] = text;
                empty
            }
            Condition::Same(left, right) => {
                let left = self.text(left, 0)?;
                let right = self.text(right, 1)?;
                let same = left == right;
                self.spare = [left, right];
                same
            }
            Condition::Match(word, pattern) => {
                let text = self.text(word, 0)?;
                if !text.is_ascii() && pattern.iter().any(Piece::character) {
                    return Err(Leave::Undo);
                }
                let result = matches(pattern, &text);
                self.spare[0] = text;
                result
            }
            Condition::Compare(op, left, right, loose) => {
                let left = self.operand(left, *loose)?;
                let right = self.operand(right, *loose)?;
                compute(*op, left, right)? != 0
            }
        })
    }

    fn operand(&mut self, word: &Word, loose: bool) -> Result<i64, Leave> {
        match word {
            Word::Fixed(Value::Number(number)) => return Ok(*number),
            Word::Parts(parts) => {
                if let [Part::Variable(slot, _)] = parts.as_slice()
                    && let Value::Number(number) = &self.values[*slot]
                {
                    return Ok(*number);
                }
            }
            Word::Fixed(_) => {}
        }
        let text = self.text(word, 0)?;
        let number = if loose {
            text.parse().ok()
        } else {
            canonical(&text)
        };
        self.spare[0] = text;
        number.ok_or(Leave::Undo)
    }

    fn value(&mut self, word: &Word) -> Result<Value, Leave> {
        match word {
            Word::Fixed(value) => return Ok(value.clone()),
            Word::Parts(parts) => match parts.as_slice() {
                [Part::Number(expr)] => return self.number(expr).map(Value::Number),
                [Part::Variable(slot, bare)] => match &self.values[*slot] {
                    Value::Number(number) => return Ok(Value::Number(*number)),
                    Value::Text(text) if !*bare || plain(text) => {
                        return Ok(Value::Text(text.clone()));
                    }
                    _ => {}
                },
                _ => {}
            },
        }
        let text = self.text(word, 0)?;
        let result = value(&text);
        self.spare[0] = text;
        Ok(result)
    }

    /// The text of a word, in the storage of `spare`.
    fn text(&mut self, word: &Word, spare: usize) -> Result<String, Leave> {
        let mut out = std::mem::take(&mut self.spare[spare]);
        out.clear();
        match word {
            Word::Fixed(Value::Number(number)) => {
                let _ = write!(out, "{number}");
            }
            Word::Fixed(Value::Text(text)) => out.push_str(text),
            Word::Fixed(Value::Unset) => return Err(Leave::Undo),
            Word::Parts(parts) => {
                for part in parts {
                    self.part(part, &mut out)?;
                }
            }
        }
        Ok(out)
    }

    fn part(&mut self, part: &Part, out: &mut String) -> Result<(), Leave> {
        let start = out.len();
        let bare = match part {
            Part::Text(text) => {
                out.push_str(text);
                return Ok(());
            }
            Part::Number(expr) => {
                let number = self.number(expr)?;
                let _ = write!(out, "{number}");
                return Ok(());
            }
            Part::Default(slot, default, bare) => {
                let mut digits = String::new();
                let text = match &self.values[*slot] {
                    Value::Unset => "",
                    _ => self.letters(*slot, &mut digits)?,
                };
                out.push_str(if text.is_empty() { default } else { text });
                *bare
            }
            Part::Variable(slot, bare) => {
                match &self.values[*slot] {
                    Value::Unset if self.nounset => return Err(Leave::Undo),
                    Value::Unset => {}
                    Value::Text(text) => out.push_str(text),
                    Value::Number(number) => {
                        let _ = write!(out, "{number}");
                        return Ok(());
                    }
                }
                *bare
            }
            Part::Element(array, key, bare) => {
                let place = self.place(key)?;
                match self.arrays[*array].get(&place) {
                    Some(text) => out.push_str(text),
                    None if self.nounset => return Err(Leave::Undo),
                    None => {}
                }
                *bare
            }
            Part::Count(array) => {
                let _ = write!(out, "{}", self.arrays[*array].len());
                return Ok(());
            }
            Part::Slice(slot, start, length, bare) => {
                let start = self.number(start)?;
                let length = match length {
                    Some(length) => {
                        let length = self.number(length)?;
                        // A negative one is a place.
                        usize::try_from(length).map_err(|_| Leave::Undo)?
                    }
                    None => usize::MAX,
                };
                let number;
                let text = match &self.values[*slot] {
                    Value::Unset if self.nounset => return Err(Leave::Undo),
                    Value::Unset => "",
                    Value::Text(text) if text.is_ascii() => text.as_str(),
                    Value::Text(_) => return Err(Leave::Undo),
                    Value::Number(value) => {
                        number = value.to_string();
                        &number
                    }
                };
                let from = usize::try_from(start).ok().or_else(|| {
                    let back = usize::try_from(start.unsigned_abs()).ok()?;
                    text.len().checked_sub(back)
                });
                if let Some(rest) = from.and_then(|from| text.get(from..)) {
                    out.push_str(rest.get(..length).unwrap_or(rest));
                }
                *bare
            }
            Part::Length(slot) => {
                let length = match &self.values[*slot] {
                    Value::Unset if !self.nounset => 0,
                    Value::Text(text) if text.is_ascii() => text.len(),
                    Value::Number(number) => number.to_string().len(),
                    // What is one character depends on the locale.
                    _ => return Err(Leave::Undo),
                };
                let _ = write!(out, "{length}");
                return Ok(());
            }
            Part::Cut {
                from,
                bare,
                cut,
                mark,
            } => {
                let mut digits = String::new();
                let text = self.letters(*from, &mut digits)?;
                out.push_str(cut.apply(text, mark));
                *bare
            }
            Part::Swap {
                from,
                bare,
                all,
                old,
                new,
            } => {
                let mut digits = String::new();
                let text = self.letters(*from, &mut digits)?;
                expansion::swap(text, (*all, old, new), out);
                *bare
            }
        };
        if bare && !plain(&out[start..]) {
            return Err(Leave::Undo);
        }
        Ok(())
    }

    /// The text in a variable, for which a number's is put into `digits`.
    fn letters<'a>(&'a self, slot: usize, digits: &'a mut String) -> Result<&'a str, Leave> {
        match &self.values[slot] {
            Value::Unset if self.nounset => Err(Leave::Undo),
            Value::Unset => Ok(""),
            Value::Text(text) => Ok(text),
            Value::Number(number) => {
                let _ = write!(digits, "{number}");
                Ok(digits)
            }
        }
    }

    fn variable(&self, slot: usize) -> Result<i64, Leave> {
        match &self.values[slot] {
            Value::Number(number) => Ok(*number),
            Value::Text(text) => canonical(text).ok_or(Leave::Undo),
            Value::Unset if self.nounset => Err(Leave::Undo),
            Value::Unset => Ok(0),
        }
    }

    fn element(&self, array: usize, place: &Place) -> Result<i64, Leave> {
        match self.arrays[array].get(place) {
            Some(text) => canonical(text).ok_or(Leave::Undo),
            None if self.nounset => Err(Leave::Undo),
            None => Ok(0),
        }
    }

    fn index(&mut self, key: &Expr) -> Result<Place, Leave> {
        let index = u64::try_from(self.number(key)?);
        index.map(Place::Index).map_err(|_| Leave::Undo)
    }

    /// Leaves out a part of an expression. What `$x` puts in has to be a number there, too: with
    /// an empty text the whole expression is a wrong one.
    fn skip(&mut self, expr: &Expr) -> Result<(), Leave> {
        match expr {
            Expr::Number(_) | Expr::Variable(_) | Expr::Step(..) => Ok(()),
            Expr::Text(..) | Expr::Element(_, _, Some(_)) => self.number(expr).map(drop),
            Expr::Unary(_, a)
            | Expr::Element(_, a, None)
            | Expr::Set(_, _, a)
            | Expr::StepElement(_, a, ..) => self.skip(a),
            Expr::Binary(_, a, b) | Expr::SetElement(_, a, _, b) => {
                self.skip(a)?;
                self.skip(b)
            }
            Expr::Choose(a, b, c) => {
                self.skip(a)?;
                self.skip(b)?;
                self.skip(c)
            }
        }
    }

    fn number(&mut self, expr: &Expr) -> Result<i64, Leave> {
        Ok(match expr {
            Expr::Number(number) => *number,
            Expr::Variable(slot) => self.variable(*slot)?,
            Expr::Element(array, key, signed) => {
                let place = self.index(key)?;
                if signed.is_some() && self.arrays[*array].get(&place).is_none() {
                    return Err(Leave::Undo);
                }
                let number = self.element(*array, &place)?;
                if number < 0 && signed.is_some_and(|signed| signed || number == i64::MIN) {
                    return Err(Leave::Undo);
                }
                number
            }
            Expr::SetElement(array, key, op, expr) => {
                let place = self.index(key)?;
                let number = match op {
                    Some(op) => {
                        let left = self.element(*array, &place)?;
                        let right = self.number(expr)?;
                        compute(*op, left, right)?
                    }
                    None => self.number(expr)?,
                };
                self.put(*array, place, number.to_string());
                number
            }
            Expr::StepElement(array, key, add, old) => {
                let place = self.index(key)?;
                let before = self.element(*array, &place)?;
                let after = before.wrapping_add(*add);
                self.put(*array, place, after.to_string());
                if *old { before } else { after }
            }
            Expr::Text(slot, signed) => {
                if matches!(self.values[*slot], Value::Unset) {
                    return Err(Leave::Undo);
                }
                let number = self.variable(*slot)?;
                if number < 0 && (*signed || number == i64::MIN) {
                    return Err(Leave::Undo);
                }
                number
            }
            Expr::Unary(op, inner) => {
                let number = self.number(inner)?;
                match op {
                    UnaryOperator::UnaryPlus => number,
                    UnaryOperator::UnaryMinus => number.wrapping_neg(),
                    UnaryOperator::BitwiseNot => !number,
                    UnaryOperator::LogicalNot => i64::from(number == 0),
                }
            }
            Expr::Binary(Op::LogicalAnd, left, right) => {
                if self.number(left)? != 0 {
                    i64::from(self.number(right)? != 0)
                } else {
                    self.skip(right)?;
                    0
                }
            }
            Expr::Binary(Op::LogicalOr, left, right) => {
                if self.number(left)? == 0 {
                    i64::from(self.number(right)? != 0)
                } else {
                    self.skip(right)?;
                    1
                }
            }
            Expr::Binary(op, left, right) => {
                let left = self.number(left)?;
                let right = self.number(right)?;
                compute(*op, left, right)?
            }
            Expr::Choose(test, yes, no) => {
                if self.number(test)? != 0 {
                    self.skip(no)?;
                    self.number(yes)?
                } else {
                    self.skip(yes)?;
                    self.number(no)?
                }
            }
            Expr::Set(slot, op, expr) => {
                let number = match op {
                    Some(op) => {
                        let left = self.variable(*slot)?;
                        let right = self.number(expr)?;
                        compute(*op, left, right)?
                    }
                    None => self.number(expr)?,
                };
                self.set(*slot, Value::Number(number));
                number
            }
            Expr::Step(slot, add, old) => {
                let before = self.variable(*slot)?;
                let after = before.wrapping_add(*add);
                self.set(*slot, Value::Number(after));
                if *old { before } else { after }
            }
        })
    }
}

fn compute(op: Op, left: i64, right: i64) -> Result<i64, Leave> {
    Ok(match op {
        Op::Add => left.wrapping_add(right),
        Op::Subtract => left.wrapping_sub(right),
        Op::Multiply => left.wrapping_mul(right),
        Op::Divide => left.checked_div(right).ok_or(Leave::Undo)?,
        Op::Modulo => left.checked_rem(right).ok_or(Leave::Undo)?,
        Op::Comma => right,
        Op::LessThan => i64::from(left < right),
        Op::LessThanOrEqualTo => i64::from(left <= right),
        Op::GreaterThan => i64::from(left > right),
        Op::GreaterThanOrEqualTo => i64::from(left >= right),
        Op::Equals => i64::from(left == right),
        Op::NotEquals => i64::from(left != right),
        Op::BitwiseAnd => left & right,
        Op::BitwiseXor => left ^ right,
        Op::BitwiseOr => left | right,
        Op::ShiftLeft | Op::ShiftRight => {
            let by = u32::try_from(right).ok().filter(|n| *n < 64);
            let by = by.ok_or(Leave::Undo)?;
            if matches!(op, Op::ShiftLeft) {
                left << by
            } else {
                left >> by
            }
        }
        // Rare, and with a negative exponent an error.
        Op::Power | Op::LogicalAnd | Op::LogicalOr => return Err(Leave::Undo),
    })
}
