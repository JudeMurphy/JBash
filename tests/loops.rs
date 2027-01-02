//! A loop gives what it gives in Bash, however it is run. All have enough rounds to be run as
//! a whole, and most have one that can't.

#[path = "support/like.rs"]
mod like;
#[allow(dead_code, reason = "other tests need the rest")]
mod support;

use like::like_bash;
use std::{
    fs, io,
    os::{fd::OwnedFd, unix::net::UnixDatagram},
    time::Duration,
};
use support::{TempDir, finish, jbash, shell};

#[tokio::test]
async fn loops_that_compute() -> io::Result<()> {
    like_bash(&[
        "i=0; while [ $i -lt 100 ]; do i=$((i+1)); done; echo $i $? $_",
        "i=0; until [ $i -ge 100 ]; do i=$((i + 3)); done; echo $i $?",
        "for i in {1..50}; do s=$s$i; t+=x; done; echo $s $t ${#s} $_",
        "for ((i=0;i<50;i++)); do ((n+=i)); done; echo $n $i",
        "n=0; for ((i=0;i<20;i++)); do for j in 1 2 3; do [ $j = 2 ] && continue; ((n+=j)); done; [ $i = 15 ] && break; done; echo $n $i $j",
        "i=0; while :; do i=$((i+1)); if [ $i -gt 40 ]; then break; fi; case $i in *9) l=$l,$i;; 1?) k=$i;; esac; done; echo $i $l $k",
        "i=0; while ((i++ < 40)); do x=$((9223372036854775807 + i)); done; echo $i $x",
        "i=20; while [ $i -gt -20 ]; do i=$((i-1)); x=$((5 - $i)); y=$((5-$i)); done; echo $i $x $y $?",
        "i=30; while [ $i -ge 0 ]; do i=$((i-1)); x=$((100 / i)); done; echo $i $x $?",
        "set -e; i=0; while [ $i -lt 30 ]; do i=$((i+1)); [ $i != 25 ]; done; echo $i",
        "set -e; i=0; while [ $i -lt 30 ]; do i=$((i+1)); [ $i != 25 ] && x=$i; done; echo $i $x",
        "set -u; for i in {1..30}; do x=$i; if [ $i = 20 ]; then y=$z; fi; done; echo $x",
        "declare -i n; for i in {1..30}; do n+=1; done; echo $n",
        "set -e; declare -i n=-40; while ((n<40)); do n+=2; done; echo $n $?; n+=2+3; echo $n",
        "declare -i n=0; for i in {1..40}; do n+=010; done; echo $n",
        "declare -i n=1; for i in {1..40}; do n+=-3; n=2*n; done; echo $n",
        "for i in {1..30}; do n=08; m=$((n+1)); done; echo $m",
        "for i in {1..30}; do n=010; m=$((n+1)); done; echo $m $n",
        "f() { local i; for i in {1..30}; do a=$i; local_=$1$i; done; echo $i; }; i=q; f zz; echo $i $a $local_",
        r#"for i in {1..30}; do a=x; [ $a = "$b" ]; done; echo $?"#,
        r#"for i in {1..30}; do x="a b"; [ $x = y ]; done; echo $?"#,
        "for i in {1..30}; do [[ $i -gt 5 && $i != 7 || $i == 2* ]] && k=$i$k; done; echo $k",
        "p=a.b.c; for i in {1..30}; do q=${p%.*}; r=${p##*.}; s=${p#*.}$i; t=${p%%.*}; done; echo $q $r $s $t",
        "IFS=1; for i in {1..30}; do x=$i; [ $i = 11 ]; done; echo $?",
        "for i in {1..30}; do x=$i; until [ $x -le 0 ]; do x=$((x-1)); case $x in 5) break;; 4) continue 2;; esac; c=$((c+1)); done; done; echo $x $c",
        "readonly r=1; for i in {1..30}; do if [ $i = 20 ]; then r=2; fi; x=$i; done; echo $x",
        r#"for i in {1..30}; do x='a b'"c\"d"$i; done; echo "$x""#,
        r#"for i in {1..2000}; do s="$s line $i"; done; echo ${#s}; echo "$s" | cksum"#,
        r#"for i in {1..30}; do for j in 1 2; do continue 2; done; x=$i; done; echo "[$x]$i""#,
        "for i in {1..30}; do for j in {1..5}; do for k in a b; do [ $j = 3 ] && break 2; n=$n$j$k; done; done; n=$n.; done; echo $n",
        "i=0; while [ $i -lt 30 ]; do i=$((i+1)); false; done; echo $?",
        "i=0; while [ $i -lt 30 ]; do i=$((i+1)); [ $i = 30 ]; done; echo $?",
        "for i in {1..30}; do [ $i = 3 ]; done; echo $?",
        r#"for i in {1..30}; do x=$i; done; echo "$_""#,
        "for i in {1..30}; do case $i in 4) x=a;; esac; done; echo $?",
        "for i in {1..40}; do case $i in [1-3]?) a=$a$i;; [!12]) b=$b,$i;; *[0-9]) c=$i;; esac; done; echo $a $b $c",
        r#"for i in B _ z9 "" "]" - a.b x-1; do for k in {1..20}; do case "$i" in [A-Z_]) x=1;; [a-z][0-9]) x=2;; *[.-]?) x=3;; [!a-z]) x=4;; [[:lower:]]*) x=5;; *) x=6;; esac; done; echo $x; done"#,
        "for i in {1..30}; do [[ x$i == x[1-4]* && $i != *[05] ]] && n=$n$i; done; echo $n",
        "i=5; while [ $i -gt 0 ] || [ $i -gt -30 ]; do i=$((i - 1)); done; echo $i",
        "x=1; for i in {1..70}; do x=$((x*3)); done; echo $x",
        "for i in {1..30}; do x=$((1<<i)); y=$((x>>2 | 1 & 3 ^ i)); done; echo $x $y",
        "for i in {1..30}; do x=$((i%2 ? i : -i)); y=$((!x + ~x)); done; echo $x $y",
        "for i in {1..30}; do x=$((2**i)); done; echo $x",
        "x=-3; for i in {1..30}; do y=$((5-$x)); z=$((5 - $x * $x)); done; echo $z $y",
        "for i in {1..30}; do [ $i -lt x ] || y=$i; done 2>/dev/null; echo $y",
        "f() { for i in {1..30}; do x=$((x+i)); [ $i = 20 ] && return 7; done; }; f; echo $? $x $i",
        "f() { local s=0 i=0; while [ $i -lt 30 ]; do i=$((i+1)); s=$((s+i)); done; echo $s; }; i=q; f; echo $i$s",
    ])
    .await
}

#[tokio::test]
async fn loops_that_print() -> io::Result<()> {
    like_bash(&[
        "for i in {30..1}; do x=$x$i; done; echo $x; for i in $x a b c d e f; do y=$y$i; done; echo $y",
        r#"for i in {1..50}; do echo "$i" a  b $i; done"#,
        r#"for i in {1..50}; do printf "%s-%d\n" "x $i" $i; done; echo $_"#,
        "for i in {1..50}; do echo $i; done >o; cat o; wc -c <o",
        r#"for i in {1..50}; do echo "a\nb$i"; done"#,
        "for i in {1..50}; do x=-n; echo $x $i; done",
        "for i in {1..50}; do echo $u $i; done",
        r#"for i in {1..50}; do echo; echo ""; echo "" $i; done"#,
        r#"for i in {1..50}; do printf %s "$i"; printf "\t%%x\\\n"; done"#,
        r#"for i in {1..50}; do printf "%s %s\n" $i; done"#,
        r#"for i in {1..30}; do printf "%05d|%-5s|%5s|%x|%X|%o|%i|%u|%3d|%-3d|\n" $i a$i $i $i $((i*1000)) $i $i $i $i $i; done"#,
        r#"for i in {-15..15}; do printf "%05d|%5d|%-5d|%d\n" $i $i $i $i; done"#,
        r#"for i in {-9..30}; do printf "%x %o %u %08X\n" $i $i $i $((i*i*i*i*i)); done"#,
        r#"for i in {1..30}; do printf "%5s|%-5s|%05d\n" é$i é$i 0$((i%8)); done"#,
        r#"for i in {1..30}; do printf "%s %05d\n" $i; done; printf "%s %05d %x\n" a 5 255 b 6 256"#,
        "for i in {1..30}; do echo a$i; echo b >&2; done 2>&1",
        "x=$(for i in {1..50}; do echo $i; done); echo $x",
        r#"for i in 1 2 3 4 5 6 7 8; do for l in {1..3000}; do echo "$i $l"; done; done | cksum"#,
        r#"touch ab; x='a*'; for i in {1..30}; do echo $x "$x"; done | tail -1"#,
    ])
    .await
}

/// Each piece of a format was a write of its own, which took ten times as long and let the
/// lines of parallel jobs mix.
#[tokio::test]
async fn a_format_is_written_at_once() -> io::Result<()> {
    let home = TempDir::new()?;
    // Every write is a message of its own there.
    let (messages, output) = UnixDatagram::pair()?;
    messages.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut command = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), home.path());
    command.args(["-c", r#"printf "%s|%05d|%x\n" a 7 255 b 8 16 >&2"#]);
    command.stderr(OwnedFd::from(output));
    assert!(finish(command.spawn()?, 20).await?.status.success());
    let mut message = [0; 100];
    let length = messages.recv(&mut message)?;
    assert_eq!(&message[..length], b"a|00007|ff\nb|00008|10\n");
    Ok(())
}

#[tokio::test]
async fn loops_that_call_functions() -> io::Result<()> {
    like_bash(&[
        "f() { x=$1; }; for i in {1..40}; do f a$i; done; echo $x",
        "f() { local s=$1; s=$((s+1)); r=$s; }; s=q; for i in {1..40}; do f $i; done; echo $s $r",
        "f() { local a=1 b=$x; r=$a$b; }; x=7; b=o; for i in {1..40}; do f; x=$i; done; echo $r $b $a.",
        r#"f() { local a; [ -z "$a" ] && a=$1; r=$r$a; }; for i in {1..40}; do f $i; done; echo $r[$a]"#,
        "f() { [ $1 = 9 ] && return 3; return; }; for i in {1..40}; do f $i || y=$i.$?; done; echo $y",
        "f() { for j in 1 2 3; do [ $j = 2 ] && return 4; done; }; for i in {1..40}; do f; y=$y$?; done; echo $y",
        "f() { return $1; }; for i in {1..40}; do f $((i*10)) || y=$?; done; echo $y",
        "f() { g $1 b; }; g() { r=$2$1$#; }; for i in {1..40}; do f $i; done; echo $r",
        "f() { local v=$1; g; }; g() { v=${v}x; r=$v; }; for i in {1..40}; do v=k; f $i; done; echo $r $v",
        "f() { v=1; local v=2; v=3; }; for i in {1..40}; do v=0; f; r=$r$v; done; echo $r",
        "f() { [ $1 -gt 0 ] && f $(($1-1)); n=$((n+1)); }; for i in {1..40}; do f 3; done; echo $n",
        r#"f() { echo "$1|$2|$#"; }; for i in {1..40}; do f "a b" $i; f; done | tail -n 3"#,
        r#"f() { for a in "$@"; do n=$n$a; done; }; for i in {1..40}; do f $i "x y"; done; echo "$n""#,
        r#"f() { for a; do n=$n$a; done; }; for i in {1..40}; do f 1 $i; done; echo "$n""#,
        "set -e; f() { false; n=1; }; for i in {1..40}; do f || y=$i; [ $i = 30 ] && f; done; echo $y; for i in {1..40}; do f; done; echo no",
        "set -e; f() { [ $1 != 25 ]; echo $1; }; for i in {1..40}; do f $i; done",
        "f() { [ $1 != 25 ]; echo $1; }; for i in {1..40}; do f $i; done | tail -1",
        "f() { local i=5; while [ $i -gt 0 ]; do i=$((i-1)); done; }; for i in {1..40}; do f; n=$i; done; echo $n",
        "f() { g() { x=2; }; }; g() { x=1; }; for i in {1..40}; do g; [ $i = 20 ] && f; y=$y$x; done; echo $y",
        r#"f() { x=1; }; for i in {1..40}; do f; y=$y$x; [ $i = 20 ] && eval "f() { x=2; }"; done; echo $y"#,
        "f() { exit $1; }; for i in {1..40}; do n=$i; [ $i = 30 ] && f 7; done; echo no",
        "f() { shift; x=$1; }; for i in {1..40}; do f a $i; done; echo $x",
        "f() { x=$1; } >/dev/null; for i in {1..40}; do f $i; done; echo $x",
        "readonly q=1; f() { local q=2; x=$q; }; for i in {1..40}; do f 2>/dev/null; done; echo $x$q",
        "f() { local -i n=3; n=n+$1; r=$n; }; for i in {1..40}; do f $i; done; echo $r",
        "f() { local n; n=${n}1; r=$n; }; declare -i n=5; for i in {1..40}; do f; done; echo $r $n",
        "f() ( x=$1; echo $x ); x=0; for i in {1..40}; do f $i; done | tail -1; echo $x",
        "f() { x=$FUNCNAME$1; }; for i in {1..40}; do f $i; done; echo $x",
        r#"set -- a "b c"; for i in {1..40}; do for w in "$@"; do n=$n$w; done; [ $i = 20 ] && set -- z; done; echo "$n""#,
        "set -- a 5; for i in {1..40}; do x=$2$((i+$2))$#; [ $i = 30 ] && shift; done; echo $x$#",
        "f() { local x=$1; }; x=k; for i in {1..40}; do f $i; done; echo $x",
        "f() { echo $1 >&2; }; for i in {1..40}; do f $i; done 2>&1 | tail -1",
        r#"f() { local IFS=,; x="a,b"; for w in $x; do r=$r$w.; done; }; for i in {1..40}; do f; done; echo $r"#,
        "set -u; f() { x=$1; }; for i in {1..40}; do [ $i = 30 ] && f; f $i; done 2>/dev/null; echo no",
        r#"f() { x=${1}y${2%z}; }; for i in {1..40}; do f $i "a z"; done; echo "$x""#,
        "f() { local a=9; r=${a[0]}; }; a=(1 2); for i in {1..40}; do f; r=$r${a[1]}; done; echo $r",
        "for i in {1..40}; do [ $i = 20 ] && x() { :; } ; [ $i = 25 ] && declare -i n; n=$n+1; done; echo $n",
        "for i in {1..40}; do [ $i = 20 ] && true() { return 1; }; true && n=$i; done; echo $n",
    ])
    .await
}

#[tokio::test]
async fn loops_with_arrays_and_parts_of_texts() -> io::Result<()> {
    like_bash(&[
        "a=(x y z); for i in {1..40}; do n=$n${a[1]}${a[$((i%3))]}; done; echo $n",
        "a=(); for i in {1..40}; do a[i]=$i; a[$i+100]=x; done; echo ${#a[@]} ${a[*]}",
        r#"a=(1 2); for i in {1..40}; do a+=($i "b c"); done; echo ${#a[@]} "${a[@]: -2}""#,
        "a=(5 6 7); for i in {1..40}; do ((a[i%3]+=i)); ((a[1]++)); s=$((s + ${a[0]} - ${a[i%3]})); done; echo ${a[*]} $s",
        r#"a=(one "two  three" "*"); for i in {1..40}; do for w in "${a[@]}"; do n=$n$w; done; done; echo "$n""#,
        r#"a=(one two three); for i in {1..40}; do for w in ${a[@]}; do n=$n$w; done; done; echo "$n""#,
        r#"a=(one "two  three"); for i in {1..40}; do for w in ${a[@]}; do n=$n$w.; done; done; echo "$n""#,
        r#"a=(1 2 3); for i in {1..40}; do a=("${a[@]}" $i); done; echo ${#a[@]} ${a[*]}"#,
        "a=(1); for i in {1..40}; do a=(); a+=(x$i); done; echo ${#a[@]} ${a[*]}",
        r#"a=(1 2 3); for i in {1..40}; do x="[${a[9]}]"; done; echo "$x""#,
        "set -u; a=(1 2 3); for i in {1..40}; do x=${a[0]}; [ $i = 30 ] && x=${a[9]}; done 2>/dev/null; echo no",
        r#"a=(1 2 3); for i in {1..40}; do echo ${a[@]} "${a[$i%3]}" ${#a[@]}; done | tail -2"#,
        "a=(3 1); readonly a; for i in {1..40}; do x=$((a[0]+i)); done; echo $x",
        "a=(1 2); for i in {1..40}; do a[1/0]=$i; done 2>/dev/null; echo ${a[*]} $i",
        r#"a=(1 2); for i in {1..40}; do a[$i]=$i; [ $i = 30 ] && unset "a[3]"; done; echo ${#a[@]}"#,
        r#"a="$(seq 1 9)"; for i in {1..40}; do x=${a[0]}; done; echo $x"#,
        "a=(0); for i in {1..40}; do a[0]=$((a[0]+i)); done; echo $a",
        "a=(1 2 3); for i in {1..40}; do a[1]=$a$i; done; echo ${a[*]}",
        "a=(1 2 3); for i in {1..40}; do echo ${a[0]}; a[0]=$i; done | tail -1; echo ${a[*]}",
        "a=(b a); for i in {1..40}; do x=${a[x]}${a[y]}; y=$((i%2)); done; echo $x",
        r#"a=("1+1" 2); for i in {1..40}; do x=$((a[0]*2)); done; echo $x"#,
        r#"s="hello world"; for i in {1..40}; do c="$c${s:$((i%11)):1}"; done; echo "$c""#,
        "s=hello; for i in {1..40}; do c=$c${s:i%7:2}${s:1}${s: -2:1}; done; echo $c",
        "s=12345; for i in {1..40}; do c=$c${s:1:3}${s: -9}; done; echo $c",
        r#"s="a b"; for i in {1..40}; do echo ${s:0:3} "${s:1}"; done | tail -1"#,
        "v=ababa; for i in {1..40}; do x=${v//a/x}.${v/b/}.${v/ba}.${v//ab}.${v//q/z}.${v/a/b/c}; done; echo $x",
        "v=aaaaa; for i in {1..40}; do x=${v//aa/b}.${v/aa/b}; n=$n${i//1/0}${i/3/}; done; echo $x $n",
        r#"v='a  b*'; for i in {1..40}; do x=${v//a/c}; echo ${v//a/x} "${v//b/y}$x"; done | uniq -c"#,
        "x=a; for i in {1..12}; do x=${x//a/ab}a; y=$y${y//b/c}b; done; echo $x $y | cksum",
        r#"f() { local z=${1//a/b}; r="$r${2/1/-}$z"; }; for i in {1..40}; do f banana $i; done; echo "$r""#,
        r#"v=ababa; set -- a/b; echo "${v//a/x}-$v" ${v/b/c/d} "${1/a/b}${v//ab}"; x=${v//a/x}; y="${1//b}$x"; echo $x $y"#,
        "for i in {3..1} a{b,,c}d {a..c}{1,2} -{1..2} x{y,z}/{0..1}.txt {a,} {,}; do n=$n[$i]; done; echo $n",
    ])
    .await
}

/// Some rounds start programs or change what the others rely on.
#[tokio::test]
async fn loops_with_rounds_for_the_interpreter() -> io::Result<()> {
    like_bash(&[
        "b=(7 8); a=(1 2); x=a; n=0; s=0; while [ \"$x\" != z ] && [ $n -lt 9 ]; do t=${b[1]}; s=$((s + $x[1])); n=$((n+1)); done; echo $s",
        "a=(1 2); set -- a; for i in {1..9}; do x=5; s=$((s + ${x}+$i)); y=$((${a[0]}[1])); done; echo $s $y",
        "read() { echo \"<$IFS>\"; }; for i in 1 2 3 4 5 6 7 8; do IFS=, read a; done",
        "set -e; for i in {1..9}; do [ $i = 1 ] && x=$i; done; echo $x yes; for i in {1..9}; do if [ $i -gt 0 ]; then { false && :; }; fi; done; echo yes; for i in {1..9}; do { false; }; done; echo no",
        "for i in {1..9}; do ((7 ? 1 : $n)) || a=$a$?; ((1 || $n)) || b=$b$?; ((0 && $n)) || c=$c$?; e=; ((i > 0 ? 3 : 1 $e)) && d=$d$i; done; echo $a $b $c $d",
        "a=(1 ''); for i in {1..9}; do ((1 || ${a[1]})) || b=$b$?; ((1 || $e+1)) && c=$c$i; ((5 + $e)) || d=$d$?; x=$(($e)); y=$((7$e)); done; echo $b $c $d $x $y",
        "trap 'n=$((n+1))' ERR; for i in {1..9}; do { [ $i = 3 ]; }; done; echo $n",
        "for i in {1..40}; do n=$((n+i)); m+=1; k=$k$q$i; done; echo $n $m $k",
        "set -u; for i in {1..40}; do x=1; [ $i = 30 ] && x=$q; done 2>/dev/null; echo no",
        r#"for i in {1..40}; do x="$q"; [ -z "$q" ] && y=$i; [ "$q" ] || z=$i; for w in $q; do z=no; done; done; echo "[$x]$y$z""#,
        "for i in {1..40}; do n=$((n+1)); [ $((i%15)) = 0 ] && x=$x$(echo $i); done; echo $n $x",
        r#"for i in {1..40}; do [ $i = 20 ] && IFS=,; x=a,b; for w in $x; do n=$n.$w; done; done; echo "$n""#,
        r#"for i in {1..40}; do [ $i = 20 ] && set -f; x="*"; n=$n$x; done; echo "$n" $-"#,
        "for i in {1..40}; do if [ $i = 30 ]; then exit 4; fi; echo $i; done | tail -1; echo ${PIPESTATUS[0]}",
        "for i in {1..40}; do [ $i = 25 ] && { echo hi; echo err >&2; }; [ $i = 25 ] || echo $i; done 2>&1 | sed -n 23,27p",
        "for i in {1..40}; do [ $i = 20 ] && set -e; [ $i = 30 ] && false; x=$i; done; echo no",
        "for i in {1..40}; do [ $i = 20 ] && readonly n; n=$i; done 2>/dev/null; echo $n",
        "for i in {1..40}; do [ $i = 20 ] && unset n; n=$n$i; done; echo $n",
        "for i in {1..40}; do case $i in 2?) x=$x$i;; *5) y=$y$(printf %s $i);; esac; done; echo $x $y",
    ])
    .await
}

/// They leave the rest of the file to what comes next.
#[tokio::test]
async fn loops_that_read() -> io::Result<()> {
    const LINES: &str = r#"seq 1 60 | sed 's/.*/& b c,&/' >f
printf '  lead  and trail  \nback\\slash \\\nnext\n\ta\t b\t\n,,x,,\na,b,\n\n*\n' >>f
seq 1 40 | sed 's/^/z/' >>f; printf 'no end' >>f; "#;
    let scripts = [
        r#"while read -r a b; do echo "$b|$a"; done <f"#,
        r#"while read a b; do echo "$b|$a"; done <f; echo "$? $a""#,
        r#"while IFS= read -r l; do n=$((n+1)); [ $n = 30 ] && break; done <f; echo "$n $l"; head -2 <f"#,
        r#"{ while IFS= read -r l; do n=$((n+1)); [ $n = 30 ] && break; done; echo "$n $l"; cat; } <f"#,
        "{ for i in {1..40}; do read -r l; s=$s${#l}; done; cat; echo $s; } <f",
        r#"while IFS=, read -r a b c; do echo "[$a][$b][$c]"; done <f"#,
        r#"{ while IFS= read -r l; do [ "$l" = z8 ] && break; printf '[%s]\n' "$l"; done; printf 'last=[%s]\n' "$l"; cat; } <f"#,
        r#"while IFS= read -r l; do l+=x; printf '%s\n' "$l"; done <f; printf 'partial=%s\n' "$l""#,
        r#"while IFS=" ," read -r a b c; do echo "[$a][$b][$c]"; done <f"#,
        r#"while read; do echo "[$REPLY]"; done <f"#,
        "while read -r l; do echo $l; done <f",
        r#"while read -r l; do echo "$l"; done <f | head -3; echo ${PIPESTATUS[*]}"#,
        r#"cat f>g; while read -r l; do n=$((n+1)); [ $n -gt 90 ] && break; echo "$l"; done <g >>g; wc -l <g"#,
        r#"while read -r l; do echo "$l" >&2; done <f 2>&1"#,
        r#"while read -r l; do case $l in *7*) echo "7: $l";; esac; done <f; tail -1 f"#,
        r#"set -e; while read -r l; do [ "$l" != "7 b c,7" ]; echo $l; done <f; echo end"#,
        "exec 3<f; while read -r l <&3; do n=$((n+1)); done; echo $n",
        "while read -r l; do n=$((n+1)); done < <(cat f); echo $n $l",
        "cat f | while read -r l; do n=$((n+1)); echo $n $l; done",
        r#"while read -r a a b; do echo "$a,$b"; done <f"#,
        "i=0; while [ $i -lt 40 ] && read -r l; do i=$((i+1)); done <f; echo $i $l",
    ]
    .map(|script| format!("{LINES}{script}"));
    like_bash(&scripts.each_ref().map(String::as_str)).await
}

#[tokio::test]
async fn loops_run_no_text_of_a_variable() -> io::Result<()> {
    like_bash(&[
        r#"x='a[$(touch pwned)]'; for i in {1..30}; do y=$((i+1)); [ "$x" -eq 1 ] && z=1; done 2>/dev/null; ls pwned; echo $y"#,
        r#"x='$(touch pwned)'; for i in {1..30}; do y="$x"$i; echo "$y" $x; done | tail -1; ls pwned"#,
    ])
    .await
}

#[tokio::test]
async fn a_loop_that_cannot_write_says_so() -> io::Result<()> {
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    fs::write(home.path().join("in"), "")?;
    // What it computes counts also then.
    let script = "for i in {1..50}; do echo $i; n=$((n+1)); done 1<in; echo $n $?";
    let output = finish(shell(&own, home.path()).args(["-c", script]).spawn()?, 20).await?;
    assert_eq!(String::from_utf8_lossy(&output.stdout), "50 0\n");
    assert_eq!(output.stderr.split(|b| *b == b'\n').count(), 51);
    Ok(())
}

#[tokio::test]
async fn a_loop_ends_when_nobody_reads() -> io::Result<()> {
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let script = "i=0; while :; do i=$((i+1)); echo $i; done | head -n 2; echo ${PIPESTATUS[*]}";
    let output = finish(shell(&own, home.path()).args(["-c", script]).spawn()?, 20).await?;
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1\n2\n141 0\n");
    Ok(())
}

/// Both counters should run in whole rounds. Compare in the same build, as in jobs.rs.
#[tokio::test]
async fn declared_integer_addition_keeps_up_with_arithmetic() -> io::Result<()> {
    use std::time::{Duration, Instant};
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let mut best = [Duration::MAX; 2];
    for _ in 0..3 {
        for (time, (init, step)) in best
            .iter_mut()
            .zip([("n=0", "((++n))"), ("declare -i n=0", "n+=1")])
        {
            let code = format!("{init}; while ((n<80000)); do {step}; done; echo $n");
            let mut cmd = shell(&own, home.path());
            let start = Instant::now();
            let output = finish(cmd.args(["-c", &code]).spawn()?, 20).await?;
            *time = start.elapsed().min(*time);
            assert!(output.status.success());
            assert_eq!(output.stdout, b"80000\n");
            assert!(output.stderr.is_empty());
        }
    }
    assert!(best[1] < best[0] * 4, "arithmetic and declare -i: {best:?}");
    Ok(())
}

/// The numbers of a range went through every step of an expansion, and the interpreter ran each
/// round with such a replacement: twelve times slower. `mapfile` read single bytes.
#[tokio::test]
async fn ranges_replacements_and_lines_keep_up() -> io::Result<()> {
    use std::time::{Duration, Instant};
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let mut best = [Duration::MAX; 4];
    for _ in 0..3 {
        for (time, code) in best.iter_mut().zip([
            "for ((i=1;i<=200000;i++)); do x=$v; done",
            "for i in {1..200000}; do x=$v; done",
            "for ((i=1;i<=200000;i++)); do x=${v//b/a}; done",
            "printf '%s\n' {1..200000} >f; mapfile -t a <f; i=${#a[@]}",
        ]) {
            let mut cmd = shell(&own, home.path());
            let code = format!("v=abab; {code}; echo $i");
            let start = Instant::now();
            let output = finish(cmd.args(["-c", &code]).spawn()?, 20).await?;
            *time = start.elapsed().min(*time);
            assert!(output.stdout.starts_with(b"20000"));
        }
    }
    println!("{best:?}");
    let most = best[0] * 4;
    assert!(best.iter().all(|time| *time < most), "{best:?}");
    Ok(())
}

/// A set in a pattern or a width in a format left every round to the interpreter, which took
/// many times as long.
#[tokio::test]
async fn sets_and_widths_keep_up() -> io::Result<()> {
    use std::time::Instant;
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    for codes in [
        [
            "case $i in 3*|4*) n=$i;; esac",
            "case $i in [34]*) n=$i;; esac",
        ],
        ["[[ $i == 3* ]] && n=$i", "[[ $i == [3]* ]] && n=$i"],
        [r#"printf "%s %d\n" a $i"#, r#"printf "%-2s%05d\n" a $i"#],
    ] {
        let mut best = [Duration::MAX; 2];
        for _ in 0..3 {
            for (time, code) in best.iter_mut().zip(codes) {
                let code = format!("for i in {{1..20000}}; do {code}; done >f; echo $i");
                let mut cmd = shell(&own, home.path());
                let start = Instant::now();
                let output = finish(cmd.args(["-c", &code]).spawn()?, 20).await?;
                *time = start.elapsed().min(*time);
                assert_eq!(output.stdout, b"20000\n");
            }
        }
        assert!(best[1] < best[0] * 4, "{codes:?} {best:?}");
    }
    Ok(())
}

/// Capturing a plain parameter should cost about as much as capturing a literal.
#[tokio::test]
async fn echo_parameter_does_not_clone_a_shell_per_round() -> io::Result<()> {
    use std::time::{Duration, Instant};
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let mut best = [Duration::MAX; 2];
    for _ in 0..3 {
        for (time, word) in best.iter_mut().zip(["1499", "$i"]) {
            let code = format!(
                "i=0; while [ $i -lt 1500 ]; do x=$(echo {word}); i=$((i+1)); done; echo $x"
            );
            let mut cmd = shell(&own, home.path());
            let start = Instant::now();
            let output = finish(cmd.args(["-c", &code]).spawn()?, 20).await?;
            *time = start.elapsed().min(*time);
            assert!(output.status.success());
            assert_eq!(output.stdout, b"1499\n");
            assert!(output.stderr.is_empty());
        }
    }
    assert!(best[1] < best[0] * 3, "literal and parameter: {best:?}");
    Ok(())
}

/// Round by round this takes half a minute in a build for tests.
#[tokio::test]
async fn a_million_rounds_take_no_time() -> io::Result<()> {
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let script = "i=0; until test $i -ge 1000000; do i=$((i + 1)); if [ $i = 7 ]; then a=$i; fi; \
        done; echo $i $a";
    let run = finish(shell(&own, home.path()).args(["-c", script]).spawn()?, 15);
    let output = run.await?;
    assert_eq!(String::from_utf8_lossy(&output.stdout), "1000000 7\n");
    Ok(())
}

/// Each `*` tried all places again, which took seconds for 100 letters.
#[tokio::test]
async fn patterns_that_almost_match_take_no_time() -> io::Result<()> {
    let home = TempDir::new()?;
    let mut command = shell(&jbash(env!("CARGO_BIN_EXE_jbash")), home.path());
    let code = "x=; for i in {1..500}; do x=a$x; done
        for i in {1..20}; do [[ $x == *a*a*a*a*a*a*a*a*b ]] && echo no; [[ $x == *a*a?a* ]] && n=$i; done
        echo $n";
    let output = finish(command.args(["-c", code]).spawn()?, 10).await?;
    assert_eq!(String::from_utf8_lossy(&output.stdout), "20\n");
    Ok(())
}

/// Each kept what its search had built. With 64 of them that was 162 MB.
#[tokio::test]
async fn patterns_on_a_long_text_take_little_memory() -> io::Result<()> {
    let home = TempDir::new()?;
    // Where nothing repeats, a search builds the most.
    let mut seed = 1_u32;
    let letters = std::iter::repeat_with(|| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        b'a' + (seed >> 16) as u8 % 26
    });
    let letters: Vec<_> = letters.take(60_000).collect();
    // In the second case they take turns, which left holes in the memory.
    // Translated from Intel by Rosetta the first takes 77 MB instead of 25.
    let intel = if cfg!(target_arch = "x86_64") { 2 } else { 1 };
    for (length, rounds, most) in [(60_000, 1, 64 * intel), (6_000, 10, 32 * intel)] {
        fs::write(home.path().join("text"), &letters[..length])?;
        let code = format!(
            "t=$(<text); for r in {{1..{rounds}}}; do for i in {{1..32}}; do \
            [[ $t =~ ([a-z]+)[a-f]{{2,9}}(x|y|$i)*[^0-9]{{1,40}}q ]] && n=$i; done; done; echo $n"
        );
        let mut command = shell("/usr/bin/time".as_ref(), home.path());
        let own = jbash(env!("CARGO_BIN_EXE_jbash"));
        command.arg("-l").arg(own).args(["-c", &code]);
        let output = finish(command.spawn()?, 20).await?;
        assert_eq!(String::from_utf8_lossy(&output.stdout), "32\n");
        let stats = String::from_utf8_lossy(&output.stderr);
        let peak = stats
            .lines()
            .find_map(|s| s.strip_suffix("maximum resident set size"));
        let peak = peak.unwrap().trim().parse::<u64>().unwrap() >> 20;
        assert!(peak < most, "{peak} MB for {length} letters");
    }
    Ok(())
}

/// Each subshell with a file copied the whole shell, also for a single `echo`.
#[tokio::test]
async fn a_file_does_not_make_a_plain_subshell_slow() -> io::Result<()> {
    use std::time::{Duration, Instant};
    like_bash(&[
        "(echo a) >f; (echo b) >>f; (printf c) >>f 2>&1; (echo d) >|f.d; cat f f.d; (echo e) >&-; echo $?",
        "(echo a) >no/such 2>/dev/null; echo $?; (echo a) >f 2>no/such; echo $?; cat f; (echo a) &>g; cat g",
        "set -C; (echo a) >f; (echo b) >f; echo $?; cat f; set -e; (echo b) >f; echo no",
        "f() (echo a) >f; f; cat f; (echo b) 3>g >&3; cat g; for i in 1 2; do (echo c) >&2; done 2>&1",
    ])
    .await?;
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let mut best = [Duration::MAX; 2];
    for _ in 0..5 {
        for (time, file) in best.iter_mut().zip(["", ">&2"]) {
            let code = format!("for i in {{1..20000}}; do (echo a) {file}; done >/dev/null 2>&1");
            let mut cmd = shell(&own, home.path());
            let start = Instant::now();
            let output = finish(cmd.args(["-c", &code]).spawn()?, 20).await?;
            *time = start.elapsed().min(*time);
            assert!(output.status.success());
        }
    }
    println!("{best:?}");
    assert!(
        best[1] * 2 < best[0] * 3,
        "without and with a file: {best:?}"
    );
    Ok(())
}

/// A loop that is the only reader of a pipe took it byte by byte, which was forty times slower.
#[tokio::test]
async fn a_loop_reads_a_pipe_as_fast_as_a_file() -> io::Result<()> {
    use std::time::{Duration, Instant};
    let home = TempDir::new()?;
    let own = jbash(env!("CARGO_BIN_EXE_jbash"));
    let row = "one row of a log with some more words in it, to have a usual length\n";
    fs::write(home.path().join("log"), row.repeat(20_000))?;
    let mut best = [Duration::MAX; 3];
    for _ in 0..3 {
        for (time, code) in best.iter_mut().zip([
            "while read -r a b; do n=$((n+1)); [ $n = 20000 ] && echo $n; done <log",
            "/bin/cat log | while read -r a b; do n=$((n+1)); [ $n = 20000 ] && echo $n; done",
            "while read -r a b; do n=$((n+1)); [ $n = 20000 ] && echo $n; done < <(/bin/cat log)",
        ]) {
            let mut cmd = shell(&own, home.path());
            let start = Instant::now();
            let output = finish(cmd.args(["-c", code]).spawn()?, 20).await?;
            *time = start.elapsed().min(*time);
            assert_eq!(output.stdout, b"20000\n");
        }
    }
    println!("{best:?}");
    let most = best[0] * 6;
    assert!(best.iter().all(|time| *time < most), "{best:?}");
    Ok(())
}

/// What such a loop has read ahead comes in order, and nobody else misses it.
#[tokio::test]
async fn a_loop_that_reads_a_pipe_ahead_loses_nothing() -> io::Result<()> {
    like_bash(&[
        "seq 1 30000 | while read -r l; do n=$((n+1)); [ $((n % 9000)) = 0 ] && echo \"$l $n\"; done; echo ${PIPESTATUS[*]}",
        "while IFS= read -r a || [ -n \"$a\" ]; do n=$((n+1)); z=$a; done < <(seq 1 30000; printf last); echo $n $z",
        "seq 1 3000 | while read x; do read y; read z; echo $x$y$z; done",
        "seq 1 3000 | while read x; do while read y; do t=$((t+y)); done; echo $x $t; done",
        "g() { s=$((s+$1)); [ $s = 12502500 ] && echo $s; }; seq 1 5000 | while read x; do g $x; done",
        "seq 1 3000 | while read x; do case $x in *7) read y; echo $y;; 9*) continue;; esac; done",
        "printf 'a b\\\\\\nc\\nd\\\\ e f\\n\\n\\303\\251 x\\ng' | while read x y; do echo \"<$x|$y>\"; done",
        "head -c 300000 /dev/zero | tr '\\0' x | while read l || [ -n \"$l\" ]; do echo ${#l}; done",
        // Others need what follows, or the program sees that nobody reads on.
        "seq 1 30000 | while read x; do [ $x = 5 ] && break; done; echo ${PIPESTATUS[*]}",
        "seq 1 30000 | while read x && [ $x != 5 ]; do :; done; echo ${PIPESTATUS[*]}",
        "set -e; seq 1 30000 | while read x; do [ $x != 25 ]; done || echo ${PIPESTATUS[*]}",
        "seq 1 30000 | while read x; do [ $x = 5 ] && { cat | wc -l; }; done",
        "h() { cat; }; seq 1 30 | while read x; do [ $x = 5 ] && h; done",
        "seq 1 300 | while read x; do read y <<<\"q$x\"; echo \"$x $y\"; done",
        "echo q >f; seq 1 300 | while read x; do while read y; do echo $x $y; done <f; done",
        "for i in 1 2 3; do while read x; do [ $x = 2 ] && continue 2; echo $i $x; done < <(seq 1 4); done",
        "while read x; do echo $x; done < <(seq 1 3) </dev/null; seq 1 3 | while read x; do echo $x; done <<<hey",
        "trap 'echo bye' EXIT; while read x; do s=$x; done < <(seq 1 3000); echo $s",
        // A row comes out before the program sends the next one.
        "{ seq 1 100; until grep -qx 100 f; do sleep .01; done; echo b; until grep -qx b f; do sleep .01; done; } 2>/dev/null | while read x; do echo $x; done >f; tail -2 f",
    ])
    .await
}

#[tokio::test]
async fn long_case_keeps_first_match_and_fallback() -> io::Result<()> {
    let mut scripts = Vec::new();
    for pattern in ["lib#/*", "*.lib#", "lib#", "lib#/*.[ch]"] {
        let mut arms = String::new();
        for i in 0..48 {
            let rule = pattern.replace('#', &i.to_string());
            arms.push_str(&format!("{rule}|{rule}) echo {i};; "));
        }
        let duplicate = pattern.replace('#', "19");
        scripts.push(format!(
            r#"for n in {{1..12}}; do for file in "" lib lib19 lib19/x.c a.lib19 lib4/b.h éééé other; do case "$file" in {arms} {duplicate}) echo duplicate;; ?) echo short;; *) echo fallback;; esac; done; done"#
        ));
    }
    like_bash(&scripts.iter().map(String::as_str).collect::<Vec<_>>()).await
}
