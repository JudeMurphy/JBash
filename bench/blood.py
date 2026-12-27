"""Run the Rust baseline and path loop for one JBash binary on macOS."""
import argparse
import hashlib
import math
import os
import random
import shlex
import shutil
import statistics
import subprocess as sp
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
LOOP = '''while IFS= read -r path; do
    case "$path" in vendor/*/src/*.rs) name=${path##*/}; echo "${name%.rs}";; esac
done < list'''


def executable(name):
    found = shutil.which(os.path.expanduser(name))
    if not found:
        raise SystemExit(f"Cannot find {name}. Supply its executable path.")
    return Path(found).absolute()


def directory_files(root):
    # Sample one path per nonempty source line, preserving duplicate paths.
    rows = sp.check_output(["git", "grep", "-n", "-e", ".", "HEAD", "--",
                            "vendor/brush-core/src"], cwd=ROOT).splitlines()
    paths = random.Random(494).sample([s.split(b":", 2)[1] for s in rows], 3000)
    data = b"\n".join(paths) + b"\n"
    print("path list SHA-256", hashlib.sha256(data).hexdigest())
    (root / "list").write_bytes(data)
    log = b"".join(
        f"{i:06}\t{'FAIL' if i % 4093 == 0 else 'PASS'}\ttests/group_{i*37%997}/test_receipt_{i%4093}.py\tassert total == expected\r\n".encode()
        for i in range(65536))
    (root / "log").write_bytes(log)
    for i in range(30):
        d = root / str(i)
        d.mkdir()
        os.link(root / "log", d / "log")
        (d / "edit").write_bytes(b'[{"old":"static int push(","new":"static int save_row("}]')
        (d / "private").write_bytes(data)
    return b"".join(p.rsplit(b"/", 1)[1][:-3] + b"\n" for p in paths if p.endswith(b".rs"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("shell", nargs="?", default="jbash")
    parser.add_argument("--jutils", default="jutils")
    args = parser.parse_args()
    shell, utils = executable(args.shell), executable(args.jutils)
    print("executable bytes", shell.stat().st_size)
    u = "LC_ALL=C " + shlex.quote(str(utils))
    workflow = " && ".join([
        u + " batch grep -nF 'static int push(' note ::: sed -n 97,104p note",
        u + " replace note < edit",
        u + " grep -nF FAIL log",
        "git -C " + shlex.quote(str(ROOT)) + " rev-parse HEAD",
    ])
    note = b"/* generated line */\n" * 96 + b"static int push(void);\n" + b"/* text */\n" * 1200
    edited = note.replace(b"push(", b"save_row(")
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(30) as pool:
        root = Path(tmp)
        expected = directory_files(root)
        env = dict(HOME=tmp, PATH="/usr/bin:/bin", TMPDIR=tmp)
        clients = [root / str(i) for i in range(30)]

        def measure(d, script, ready):
            if script == workflow:
                (d / "note").write_bytes(note)
            with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
                ready.wait(timeout=60)
                start = time.perf_counter_ns()
                with sp.Popen([shell, "-c", script], cwd=d, env=env, stdin=sp.DEVNULL,
                              stdout=out, stderr=err) as child:
                    _, status, usage = os.wait4(child.pid, 0)
                    elapsed = (time.perf_counter_ns() - start) / 1e6
                    child.returncode = os.waitstatus_to_exitcode(status)
                out.seek(0)
                output = out.read()
                if child.returncode or err.tell():
                    raise RuntimeError(f"exit {child.returncode}, stderr bytes {err.tell()}")
                if script == workflow:
                    if b"FAIL" not in output or (d / "note").read_bytes() != edited:
                        raise ValueError("workflow failed")
                elif output != (expected if script == LOOP else b""):
                    raise ValueError("unexpected shell output")
                return (elapsed, 1000 * (usage.ru_utime + usage.ru_stime),
                        usage.ru_maxrss / (1 << 20), hashlib.sha256(output).digest())

        print("case jobs samples median_ms p95_ms cpu_ms peak_MiB", flush=True)
        for label, script, jobs, repeats in [
            ("start", ":", 1, 60), ("workflow", workflow, 1, 60), ("workflow", workflow, 30, 60),
            *((kind, LOOP, n, 300 if n == 30 else 200)
              for kind in ("shared", "private") for n in (1, 8, 30)),
        ]:
            if script == LOOP:
                for d in clients:
                    (d / "list").unlink(missing_ok=True)
                    os.link(root / "list" if label == "shared" else d / "private", d / "list")
            times, cpu, peaks, digests = [], [], [], set()
            for _ in range(repeats):
                ready = threading.Barrier(jobs)
                futures = [pool.submit(measure, d, script, ready) for d in clients[:jobs]]
                wall, cost, memory, hashes = zip(*(f.result() for f in futures))
                times.extend([max(wall)] if script == LOOP else wall)
                cpu.extend(cost)
                peaks.extend(memory)
                digests.update(hashes)
            if len(digests) != 1:
                raise ValueError("inconsistent output")
            p95 = sorted(times)[math.ceil(.95 * len(times)) - 1]
            print(label, jobs, len(times), *(round(x, 3) for x in
                  (statistics.median(times), p95, statistics.median(cpu), max(peaks))), flush=True)


if __name__ == "__main__":
    main()
