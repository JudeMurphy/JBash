//! Which words the shell may expand once more when it leaves a pipeline to the programs.

/// Two of these give another number each time, two another one in each stage.
pub(crate) const CHANGING: [&str; 4] = ["RANDOM", "SRANDOM", "BASHPID", "BASH_SUBSHELL"];

/// Whether expanding this text a second time gives the same and changes nothing. `number` tells
/// whether a variable holds a plain number.
pub(crate) fn harmless(text: &str, number: &dyn Fn(&str) -> bool) -> bool {
    if let Some((before, after)) = text.split_once("$((") {
        let Some((sum, after)) = after.split_once("))") else {
            return false;
        };
        let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
        return !sum.contains("++")
            && !sum.contains("--")
            && sum
                .split([' ', '+', '-', '*'])
                .all(|part| digits(part) || number(part.strip_prefix('$').unwrap_or(part)))
            && harmless(before, number)
            && harmless(after, number);
    }
    if text.contains('`') || text.contains("<(") || text.contains(">(") {
        return false;
    }
    text.split('$').skip(1).all(|after| {
        let braced = after.strip_prefix('{');
        let name = braced.unwrap_or(after);
        let end = name
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .unwrap_or(name.len());
        let (name, next) = name.split_at(end);
        if CHANGING.contains(&name) {
            return false;
        }
        if braced.is_none() {
            return !name.is_empty() || !next.starts_with(['(', '[']);
        }
        !name.is_empty()
            && (next.starts_with(['}', '#', '%', '/', '-', '+'])
                || next.starts_with(":-")
                || next.starts_with(":+"))
    })
}

#[cfg(test)]
#[test]
fn only_plain_reads_of_variables_are_expanded_twice() {
    for text in [
        "a/$b/${c}.x",
        "$1",
        "$@",
        "$?",
        "$",
        "end$",
        "a$'\\n'",
        "~/x",
        "*.rs",
        "{a,b}",
        "${x:-y}",
        "${x-$y}",
        "${x:+y}",
        "${x%.rs}",
        "${x##*/}",
        "${x//a/b}",
        "\"$x\"[1]",
        "$((n-12)),$(($n + 1))p",
        "$((1))$((2 * n))",
    ] {
        assert!(harmless(text, &|name| name == "n"), "{text}");
    }
    for text in [
        "$(date)",
        "`date`",
        "$((i++))",
        "$((n++))",
        "$((n - --n))",
        "$((x + 1))",
        "$(($1))",
        "$((n=1))",
        "$((n/0))",
        "$(((n)))",
        "$((n",
        "$((1))$(date)",
        "$(date)$((1))",
        "$[i++]",
        "${x:=y}",
        "${x=y}",
        "${x:?no}",
        "${x?no}",
        "${!x}",
        "${#x}",
        "${a[i++]}",
        "${x:i++}",
        "${x@P}",
        "${x:-$(date)}",
        "<(date)",
        ">(cat)",
        "$RANDOM",
        "a${RANDOM}",
        "$SRANDOM",
        "$BASHPID",
        "${BASH_SUBSHELL}",
        "${",
        "$b$(x)",
    ] {
        assert!(!harmless(text, &|name| name == "n"), "{text}");
    }
}
