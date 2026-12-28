"""Compare cat | head in fresh shells and repeated pipelines on macOS."""
import argparse
import json
import os
import random
import statistics
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Barrier


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--rounds", type=int, default=11)
    parser.add_argument("--seed", type=int, default=281226)
    parser.add_argument("--small-control", action="store_true",
                        help="only compare the two JBash builds at 30 clients, 4 KiB, four previews")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("rounds must be positive")
    rng = random.Random(args.seed)
    shells = {"before": [args.before.resolve()], "after": [args.after.resolve()],
              "native": [args.after.resolve(), "--no-fuse"],
              "bash": ["/bin/bash"], "dash": ["/bin/dash"]}
    with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(30) as pool:
        env = dict(HOME=tmp, PATH="/usr/bin:/bin", LC_ALL="C", TMPDIR=tmp)
        line = b"log entry with enough text for a preview" + b"." * 23 + b"\n"
        assert len(line) == 64
        for size in (4096, 8 << 20):
            Path(tmp, str(size)).write_bytes(line * (size // len(line)))

        def measure(shell, size, repeats, ready):
            cmd = [*shell, "-c", "; ".join([f"cat {size} | head -5"] * repeats)]
            with tempfile.TemporaryFile() as out, tempfile.TemporaryFile() as err:
                ready.wait(timeout=30)
                start = time.perf_counter_ns()
                with subprocess.Popen(cmd, env=env, cwd=tmp, stdin=subprocess.DEVNULL,
                                      stdout=out, stderr=err) as child:
                    _, status, usage = os.wait4(child.pid, 0)
                    end = time.perf_counter_ns()
                    child.returncode = os.waitstatus_to_exitcode(status)
                out.seek(0)
                if child.returncode or err.tell() or out.read() != line * (5 * repeats):
                    raise RuntimeError(f"wrong result for {cmd}")
                return start, end, usage

        names = ["before", "after"] if args.small_control else list(shells)
        for size in (4096, 8 << 20):
            for clients in (1, 10, 30):
                for repeats in (1, 4):
                    if args.small_control and (size, clients, repeats) != (4096, 30, 4):
                        continue
                    for trial in range(args.rounds):
                        for name in rng.sample(names, len(names)):
                            ready = Barrier(clients)
                            jobs = [pool.submit(measure, shells[name], size, repeats, ready)
                                    for _ in range(clients)]
                            start, end, usage = zip(*(job.result() for job in jobs))
                            print(json.dumps(dict(
                                size=size, clients=clients, pipelines=repeats, trial=trial, shell=name,
                                wall_ms=(max(end) - min(start)) / 1e6,
                                cpu_ms=sum(u.ru_utime + u.ru_stime for u in usage) * 1000 / clients,
                                rss_mib=statistics.median(u.ru_maxrss for u in usage) / (1 << 20),
                                blocks=sum(u.ru_inblock + u.ru_oublock for u in usage),
                                faults=sum(u.ru_minflt for u in usage) / clients,
                            )), flush=True)


if __name__ == "__main__":
    main()
