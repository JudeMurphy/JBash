//! Whether a script can tell how the commands before the last one of a pipeline have ended.
//!
//! `PIPESTATUS` and `pipefail` tell it. If nobody asks, a search whose reader has left need not go
//! on just to find out. That has to be certain from the parsed script, so only the parts named here
//! count as harmless. Everything else is a question: `eval`, `source`, `set`, a function, a
//! substitution, a command whose name comes from a variable.
use crate::{harmless, literal};
use brush_parser::ast::{
    AssignmentName, AssignmentValue, Command, CommandPrefixOrSuffixItem as Item, CompoundCommand,
    CompoundList, CompoundListItem, IoFileRedirectTarget as Target, IoRedirect, Program,
    SimpleCommand, Word,
};

/// What the shell knows about names when the script starts.
pub(crate) struct Names<'a> {
    pub(crate) builtin: &'a dyn Fn(&str) -> bool,
    /// A variable that evaluates what it gets, such as `RANDOM`.
    pub(crate) integer: &'a dyn Fn(&str) -> bool,
}

impl Names<'_> {
    /// Whether no part of this script asks for the codes. Nothing else may run in its shell.
    pub(crate) fn unread(&self, program: &Program) -> bool {
        program.complete_commands.iter().all(|all| self.list(all))
    }

    fn list(&self, list: &CompoundList) -> bool {
        list.0.iter().all(|CompoundListItem(and_or, _)| {
            let mut pipelines = and_or.iter();
            pipelines.all(|(_, pipeline)| pipeline.seq.iter().all(|part| self.command(part)))
        })
    }

    fn command(&self, command: &Command) -> bool {
        let list = |inner: &CompoundList| self.list(inner);
        match command {
            Command::Simple(command) => self.simple(command),
            Command::Compound(command, redirects) => {
                redirects.iter().flat_map(|all| &all.0).all(redirect)
                    && match command {
                        CompoundCommand::BraceGroup(group) => list(&group.list),
                        CompoundCommand::Subshell(group) => list(&group.list),
                        CompoundCommand::ForClause(each) => {
                            !(self.integer)(&each.variable_name)
                                && each.values.iter().flatten().all(plain)
                                && list(&each.body.list)
                        }
                        CompoundCommand::IfClause(choice) => {
                            let mut others = choice.elses.iter().flatten();
                            list(&choice.condition)
                                && list(&choice.then)
                                && others.all(|other| {
                                    other.condition.iter().all(list) && list(&other.body)
                                })
                        }
                        _ => false,
                    }
            }
            Command::Function(_) => false,
        }
    }

    fn simple(&self, command: &SimpleCommand) -> bool {
        let words = || command.suffix.iter().flat_map(|suffix| &suffix.0);
        let sets = |word: &Item| matches!(word, Item::AssignmentWord(..));
        let known = match command.word_or_name.as_ref().map(|name| name.value.as_str()) {
            None | Some(":" | "cd" | "echo" | "false" | "pwd" | "true") => true,
            // Without an assignment it lists variables.
            Some("export") => words().next().is_some() && words().all(sets),
            Some(name) => {
                let name = name.strip_prefix("~/").unwrap_or(name);
                literal::literal(name.as_bytes()) && !(self.builtin)(name)
            }
        };
        let prefix = command.prefix.iter().flat_map(|prefix| &prefix.0);
        known
            && prefix.chain(words()).all(|item| match item {
                Item::IoRedirect(to) => redirect(to),
                Item::Word(word) => plain(word),
                Item::AssignmentWord(to, _) => match (&to.name, &to.value) {
                    (AssignmentName::VariableName(name), AssignmentValue::Scalar(value)) => {
                        !(self.integer)(name) && plain(value)
                    }
                    _ => false,
                },
                Item::ProcessSubstitution(..) => false,
            })
    }
}

fn redirect(redirect: &IoRedirect) -> bool {
    match redirect {
        IoRedirect::File(_, _, Target::Filename(word) | Target::Duplicate(word))
        | IoRedirect::HereString(_, word)
        | IoRedirect::OutputAndError(word, _) => plain(word),
        IoRedirect::File(_, _, Target::Fd(_)) => true,
        IoRedirect::HereDocument(_, document) => {
            !document.requires_expansion || plain(&document.doc)
        }
        IoRedirect::File(_, _, Target::ProcessSubstitution(..)) => false,
    }
}

/// Whether the shell puts nothing but plain variables into this word.
fn plain(word: &Word) -> bool {
    let text = &word.value;
    // Braces come first, so `$PIPE{STATUS,X}` is `$PIPESTATUS $PIPEX`.
    let braces = text.contains('$') && text.replace("${", "").contains('{');
    !braces
        && !text.contains("PIPESTATUS")
        && !text.contains("\\\n")
        && harmless::harmless(text, &|_| false)
}
