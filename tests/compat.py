"""Black-box tests. Use only trusted binaries and the synthetic fixtures below."""
import argparse
import os
from pathlib import Path
import random
import signal
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / 'target'
JBASH = Path(os.getenv('JBASH', TARGET / 'release/jbash')).resolve()
BASH = TARGET / 'oracle/bash53'


def environment(home):
    return dict(HOME=str(home), PATH='/usr/bin:/bin', LC_ALL='C', TERM='dumb',
                TMPDIR=str(home), PWD=str(home))


def run(exe, home, args, stdin='', extra=None, timeout=5):
    env = environment(home)
    env.update(extra or {})
    with subprocess.Popen([exe, *args], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, cwd=home, env=env, start_new_session=True) as p:
        try:
            out, err = p.communicate(stdin.encode(), timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            p.communicate()
            raise AssertionError(f'timed out: {args!r}')
    files = {str(f.relative_to(home)): (f.stat().st_mode, f.read_bytes() if f.is_file() else None)
             for f in home.rglob('*')}
    return p.returncode, out, err, files


def cases():
    commands = {
        'empty': '',
        'noop': ':',
        'true': 'true',
        'false': 'false',
        'status': 'exit 259',
        'boolean': 'false && echo bad; ! false || echo bad; true && echo ok',
        'stdout-stderr': 'printf out; printf error >&2; exit 42',
        'literal-backslash': r"""x=yes; printf '%s\n' "\n" "\w\q" "\\n" "\$x" "\n$x" "a\"b" "x\
y"; printf "%s\n" "one" "two" """,
        'pipeline-errexit': r"""set -e; ! false; false && echo skip; false || echo or; if false; then echo bad; fi; true && false; echo bad""",
        'append-index': """a=([7]=c); a[2]+=a; a[2]+=b; a[-1]+=é; a[9]+=''; printf '<%s>' "${a[@]}"; a[7]=d; echo "${a[7]}" """,
        'append-assoc': """declare -A h; k='two words'; h[$k]+=a; h[$k]+=β; h[file]=old; h[file]+=1; printf '%s:%s' "${h[$k]}" "${h[file]}" """,
        'append-number': """declare -ai n; n[2]+=7; n[-1]+=-5; declare -Ai h; h[key]=17; h[key]+=3; echo "${n[2]}:${h[key]}" """,
        'append-empty': """v=(); v[2]+=x; v[2]+="${v[2]}"; v[9]=''; v[9]+=z; printf '%s' "${v[@]}" """,
        'case-path': r"""for p in a.rs b.c sub/c.py a..b x 'x y'; do case "$p" in *.rs|*.c) echo source;; sub/*) echo dir;; *..*) echo dots;; *) echo other;; esac; done""",
        'case-overlap': r"""for v in aba abba src/file.rs src/a/b.rs src/.rs src/a.py; do case "$v" in ab*ba) echo both;; src/*.rs) echo rust;; src/*.[ph]*) echo other;; *) echo fallback;; esac; done""",
        'case-dynamic': r"""x='a[b]*?'; t='[b]*'; case "$x" in *"$t"*) echo yes;; esac; case "$x" in "$t"*) echo no;; esac; echo $?""",
        'case-empty': r"""v=; t=; case "$v" in *"$t"*) echo empty;; esac; case "$v" in a*) false;; esac; echo $?""",
        'case-position': r"""set -- 'café /x.rs' 'café'; case "$1" in "$2"*) echo "$1";; esac""",
        'case-fallthrough': r"""v=go; case "$v" in g*) v=stop; echo one;;& go) echo two;& other) echo three;; esac""",
        'case-side-effect': r"""x=test; unset y; case "$x" in no) echo bad;; "${y:=test}") echo "$y";; esac; echo "$y" """,
        'case-folded': r"""shopt -s nocasematch; v=HELLO; case "$v" in h*o) echo yes;; esac""",
        'path-predicates': r"""mkdir d; cd d; touch 'with space'; ln -s 'with space' link; ln -s nowhere bad; for p in '' . link bad missing 'with space'; do test -f "$p"; echo $?; [ -e "$p" ]; echo $?; test -d "$p"; echo $?; [ -L "$p" ]; echo $?; [ -h "$p" ]; echo $?; done; rm link bad""",
        'path-replaced': r"""test -f here; echo $?; touch here; [ -f here ]; echo $?; rm here; test -e here; echo $?""",
        'joined-paths': r"""d='dir with *'; f='abc[1]'; empty=; echo "$d/$f.rs" "$d/$empty/$f" "$d${f}tail" """,
        'joined-positional': r"""set -- 'a*b' 'c d'; echo "[$1]/$2" "$1$2" "${1}.rs" "$10" """,
        'joined-empty': r"""v=; w=; printf '<%s>\n' "$v$w" "$v$unset" "$v${w}*" """,
        'joined-escaping': r"""x='$(echo oops)'; y=été; printf '%s\n' "$x/$y" "$y:\$x" "$x$(echo ok)" """,
        'joined-side-effects': r"""v=abc; unset u; a="$v:${u:=val}/$v"; echo "$a" "$u" """,
        'joined-array': r"""a=(first second); x=path; printf '%s\n' "$x/${a[1]}" "$x/${a[@]}" """,
        'printf-fields': r"""printf 'key=%s:%s\n' 'one two' '?' 'last'; printf '%s%s%s' a b c d""",
        'printf-missing': r"""printf '<%s:%s>\n'; printf '%s%send' ''; printf '%s:%s\0' a b c d""",
        'printf-other': r"""printf '%s%% %s\n' a b; printf '%s %d\n' x 42; printf '%s\t%s\n' a b""",
        'printf-pairs-file': r"""printf '%s:%s\n' {1..4097} > saved; wc -l < saved""",
        'printf-delimiters': r"""printf '%s\n' x "" "a b" '-v' 'é' '*'; printf '%s\0' 1 2 ""; printf '%s\t' A B""",
        'printf-empty': r"""printf '%s\n'; printf '%s '; printf '%s'; printf '%s\0'""",
        'printf-function': r"""printf() { echo custom; }; printf '%s\n' x; builtin printf '%s\n' y""",
        'printf-file': r"""printf '%s\n' "one" "two" > saved; cat saved; printf '%s\n' err >&2""",
        'printf-general': r"""printf -v x '%s\n' abc; printf '%d:%s\n' 1 "$x"; printf '%s\n' a | cat""",
        'printf-args': r"""f() { IFS=:; printf '%s\n' "$@" "${@}"; }; f "a:b" "" "x y" "*"; f""",
        'printf-buffer': r"""printf '%s\n' {1..4096} > saved; wc -c < saved""",
        'quotes': r'''v='a  b'; printf '<%s>\n' "$v" '$v' "" x\ y a"$v"z ''',
        'escape': r'''printf '%s' $'tab\tline\n' "a\$b"''',
        'arguments': 'printf "[%s]" "$0" "$#" "$@" "$*"',
        'quoted-list': r'''IFS=:; set -- "" "a:b" "*" "" "x y"; printf "<%s>" "$@" "$*" "L$@R"''',
        'quoted-empty': r'''set --; printf "<%s>" x "$@" "$*" "" "$unset" y''',
        'quoted-mixed': r'''touch file; shopt -s nullglob; v="a *"; printf "<%s>" "$v" "$v"f* "$v"* $v "f"*''',
        'quoted-array': r'''a=("" "a b" "" "*" ""); IFS=:; printf "[%s]" "${a[@]}" "${a[*]}" "L${a[@]}R"''',
        'quoted-side-effect': r'''v=old; printf "[%s]" "$v${a:=a}$((i+=1))" "$a" "$i"''',
        'split': 'IFS=:; v="a:b c"; printf "<%s>" $v "$v"',
        'parameters': 'v=abcdef; printf "%s " "${v:1:3}" "${v#abc}" "${v%ef}" "${#v}" "${v/b/!}"',
        'scalar-values': r'''v='*[x] a b'; IFS=x; printf '<%s>' "$v" "${v}" '$v' "$v""$v" "$v"'' '' '*' ""''',
        'scalar-escape': r'''v=hey; printf '<%s>' "\$v" "a\\b" "$v"'\n' "a\"b" "'foo'"''',
        'scalar-fallback': r'''v=ok; a=(one two); ref=v; printf '<%s>' "${!ref}" "${a[@]}" "${a[1]}" "$missing"''',
        'scalar-trim': r'''v=abcabc; sep=bc; a=${v#*"$sep"}; b=${v%%"$sep"*}; printf '[%s]' "$a" "$b" "${v##*"$sep"}" "${v%"$sep"*}"''',
        'scalar-mutating': r'''a=afooa; b=${a#*"${v:=foo}"}; echo "$b,$v"''',
        'scalar-side-effects': r'''v=old; x="$v$(printf new)"; v=''; printf '[%s]' "$x" "${v:=new}" "$v"''',
        'trim-path': 'v=src/a/test.rs; printf "[%s]" "${v#*/}" "${v##*/}" "${v%/*}" "${v%%/*}"',
        'trim-overlap': 'v=aaa; printf "[%s]" "${v#*aa}" "${v##*aa}" "${v%aa*}" "${v%%aa*}"',
        'trim-edges': 'for v in "" , a, ,b c a,b,c; do printf "[%s]" "${v#*,}" "${v##*,}" "${v%,*}" "${v%%,*}"; done',
        'trim-multiline': r'''v=$'é:\nβ:😀'; printf "[%s]" "${v#*:}" "${v##*:}" "${v%:*}" "${v%%:*}"''',
        'trim-pattern': r'''v='*x1.x2'; printf "[%s]" "${v##\*x}" "${v##*[0-9].}" "${v#*}" "${v%?2}"''',
        'trim-delimiters': r'''v='ab*cd*ef'; d='*'; printf "[%s]" "${v#*"$d"}" "${v##*"$d"}" "${v%"$d"*}" "${v%%"$d"*}"''',
        'trim-empty-delimiter': r'''v=abc; d=; printf "[%s]" "${v#*"$d"}" "${v##*"$d"}" "${v%"$d"*}" "${v%%"$d"*}"''',
        'trim-exact': r'''v='[a]src/foo[ab]'; printf "[%s]" "${v#"[a]"}" "${v##"[a]"}" "${v%"[ab]"}" "${v%%"[ab]"}"''',
        'trim-lines': r'''nl=$'\n'; rest=$'one/a b\ntwo/*\nthree/c\n'; while [ -n "$rest" ]; do entry=${rest%%"$nl"*}; rest=${rest#*"$nl"}; printf "%s\n" "${entry##*/}"; done''',
        'replace-literal': r'''v=aaaaa; r='$1'; printf "[%s]" "${v/aa/$r}" "${v//aa/$r}" "${v//aa/}" "${v//xyz/z}"''',
        'replace-array': 'a=(src "src src" "" ab); n=src; r="new dir"; printf "[%s]" "${a[@]//$n/$r}"',
        'replace-quoted': r'''v='a*b*c'; printf "[%s]" "${v//"*"/x}" "${v//\*/y}" "${v//[ab]/.}"''',
        'replace-crlf': r'''v=$'a\r\nb\r\n'; printf "[%s]" "${v//$'\r'/}"''',
        'replace-anchors': 'v=abcabc; printf "[%s]" "${v/#abc/x}" "${v/%abc/y}" "${v//a?c/z}"',
        'replace-nocase': 'shopt -s nocasematch; v=srcSRC; printf "[%s]" "${v//src/lib}"',
        'default': 'unset x; echo "${x:-unset}" "${x:=set}" "${x:+yes}" "$x"',
        'indirect': 'a=word; b=a; echo "${!b}"',
        'brace': 'printf "%s," {a,b}{01..03}',
        'tilde': '[[ ~ == "$HOME" ]] && echo home',
        'indexed': 'a=(one "two words"); a[5]=end; printf "<%s>" "${#a[@]}" "${!a[@]}" "${a[@]}"',
        'assoc': 'declare -A a; a[x]=one; a["two words"]=2; echo "${a[x]}" "${a[two words]}"',
        'function': 'x=out; f(){ local x=in; echo "$x:$1"; return 9; }; f ok; echo "$?:$x"',
        'arithmetic': 'x=2; ((x+=3)); echo "$((x**2)) $((1<<4)) $((7%4))"',
        'conditional': 'if [[ abc == a* && 3 -gt 1 ]]; then echo ok; else echo bad; fi',
        'test-strings': r'''for v in "" "a b" "*" "!" "]"; do [ -n "$v" ]; echo $?; test -z "$v"; echo $?; [ "$v" = "*" ]; echo $?; test "$v" != "!"; echo $?; done''',
        'test-numbers': r'''for op in -eq -ne -lt -le -gt -ge; do for x in -12 +9 009 10; do [ "$x" "$op" 9 ]; echo $?; test 9 "$op" "$x"; echo $?; done; done''',
        'test-errors': r'''{ test 1 -gt xyz; echo $?; [ -z ""; echo $?; test -n; echo $?; } 2>/dev/null''',
        'test-resolution': r'''test() { echo custom; return 9; }; test -n ok; echo $?; builtin test -n ok; echo $?; [ -z x ] || echo no''',
        'test-redirect': r'''test -z x > f; echo $?; [ -n x ] | cat; echo "${PIPESTATUS[*]}"; test -f f''',
        'test-logic': r'''[ ! -n "" ] && test x == x && test -n x -a -z "" && echo ok''',
        'regex': '[[ word42 =~ ([a-z]+)([0-9]+) ]] && echo "${BASH_REMATCH[2]}"',
        'loops': 'for i in 1 2 3; do [ "$i" = 2 ] && continue; echo "$i"; done; i=0; while ((i<2)); do ((++i)); done; echo "$i"',
        'case': 'case hello in x) exit 8;; h*) echo match;; esac',
        'case-log': r'''v=$'a\n[x]*?\nz'; for t in "" "[x]" "*" "?" "x*" "a" "z" $'\n'; do case "$v" in *"$t"*) printf '<%s>' "$t";; esac; done''',
        'case-stars': r'''for v in abc abcd xabc xabcx axc xyz ""; do case "$v" in abc) echo exact;; abc*) echo head;; *abc) echo tail;; *abc*) echo middle;; a?c) echo pattern;; *) echo any;; esac; done''',
        'case-quoted': r'''v="a*b"; case "$v" in "a*"*) echo prefix;; esac; case "$v" in *"*b") echo suffix;; esac; case "$v" in 'a*b') echo literal;; esac''',
        'case-nocase': r'''shopt -s nocasematch; v=App.RS; t=PP; case "$v" in *.rs) echo ok;; esac; [[ $v == *"$t"* ]] && echo yes''',
        'case-fallback': r'''for v in "a.b" "acb" "a*b"; do [[ $v == *"."* ]] && echo dot; [[ $v == a[bc]b ]] && echo class; [[ $v == a\*b ]] && echo star; done''',
        'subshell': 'x=old; (x=new; echo "$x"; exit 8); echo "$?:$x"',
        'substitution': r'''a=$(printf 'a\n\n'); echo "$a:$(echo "$(printf b)")"''',
        'read-sub': r'''f='a b'; printf '  a\nb \n\n' > "$f"; v=$(<"$f"); printf '[%s][%s]' "$?" "$v"''',
        'read-nested': r'''printf value > f; v=$(<"$(printf f)"); echo "$?:$v"; echo "$(<f; printf other)"''',
        'read-empty': ': > f; v=$(<f); echo "$?:[$v]"',
        'read-missing': '{ v=$(<missing); echo "$?:[$v]"; } 2>/dev/null',
        'read-errexit': 'set -e; { v=$(<missing); echo bad; } 2>/dev/null',
        'process-sub': 'cat <(printf hello)',
        'pipe': 'printf "hello" | tr a-z A-Z | cat',
        'pipe-status': 'false | true; echo "$? ${PIPESTATUS[*]}"',
        'pipefail': 'set -o pipefail; (exit 12) | (exit 7) | true; echo "$? ${PIPESTATUS[*]}"',
        'sigpipe': 'set -o pipefail; yes | head -n 1; echo "$? ${PIPESTATUS[*]}"',
        'descriptors': 'printf a > f; printf b >> f; cat < f; { echo out; echo err >&2; } > g 2>&1',
        'redirect-order': '{ echo out; echo err >&2; } 2>&1 > f',
        'extra-fd': 'exec 7>side; printf text >&7; exec 7>&-; cat side',
        'heredoc': 'x=val\ncat <<END\n$x\nEND\ncat <<\'END\'\n$x\nEND\n',
        'herestring': 'read -r input <<< "hello world"; echo "$input"',
        'globs': 'touch b.txt a.txt .c.txt; printf "%s:" *.txt *.missing',
        'shopt': 'shopt -s nullglob; a=(*.none); echo "${#a[@]}"',
        'set-e': 'set -e; false; echo bad',
        'set-e-context': 'set -e; if false; then echo bad; fi; false || echo ok',
        'trap': """trap 'echo done:$?' EXIT; exit 23""",
        'trap-override': """trap 'exit 7' EXIT; exit 9""",
        'background': '/bin/sleep 0.01 & p=$!; wait "$p"; echo "$?"',
        'wait': '(exit 13) & wait; echo "$?"',
        'exec': 'exec /bin/echo replaced; echo bad',
        'source': """printf 'x=loaded\n' > lib; . ./lib; echo "$x" """,
        'alias': """shopt -s expand_aliases\nalias greet='echo hello'\ngreet world""",
        'directories': 'mkdir sub; cd sub && printf OK > output; cd ..; cat sub/output',
        'export': 'export greeting=hello; /usr/bin/printenv greeting',
        'read': r'''printf 'hello world\n' | (read -r a b; echo "$b $a")''',
        'large-pipe': 'head -c 262144 /dev/zero | wc -c',
        'literal-args': 'echo hello   world',
        'echo-options': 'echo -n hello',
        'subshell-signal': '/bin/sh -c \'kill -TERM $$\'; echo "$?"',
        'wait-pid': '/usr/bin/false & pid=$!; wait "$pid"; echo "$?"; test "$!" = "$pid"',
        'wait-next': '/usr/bin/false & pid=$!; wait -n -p got; echo "$?"; test "$got" = "$pid"',
        'wait-multiple': '/bin/sleep 0.02 & a=$!; /usr/bin/false & b=$!; wait "$a" "$b"; echo "$?"',
        'trap-usr': """trap 'echo caught:$?' USR1; kill -USR1 $$; echo ok""",
        'trap-term': """trap 'exit 27' TERM; kill -TERM $$; echo no""",
        'trap-ignore': """trap '' USR2; kill -USR2 $$; echo ok""",
        'trap-reset': """trap 'echo ignored' USR1; trap - USR1; kill -USR1 $$; echo no""",
        'trap-err': """trap 'echo failed:$?' ERR; false; echo ok""",
        'trap-ext': """trap 'echo received' USR1; /bin/kill -USR1 $$; echo ok""",
        'status-143': "/bin/sh -c 'exit 143'; echo $?",
        'words': 'v=ok; printf "%s " ' + 'a'*32 + ' ' + 'a'*31 + '$v ' + 'b'*71 + '"/$v"',
        'quoted-var': 'x="a b"; y="*"; printf "[%s]" "$x" "$y" "x$y"',
        'glob-hidden': 'touch .hidden x; shopt -s dotglob; printf "%s:" *',
        'read-pipe': 'printf "abc" | cat > side; wc -c < side',
        'pipeline-scope': 'x=outer; echo inner | read x; echo "$x"',
        'lastpipe': 'shopt -s lastpipe; echo inner | read x; echo "$x"',
        'nested': 'f(){ printf "%s" "$1"; }; printf "[%s]" "$(f "$(f nested)")"',
    }
    for label, code in commands.items():
        yield label, ['-c', code, 'test', 'a b', '', 'c'], '', {}, {}
    for i, fmt in enumerate(['%s', '%s\\n', '%s\\0', '%s\\t', '<%s:%s>\\n', '%d', '%%:%s', '%s\\\\n']):
        for count in (0, 1, 3):
            args = ['7', '8', '9'] if fmt == '%d' else ['a b*', '', 'é$(echo nope)']
            yield f'print-{i}-{count}', ['-c', f""" printf '{fmt}' "$@" """, 's', *args[:count]], '', {}, {}
    yield 'bare-print', ['-c', 'printf ready'], '', {}, {}
    yield 'print-init', ['-c', 'printf ready'], '', {'init': 'printf(){ echo function; }\n'}, {'BASH_ENV':'./init'}
    yield 'print-redirect', ['-c', 'printf ready >log'], '', {}, {}
    yield 'print-quoted', ['-c', """printf 'a%s' 'x' '%s' "$@" """, 't', 'ok'], '', {}, {}
    yield 'append-blocks', ['-c', 'declare -A a; for p in "$@"; do a[key]+="$p"; done; printf "%s" "${a[key]}"', 'test', *(['x' * 1024] * 256)], '', {}, {}
    yield 'read-large', ['-c', 'v=$(<report); printf "%s" "$v"'], '', {'report': 'src/é\r\n' * 32768}, {}
    yield 'pipe-large', ['-c', 'v=$(cat <report); printf "%s" "$v"'], '', {'report': 'a' * 262144}, {}
    yield 'stdin', ['-s', '--', 'one two'], 'echo "$1"\nif true; then\n echo yes\nfi\nexit 5\n', {}, {}
    yield 'script', ['test.sh', 'one two'], '', {'test.sh': '#!/bin/bash\necho "$0:$1"\nexit 9\n'}, {}
    yield 'posix', ['--posix','-c', 'f(){ echo "$1"; }; f hi'], '', {}, {}
    yield 'options', ['-eu', '-o', 'pipefail', '-c', 'false | true; echo BAD'], '', {}, {}
    yield 'parse-only', ['-n', '-c', 'echo BAD > f'], '', {}, {}
    yield 'startup', ['-c', 'echo "$x"'], '', {'init': 'x=read\n'}, {'BASH_ENV': '$HOME/init'}
    yield 'startup-exit', ['-c', 'echo bad'], '', {'init': 'exit 17\n'}, {'BASH_ENV': './init'}
    yield 'stdin-read', ['-s'], 'read x\ninput\necho "$x"\n', {}, {}
    yield 'parse-script', ['-n','check.sh'], '', {'check.sh':'printf bad > side\n'}, {}
    yield 'noexec-loop', ['-n','-c','while true; do :; done'], '', {}, {}
    yield 'startup-override', ['-c','true'], '', {}, {'BASH_FUNC_true%%':'() { echo overridden; }'}
    yield 'startup-func', ['-c', 'true'], '', {'init': 'true(){ echo custom; }\n'}, {'BASH_ENV': './init'}


def generated(count):
    rng = random.Random(481516)
    # Only data inside single quotes varies. No arbitrary source is executed.
    for i in range(count):
        value = ''.join(rng.choices('ab $*?{}"()<>!;|#~:\\-\t\n', k=rng.randrange(75)))
        expression = rng.choice(['"$v"', '"${v:-no}"', '"${#v}"', '"${v//a/z}"', '"${v%?}"', '$v'])
        trims = '"${v#*:}" "${v##*:}" "${v%:*}" "${v%%:*}" "${v//ab/xy}"'
        code = f"""v='{value}'; printf '<%s>\\n' {expression}; printf '[%s]' {trims}"""
        code += r'''; t=${v:0:3}; case "$v" in *"$t"*) printf hit;; esac; printf '<%s:%s>\n' "$v/$t" "$t${v}end" "$v"; [ -n "$v" ]'''
        yield f'quoted-{i}', ['-c', code], '', {}, {}


def check(oracle, case):
    label, args, stdin, fixtures, env = case
    results = []
    for exe in [oracle, JBASH]:
        with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
            home = Path(tmp)
            for name, data in fixtures.items():
                (home / name).write_text(data)
            results.append(run(exe, home, args, stdin, env))
    if results[0] != results[1]:
        print(label, repr(results[0])[:350], '!=', repr(results[1])[:350])
        return False
    return True


if __name__ == '__main__':
    cli = argparse.ArgumentParser()
    cli.add_argument('--bash', type=Path, default=BASH)
    cli.add_argument('--fuzz', type=int, default=256)
    args = cli.parse_args()
    tests = [*cases(), *generated(args.fuzz)]
    passed = sum(check(args.bash.resolve(), case) for case in tests)
    print(f'{passed}/{len(tests)} exact matches ({len(tests)-args.fuzz} cases, {args.fuzz} generated)')
    raise SystemExit(passed != len(tests))
