"""Darwin shell benchmark. All inputs are fixed and run in an isolated directory."""
import argparse
from base64 import b64encode
import csv
import math
import os
from pathlib import Path
import random
import socket
from statistics import median
import struct
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / 'target'
SHELLS = {
    'jbash': Path(os.getenv('JBASH', TARGET / 'release/jbash')).resolve(),
    'mac-bash': Path('/bin/bash'),
    'gnu-bash': TARGET / 'oracle/bash53',
    'zsh': Path('/bin/zsh'),
    'dash': Path('/bin/dash'),
    'ksh': Path('/bin/ksh'),
}
CASES = {
    'fresh-home': ['-c', ':'],
    'warm': ['-c', ':'],
    'warm-print': ['-c', 'printf ready'],
    'builtins': ['-c', 'i=0; while [ "$i" -lt 100 ]; do :; i=$((i+1)); done; echo "$i"'],
    'parse': ['-n', 'large.sh'],
    'expand': ['-c', 'v=alpha/beta; ' + 'printf "%s:%s " "${v#*/}" "${v%/*}"; ' * 48],
    'literals': ['-c', 'printf "%s" ' + ('src/agent/session/example/repository/subfolder/file.rs ' * 128)],
    'pipeline': ['-c', "printf 'b\\na\\n' | /usr/bin/sort | /usr/bin/tr a-z A-Z"],
    'external': ['-c', '/usr/bin/true && ' * 4 + '/bin/echo ok'],
    'large': ['large.sh'],
    'agent': ['-c', """test -f src/main.rs && grep -n 'fn ' src/main.rs | head -n 3 &&
        sed -n '1,8p' src/main.rs && find src -name '*.rs' | sort && wc -l src/main.rs"""],
}
STANDARD = list(CASES)
# A single builtin with an argument list, and the same operation in a loop.
for n in (128, 4096, 8192):
    CASES[f'print-{n}'] = ['-c', r"""printf '%s\n' "$@" """, 'test',
                           *(f'src/mod_{i:04d}/test.rs' for i in range(n))]
CASES['print-loop'] = ['-c', r"""for p in "$@"; do printf '%s\n' "$p"; done""", 'test',
                       *(f'src/mod_{i:04d}/test.rs' for i in range(1024))]
for n in (128, 2048):
    paths = [f'module_{i:04d}' for i in range(n)]
    CASES[f'paths-{n}'] = ['-c', 'root="src/app"; ext=rs; for p in "$@"; do echo "$root/$p.$ext"; done', 'test', *paths]
for n in (128, 2048, 8192):
    CASES[f'pairs-{n}'] = ['-c', r"""printf '%s:%s\n' "$@" """, 'test',
                           *(f'item_{i:04d}' for i in range(n))]
PATH_LISTS = {'names-small': 32, 'names': 512, 'names-large': 1024}
for name in PATH_LISTS:
    CASES[name] = ['-c', r'''lines=$(/bin/cat "$1") || exit 1
nl='
'
rest=$lines$nl
while [ -n "$rest" ]; do
    entry=${rest%%"$nl"*}
    rest=${rest#*"$nl"}
    printf '%s\n' "${entry##*/}"
done''', 'test', name]
LOGS = {'log-small': 128, 'log-medium': 1024, 'log': 4096, 'log-large': 32768}
for name, lines in LOGS.items():
    # Query 64 test names present in the log and 64 absent, in order.
    terms = [f'test_package_{i:04d}' for i in range(0, lines * 2, lines // 64)]
    CASES[name] = ['-c', r'''log=$(/bin/cat "$1") || exit 1
shift
for term in "$@"; do
    case "$log" in *"$term"*) printf '%s\n' "$term";; esac
done''', 'test', name, *terms]
for n in (128, 2048, 8192):
    files = [f"src/module_{i:04d}.{('rs', 'py', 'txt')[i%3]}" for i in range(n)]
    CASES[f'case-{n}'] = ['-c', 'for f in "$@"; do case "$f" in src/*.rs|src/*.py) printf "%s\\n" "$f";; esac; done', 'test', *files]
CASES['file-tests'] = ['-c', 'for f in "$@"; do if [ -f "$f" ]; then echo "$f"; fi; done', 'test',
                       *(['src/main.rs','src/absent','src','large.sh']*256)]
URIS = {'uri-small': 3, 'uri': 192}
MANIFESTS = {'manifest-small': 64, 'manifest': 320, 'manifest-large': 32768}
for name in URIS:
    CASES[name] = ['-c', r'''uri=$(<"$1"); printf '%s\n' "${uri##*,}"''', 'test', name]
for name in MANIFESTS:
    CASES[name] = ['-c', r'''paths=$(<"$1"); printf '%s\n' "${paths//src/lib}"''', 'test', name]
CASES['read-large'] = ['-c', r'''data=$(<report); printf '%s\n' "$data"''']
# Assemble a report in a single bucket. Use one copy of the input block in argv.
APPENDS = {}
for kind, decl, index in [('indexed', 'a=()', '1'), ('assoc', 'declare -A a', 'unit')]:
    for n in (128, 1024, 4096, 8192):
        name = f'append-{kind}-{n}'
        APPENDS[name] = n
        CASES[name] = ['-c', decl + '; p=$1; shift; for x in "$@"; do a[' + index +
                       ']+="$p"; done; printf "%s" "${a[' + index + ']}"',
                       'test', 'x' * 1024, *(['1'] * n)]
CASES['first-launch'] = ['-c', ':']
CASES['long-words'] = ['-c', 'for x in ' + 'x '*256 + '; do : ' + ('a'*4096+' ')*4 + '; done']
RECORD = struct.Struct('!QQddQi')


def worker(channel, tasks, env):
    null = os.open('/dev/null', os.O_RDWR)
    actions = [(os.POSIX_SPAWN_DUP2, null, fd) for fd in range(3)]
    while True:
        request = channel.recv(1)
        if not request:
            break
        path, argv, case = tasks[request[0]]
        child_env = env
        if case == 'fresh-home':
            child_env = dict(env, HOME=str(Path.cwd() / 'fresh'), ZDOTDIR=str(Path.cwd() / 'fresh'))
        start = time.monotonic_ns()
        pid = os.posix_spawn(path, argv, child_env, file_actions=actions)
        _, status, usage = os.wait4(pid, 0)
        end = time.monotonic_ns()
        channel.sendall(RECORD.pack(start, end, usage.ru_utime, usage.ru_stime,
                                    usage.ru_maxrss, status))


def batch(lanes, task):
    for channel in lanes:
        channel.sendall(bytes([task]))
    rows = [RECORD.unpack(c.recv(RECORD.size, socket.MSG_WAITALL)) for c in lanes]
    if any(row[-1] for row in rows):
        raise RuntimeError(f'task {task} failed: {rows}')
    return rows


def p95(values):
    return sorted(values)[math.ceil(len(values) * .95) - 1]


def report(writer, key, batches):
    shell, case, n = key
    samples = [row for group in batches for row in group]
    wall = [(r[1]-r[0])/1e6 for r in samples]
    cpu = [(r[2]+r[3])*1000 for r in samples]
    rss = [r[4]/1048576 for r in samples]
    rates = [n*1e9/(max(r[1] for r in group)-min(r[0] for r in group)) for group in batches]
    writer.writerow([shell, case, n, len(batches), len(samples),
                     *[round(num, 4) for metric in (wall, cpu, rss)
                       for num in (median(metric), p95(metric))],
                     round(max(rss), 4), round(median(rates), 2)])


def measure(args, home):
    env = dict(HOME=str(home), TMPDIR=str(home), PWD=str(home), PATH='/usr/bin:/bin',
               LC_ALL='C', TERM='dumb', ZDOTDIR=str(home))
    Path('large.sh').write_text('value=x\n' + 'value="${value}y"\n: "$value"\n' * 256 + 'echo "${#value}"\n')
    Path('src').mkdir()
    Path('src/main.rs').write_text('fn main() {}\nfn test() {}\n' * 32)
    tasks = []
    ids = {}
    expected = {}
    for case in args.cases:
        if case in APPENDS:
            expected[case] = b'x' * (1024 * APPENDS[case])
        elif case in PATH_LISTS:
            paths = [f'src/workspace/project{i:04d}/tests/model_test_{i:04d}.rs'
                     for i in range(PATH_LISTS[case])]
            Path(case).write_text(''.join(path + '\n' for path in paths))
            expected[case] = ''.join(Path(path).name + '\n' for path in paths).encode()
        elif case in LOGS:
            count = LOGS[case]
            Path(case).write_text(''.join(f'check test_package_{i:04d} ... ok\n'
                                          for i in range(count)))
            expected[case] = ''.join(f'test_package_{i:04d}\n'
                                     for i in range(0, count, count // 64)).encode()
        elif case in URIS:
            payload = b64encode(bytes(range(256)) * URIS[case])
            Path(case).write_bytes(b'data:application/octet-stream;base64,' + payload)
            expected[case] = payload + b'\n'
        elif case in MANIFESTS or case == 'read-large':
            lines = MANIFESTS.get(case, MANIFESTS['manifest-large'])
            data = b''.join(f'src/project{i:05d}/tests/model_test.rs: OK\r\n'.encode()
                            for i in range(lines))
            read = case == 'read-large'
            Path('report' if read else case).write_bytes(data)
            expected[case] = data if read else data.replace(b'src', b'lib')
    for name in args.shells:
        path = SHELLS[name]
        for case in args.cases:
            flags = (['-f'] if name == 'zsh' else []) + CASES[case]
            if case != 'first-launch':
                p = subprocess.run([path, *flags], env=env, capture_output=True, timeout=10)
                if p.returncode or p.stderr or p.stdout != expected.setdefault(case, p.stdout):
                    raise RuntimeError(f'{name}/{case} preflight failed: {p.returncode}, {p.stderr[:150]!r}, {p.stdout[:100]!r}')
            exe = path
            ids[name, case] = len(tasks)
            tasks.append((str(exe), [str(exe)] + flags, case))
    lanes, workers = [], []
    writer = csv.writer(sys.stdout, lineterminator='\n')
    writer.writerow('shell case sessions batches samples median_ms p95_ms median_cpu_ms p95_cpu_ms median_rss_mib p95_rss_mib peak_rss_mib sessions_per_sec'.split())
    sys.stdout.flush()
    rng = random.Random(42)
    try:
        for _ in range(max(args.sessions)):
            parent, child = socket.socketpair()
            pid = os.fork()
            if pid == 0:
                parent.close()
                for c in lanes:
                    c.close()
                try:
                    worker(child, tasks, env)
                except BaseException:
                    import traceback
                    traceback.print_exc()
                    os._exit(1)
                os._exit(0)
            child.close()
            parent.settimeout(30)
            workers.append(pid)
            lanes.append(parent)
        for n in args.sessions:
            for case in args.cases:
                cold_start = case == 'fresh-home'
                data = {name: [] for name in args.shells}
                if case == 'first-launch':
                    for name in data:
                        report(writer, (name, case, n), [batch(lanes[:n], ids[name, case])])
                    continue
                repeats = args.cold if cold_start else args.repeats
                for iteration in range(repeats + (0 if cold_start else 1)):
                    order = list(data)
                    rng.shuffle(order)
                    for name in order:
                        index = ids[name, case]
                        if cold_start:
                            Path('fresh').mkdir()
                        rows = batch(lanes[:n], index)
                        if cold_start:
                            Path('fresh').rmdir()
                        if cold_start or iteration:
                            data[name].append(rows)
                for name, groups in data.items():
                    report(writer, (name, case, n), groups)
                sys.stdout.flush()
    finally:
        for c in lanes:
            c.close()
        for pid in workers:
            os.waitpid(pid, 0)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--bash', type=Path, default=SHELLS['gnu-bash'])
    parser.add_argument('--compare', type=Path, help='additional local release build')
    parser.add_argument('--shells', nargs='+', choices=[*SHELLS, 'compare'], default=list(SHELLS))
    parser.add_argument('--sessions', type=int, nargs='+', default=[1, 8, 16, 30])
    parser.add_argument('--cases', nargs='+', choices=list(CASES), default=STANDARD)
    parser.add_argument('--repeats', type=int, default=21)
    parser.add_argument('--cold', type=int, default=5)
    args = parser.parse_args()
    if sys.platform != 'darwin' or min(args.repeats, args.cold, *args.sessions) < 1:
        parser.error('requires macOS and positive session and sample counts')
    if 'first-launch' in args.cases and (len(args.cases) != 1 or len(args.sessions) != 1):
        parser.error('first-launch requires a single session count and no other cases')
    args.bash = args.bash.resolve()
    SHELLS['gnu-bash'] = args.bash
    if args.compare:
        SHELLS['compare'] = args.compare.resolve()
    if 'compare' in args.shells and not args.compare:
        parser.error('specify --compare PATH')
    if set(args.cases) & APPENDS.keys() and set(args.shells).difference(['jbash', 'gnu-bash', 'compare']):
        parser.error('array assembly requires Bash with associative arrays')
    if set(args.cases) & (URIS.keys() | MANIFESTS.keys() | {'read-large'}):
        if set(args.shells).difference(['jbash', 'gnu-bash', 'mac-bash', 'compare']):
            parser.error('file expansion cases require Bash-compatible shells')
        if 'manifest-large' in args.cases and 'mac-bash' in args.shells:
            parser.error('use manifest or manifest-small with mac-bash to bound runtime')
    with tempfile.TemporaryDirectory(dir=TARGET) as tmp:
        os.chdir(tmp)
        measure(args, Path(tmp))
        os.chdir(ROOT)
