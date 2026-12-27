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


def command(name, steps):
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
    args = parser.parse_args()
    shells = {
        "JBash": [str(args.jbash.resolve())],
        "bash": ["/bin/bash"], "zsh": ["/bin/zsh", "-f"],
        "dash": ["/bin/dash"], "ksh": ["/bin/ksh"],
        "brush": [shutil.which("brush")],
        "bash5": [os.environ.get("BASH5", "/opt/homebrew/bin/bash"), "--noprofile", "--norc"],
        "fish": [shutil.which("fish"), "--no-config"],
        "nu": [shutil.which("nu"), "--no-config-file", "--no-history"],
    }
    # An extra line, not a competitor: the same JBash without a SHELL variable.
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
            if name == "dash":
                version = sp.check_output(["what", exe], text=True).split("PROJECT:")[1].split()[0]
            else:
                proc = sp.run([exe, "--version"], capture_output=True, env=env, cwd=folder)
                version = (proc.stdout or proc.stderr).decode().strip().splitlines()[0]
            report["versions"][name] = version
        report["versions"]["shasum"] = sp.check_output(["/usr/bin/shasum", "--version"], text=True).strip()
        for task, (steps, expected) in fixtures(Path(folder)).items():
            runs = {}
            for name, argv in shells.items():
                runs[name] = [*argv, "-c", command(name, steps)]
            data = report["tasks"][task] = {
                "script": command("bash", steps), "nu": command("nu", steps),
                "stdout_sha256": hashlib.sha256(expected).hexdigest(),
                "bytes": len(expected), "rounds_us": [],
            }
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
    Path("shell-results.json").write_text(text + "\n")


if __name__ == "__main__":
    main()
