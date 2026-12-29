"""Compare one fresh shell per script. See bench/README.md for setup."""
import argparse
import hashlib
import json
import os
import platform
import random
import resource
import shutil
import statistics
import subprocess as sp
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path


def fixtures(root):
    block = b"ok   " + b"." * 58 + b"\n"
    files = [f"log{i:02d}" for i in range(16)]
    for n, name in enumerate(files):
        (root / name).write_bytes(block * (1023 - n) + b"fail " + block[5:] + block * n)
    blob = block * 16384
    (root / "artifact").write_bytes(blob)
    checksum = hashlib.sha256(blob).hexdigest().encode() + b"  artifact\n"
    counts = b"    1024\n" * len(files)
    matches = b"       1\n" * len(files)
    return {
        "counts": ([f"cat {f} | wc -l" for f in files], counts),
        "matches": ([f"grep -F fail {f} | wc -l" for f in files], matches),
        "direct": ([f"grep -cF fail {f}" for f in files], b"1\n" * len(files)),
        "digest": (["shasum -a 256 artifact"], checksum),
        "startup": (["echo ready"], b"ready\n"),
    }


def language_fixtures(root):
    (root / "lines").write_bytes(b"example line with spaces\n" * 5000)
    return {
        "loop": ({
            "sh": "i=0; while [ $i -lt 20000 ]; do i=$((i+1)); done; echo $i",
            "nu": "mut i = 0; while $i < 20000 { $i = $i + 1 }; print $i",
            "fish": "set i 0; while test $i -lt 20000; set i (math $i + 1); end; echo $i",
        }, b"20000\n"),
        "calls": ({
            "sh": "f() { x=$1; }; i=0; while [ $i -lt 5000 ]; do f $i; i=$((i+1)); done; echo $x",
            "nu": "def f [a] { $a }; mut x = 0; for i in 0..4999 { $x = (f $i) }; print $x",
            "fish": "function f; set -g x $argv[1]; end; set i 0; while test $i -lt 5000; "
                    "f $i; set i (math $i + 1); end; echo $x",
        }, b"4999\n"),
        "lines": ({
            "sh": "n=0; while read -r l; do n=$((n+1)); done < lines; echo $n",
            "nu": "mut n = 0; for l in (open --raw lines | lines) { $n += 1 }; print $n",
            "fish": "set n 0; while read -l l; set n (math $n + 1); end < lines; echo $n",
        }, b"5000\n"),
    }


def command(name, steps):
    if isinstance(steps, dict):
        return steps.get(name, steps["sh"])
    if name == "nu":
        # Request the same external utilities instead of structured Nu commands.
        if steps == ["echo ready"]:
            return "print ready"
        return "; ".join("^" + step.replace(" | ", " | ^") for step in steps)
    return "; ".join(steps)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rounds", type=int, default=31)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--jbash", type=Path, default=Path.home() / ".local/bin/jbash")
    parser.add_argument("--language", action="store_true", help="loops, function calls and line input")
    parser.add_argument("--extra-shells", nargs=2, metavar=("BIN_DIR", "DASH_VERSION"),
                        help="also compare dash, ksh and zsh in BIN_DIR (dash lacks --version)")
    args = parser.parse_args()
    if args.extra_shells and not args.language:
        parser.error("--extra-shells requires --language")
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    shells = {
        "JBash": [str(args.jbash.resolve())],
        "bash": ["/bin/bash"], "zsh": ["/bin/zsh", "-f"],
        "dash": ["/bin/dash"], "ksh": ["/bin/ksh"],
        "brush": [shutil.which("brush")],
        "bash5": [os.environ.get("BASH5", "/opt/homebrew/bin/bash"), "--noprofile", "--norc"],
        "fish": [shutil.which("fish"), "--no-config"],
        "nu": [shutil.which("nu"), "--no-config-file", "--no-history"],
    }
    if args.language:
        shells["brush"].extend(["--norc", "--noprofile"])
        if args.extra_shells:
            extra = Path(args.extra_shells[0]).resolve()
            for name in ("dash", "ksh", "zsh"):
                shells["extra-" + name] = [str(extra / name), *shells[name][1:]]
    else:
        shells["JBash without SHELL"] = shells["JBash"]
    rng = random.Random(42)
    report = {
        "utc": datetime.now(timezone.utc).isoformat(),
        "machine": sp.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip(),
        "macOS": platform.mac_ver()[0], "python": platform.python_version(),
        "revision": args.revision, "rounds": args.rounds,
        "load_average": [round(n, 1) for n in os.getloadavg()], "versions": {},
        "sha256": {}, "tasks": {},
    }
    with tempfile.TemporaryDirectory() as folder:
        bare = {"PATH": "/usr/bin:/bin", "HOME": folder, "TMPDIR": folder}
        env = dict(bare, SHELL="/bin/zsh")
        for name, (exe, *flags) in shells.items():
            if not exe or not Path(exe).is_file():
                raise SystemExit(f"Missing {name}")
            report["sha256"][name] = hashlib.sha256(Path(exe).read_bytes()).hexdigest()
            if name == "extra-dash":
                version = args.extra_shells[1]
            elif name == "dash":
                version = sp.check_output(["what", exe], text=True).split("PROJECT:")[1].split()[0]
            else:
                proc = sp.run([exe, "--version"], capture_output=True, env=env, cwd=folder)
                version = (proc.stdout or proc.stderr).decode().strip().splitlines()[0]
            report["versions"][name] = version
        if not args.language:
            report["versions"]["shasum"] = sp.check_output(["/usr/bin/shasum", "--version"], text=True).strip()
        cases = language_fixtures if args.language else fixtures
        for task, (steps, expected) in cases(Path(folder)).items():
            runs = {}
            for name, argv in shells.items():
                runs[name] = [*argv, "-c", command(name, steps)]
            data = report["tasks"][task] = {
                "script": command("bash", steps), "nu": command("nu", steps),
                "stdout_sha256": hashlib.sha256(expected).hexdigest(),
                "bytes": len(expected), "rounds_us": [],
            }
            if args.language:
                data["fish"] = command("fish", steps)
            for i in range(args.rounds + 1):
                order = list(shells)
                rng.shuffle(order)
                row = {}
                for name in order:
                    before = resource.getrusage(resource.RUSAGE_CHILDREN)
                    start = time.perf_counter_ns()
                    result = sp.run(runs[name], env=bare if name.endswith("without SHELL") else env, cwd=folder, stdin=sp.DEVNULL, capture_output=True)
                    wall = (time.perf_counter_ns() - start) // 1000
                    after = resource.getrusage(resource.RUSAGE_CHILDREN)
                    cpu = (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime)
                    if result.returncode or result.stderr or result.stdout != expected:
                        raise SystemExit(f"{name} {task} round {i}: status {result.returncode}, "
                                         f"stderr {len(result.stderr)} B, stdout {result.stdout[:64]!r}")
                    row[name] = [wall, round(cpu * 1e6)]
                if i:
                    data["rounds_us"].append(row)
            data["median_us"] = {n: statistics.median(r[n][0] for r in data["rounds_us"]) for n in shells}
            print(task, data["median_us"], flush=True)
    print(json.dumps(report["versions"]), flush=True)
    # Keep each randomized round on one line so the raw results are easy to inspect.
    text = json.dumps(report, indent=2)
    for task in report["tasks"].values():
        rows = task["rounds_us"]
        block = json.dumps(rows, indent=2).replace("\n", "\n      ")
        text = text.replace(block, "[\n        " + ",\n        ".join(map(json.dumps, rows)) + "\n      ]", 1)
    output = "language-results.json" if args.language else "shell-results.json"
    Path(output).write_text(text + "\n")


if __name__ == "__main__":
    main()
