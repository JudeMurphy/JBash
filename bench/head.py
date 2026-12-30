"""Compare cat, grep or a paired JUtils preview in fresh and repeated macOS shells."""
import argparse
import json
import os
import random
import shutil
import signal
import statistics
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from threading import Barrier


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", type=Path)
    parser.add_argument("after", type=Path)
    parser.add_argument("--rounds", type=int, default=11)
    parser.add_argument("--clients", type=int, nargs="+", default=[1, 10, 30],
                        help="fresh shells per group, e.g. --clients 1 for a single agent")
    parser.add_argument("--seed", type=int, default=281226)
    command = parser.add_mutually_exclusive_group()
    command.add_argument("--grep", choices=["dense", "sparse"],
                         help="grep -n entry | head -5 | cut -c1-20, with all lines or only the first five matching")
    command.add_argument("--jutils", type=Path,
                         help="run jutils head -n 5 using this trusted executable in each shell")
    command.add_argument("--variable", type=Path,
                         help="store this trusted jutils path in a shell variable and read five lines")
    command.add_argument("--pipe-cut", type=Path,
                         help="run jutils tail -5 FILE | jutils cut -c1-20 on four wide lines")
    command.add_argument("--tail-cut", type=Path,
                         help="run jutils batch tail -5 FILE :: cut -c1-20 with this trusted executable")
    command.add_argument("--rg-head", type=Path,
                         help="compare JUtils batch rg -n 'entry|warning' FILE :: head -5 with native tools")
    command.add_argument("--rg-tail", type=Path,
                         help="keep the last five matching lines in the search comparison")
    parser.add_argument("--unnumbered", action="store_true", help="omit line numbers with --rg-head")
    parser.add_argument("--agent-pipe", action="store_true", help="capture diagnostics through a blocking pipe")
    parser.add_argument("--rg-cut", action="store_true", help="also cut the first 20 bytes in a search preview")
    parser.add_argument("--cut-first", action="store_true", help="cut before head or tail in the --rg-cut batch")
    parser.add_argument("--before-jutils", type=Path, help="pair the old shell with its own JUtils")
    parser.add_argument("--large-mib", type=int, choices=(4, 8), default=8, help="size of the larger input")
    parser.add_argument("--hits", choices=("all", "early", "sparse", "codes"), default="all",
                        help="--rg-tail hits on every row, only row one, or every 4096 rows (codes uses ^[EW][0-9]+:)")
    command.add_argument("--wide", action="store_true",
                         help="tail -5 FILE | cut -c1-20 on four wide lines")
    command.add_argument("--utilities", action="store_true",
                         help="compare JUtils batch executables on the wide case against native shell pipelines")
    parser.add_argument("--paired-only", action="store_true",
                        help="limit follow-up rounds to the two supplied shells")
    parser.add_argument("--small-control", action="store_true",
                        help="only compare the two JBash builds at 30 clients, 4 KiB, four previews")
    args = parser.parse_args()
    if args.rounds < 1 or any(not 1 <= n <= 30 for n in args.clients):
        parser.error("use positive rounds and 1 to 30 clients")
    if args.small_control and 30 not in args.clients:
        parser.error("--small-control needs 30 clients")
    rng = random.Random(args.seed)
    shells = {"before": [args.before.resolve()], "after": [args.after.resolve()],
              "native": [args.after.resolve(), "--no-fuse"],
              "bash": ["/bin/bash"], "dash": ["/bin/dash"]}
    if args.variable:
        shells.update(ksh=["/bin/ksh"], zsh=["/bin/zsh", "-f"], dash_head=["/bin/dash"])
    search = args.rg_head or args.rg_tail
    if args.unnumbered and not args.rg_head:
        parser.error("--unnumbered requires --rg-head")
    numbering = "" if args.unnumbered else " -n"
    if args.rg_cut and not search:
        parser.error("--rg-cut requires --rg-head or --rg-tail")
    if args.cut_first and not args.rg_cut:
        parser.error("--cut-first requires --rg-cut")
    if args.before_jutils and not search:
        parser.error("--before-jutils requires --rg-head or --rg-tail")
    if args.hits != "all" and not args.rg_tail:
        parser.error("--hits needs --rg-tail")
    pattern = "^[EW][0-9]+:" if args.hits == "codes" else "entry|warning"
    if search:
        shells.update(zsh=["/bin/zsh", "-f"], ksh=["/bin/ksh"], rg=["/bin/dash"])
        if args.rg_head:
            shells.update(rg_max=["/bin/dash"], grep_max=["/bin/dash"])
    if args.utilities:
        shells["zsh"] = ["/bin/zsh", "-f"]
        del shells["native"]
    peers = {}
    if args.pipe_cut:
        shells.update(ksh=["/bin/ksh"], zsh=["/bin/zsh", "-f"])
        for prefix in ("g", "uu-"):
            if shutil.which(prefix + "tail") and shutil.which(prefix + "cut"):
                peers[prefix + "cut"] = prefix + "tail -5 {size} | " + prefix + "cut -c1-20"
        if shutil.which("mawk"):
            peers["mawk"] = "mawk '{a[NR%5]=substr($0,1,20)} END{for(i=NR>5?NR-4:1;i<=NR;i++) print a[i%5]}' {size}"
        shells.update((name, ["/bin/dash"]) for name in peers)
    wide = args.wide or args.utilities or args.pipe_cut
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack, ThreadPoolExecutor(max(args.clients)) as pool:
        env = dict(HOME=tmp, PATH="/usr/bin:/bin", LC_ALL="C", TMPDIR=tmp)
        if search:
            Path(tmp, "rg").symlink_to(Path(shutil.which("rg") or "rg").resolve(strict=True))
            if args.rg_tail:
                for tail in ("gtail", "uu-tail"):
                    if path := shutil.which(tail):
                        Path(tmp, tail).symlink_to(Path(path).absolute())
                        shells["rg_" + tail] = ["/bin/dash"]
            if args.rg_cut or args.rg_tail or args.unnumbered:
                shells["awk"] = ["/bin/dash"]
                if mawk := shutil.which("mawk"):
                    Path(tmp, "mawk").symlink_to(Path(mawk).absolute())
                    shells["mawk"] = ["/bin/dash"]
        if cli := args.jutils or args.tail_cut or args.variable or search or args.pipe_cut:
            Path(tmp, "jutils").symlink_to(cli.resolve(strict=True))
            for name in peers:
                for program in ([name] if name == "mawk" else [name, name[:-3] + "tail"]):
                    Path(tmp, program).symlink_to(Path(shutil.which(program)).absolute())
            env["PATH"] = tmp + ":" + env["PATH"]
        old_env = env
        if args.before_jutils:
            for dirname, tool in [("before", args.before_jutils), ("after", search)]:
                directory = Path(tmp, dirname)
                directory.mkdir()
                (directory / "jutils").symlink_to(tool.resolve(strict=True))
            old_env = dict(env, PATH=str(Path(tmp, "before")) + ":" + env["PATH"])
            env = dict(env, PATH=str(Path(tmp, "after")) + ":" + env["PATH"])
        line = b"log entry with enough text for a preview" + b"." * 23 + b"\n"
        assert len(line) == 64
        miss = line.replace(b"entry", b"other")
        # Make duplicates, reversed output and a tail in place of a head observable.
        first_five = [f"{n:03}".encode() + line[3:] for n in range(1, 6)]
        if args.hits == "codes":
            line = b"E12:" + line[4:]
        sizes = (4096, args.large_mib << 20)
        for size in sizes:
            rest = miss if args.grep == "sparse" else line
            if args.hits == "early":
                payload = line + miss * (size // len(line) - 1)
            elif args.hits in ("sparse", "codes"):
                block = line + miss * 4095
                payload = block * (size // len(block)) + block[:size % len(block)]
            elif wide:
                payload = (line[:-1].ljust(size // 4 - 1, b".") + b"\n") * 4
            else:
                prefix = b"".join(first_five) if args.unnumbered else line * 5
                payload = prefix + rest * (size // len(line) - 5)
            Path(tmp, str(size)).write_bytes(payload)
        expected = (line[:20] + b"\n" if args.tail_cut or wide else line) * (4 if wide else 5)
        if args.grep:
            expected = b"".join(str(n).encode() + b":" + line[:18] + b"\n" for n in range(1, 6))

        # Changing cwd once keeps a per-client Python fork out of the timed interval.
        stack.callback(os.chdir, os.getcwd())
        os.chdir(tmp)

        def measure(name, size, repeats, ready):
            shell = shells[name]
            script = f"jutils head -n 5 {size}" if args.jutils else f"cat {size} | head -5"
            if search:
                end = "tail -5" if args.rg_tail else "head -5"
                if name in ("before", "after", "native"):
                    script = f"jutils batch rg{numbering} '{pattern}' {size}"
                    cut = " :: cut -c1-20" if args.rg_cut else ""
                    end = " :: " + end
                    script += cut + end if args.cut_first else end + cut
                elif name in ("awk", "mawk"):
                    if args.rg_tail:
                        value = 'r[k] ":" a[k]'
                        if args.rg_cut:
                            value = f"substr({value},1,20)"
                        program = ('/' + pattern + '/{r[j+0]=NR;a[j+0]=$0;if(++j==5){j=0;full=1}} '
                                   'END{n=full?5:j;for(i=0;i<n;i++){k=full?(i+j)%5:i;print ' + value + '}}')
                    else:
                        value = '$0' if args.unnumbered else 'NR ":" $0'
                        if args.rg_cut:
                            value = f"substr({value},1,20)"
                        program = "/entry|warning/{print " + value + "; if (++n == 5) exit}"
                    script = f"{name} '{program}' {size}"
                else:
                    source = ("rg" if name.startswith("rg") else "grep -E") + numbering
                    if name in ("rg_gtail", "rg_uu-tail"):
                        end = name[3:] + " -5"
                    if name.endswith("_max"):
                        script = f"{source} -m 5 'entry|warning' {size}"
                    else:
                        script = f"{source} '{pattern}' {size} | {end}"
                    if args.rg_cut:
                        script += " | cut -c1-20"
            elif args.tail_cut:
                script = f"jutils batch tail -5 {size} :: cut -c1-20"
            elif name in peers:
                script = peers[name].replace("{size}", str(size))
            elif args.pipe_cut and name in ("before", "after", "native"):
                script = f"LC_ALL=C jutils tail -5 {size} | LC_ALL=C jutils cut -c1-20"
            elif wide:
                script = f"tail -5 {size} | cut -c1-20"
            elif args.grep:
                script = f"grep -n entry {size} | head -5 | cut -c1-20"
            if args.variable:
                script = f'LC_ALL=C "$u" head -n 5 {size}'
                init = 'u="$HOME/jutils"; '
                if name == "dash_head":
                    script, init = f"/usr/bin/head -n 5 {size}", ""
                cmd = [*shell, "-c", init + "; ".join([script] * repeats)]
            elif args.utilities and shell in (shells["before"], shells["after"]):
                stage = ["tail", "-5", str(size), "::", "cut", "-c1-20"]
                cmd = [*shell, "batch", *((stage + [":::"]) * repeats)[:-1]]
            else:
                cmd = [*shell, "-c", "; ".join([script] * repeats)]
            with open(os.devnull, "rb") as stdin, tempfile.TemporaryFile() as out, ExitStack() as streams:
                if args.agent_pipe:
                    read_fd, write_fd = os.pipe()
                    reader = streams.enter_context(os.fdopen(read_fd, "rb"))
                    err = streams.enter_context(os.fdopen(write_fd, "wb"))
                else:
                    err = streams.enter_context(tempfile.TemporaryFile())
                files = [(os.POSIX_SPAWN_DUP2, fd.fileno(), i) for i, fd in enumerate((stdin, out, err))]
                ready.wait(timeout=30)
                start = time.perf_counter_ns()
                # Match a terminal launch. Python ignores SIGPIPE, changing grep's status and stderr.
                pid = os.posix_spawn(cmd[0], cmd, old_env if name == "before" else env,
                                     file_actions=files, setsigdef=(signal.SIGPIPE,))
                if args.agent_pipe:
                    err.close()
                    diagnostics = reader.read()
                _, status, usage = os.wait4(pid, 0)
                end = time.perf_counter_ns()
                if not args.agent_pipe:
                    err.seek(0)
                    diagnostics = err.read(200)
                out.seek(0)
                if status or diagnostics or out.read() != expected * repeats:
                    raise RuntimeError(f"wrong result for {cmd}, exit {os.waitstatus_to_exitcode(status)}, "
                                       f"stderr {diagnostics[:200]!r}")
                return start, end, usage

        names = ["before", "after"] if args.small_control or args.paired_only else list(shells)
        for size in sizes:
            if search:
                rows = size // len(line)
                step = {"early": rows, "sparse": 4096, "codes": 4096}.get(args.hits, 1)
                numbers = range(1, rows + 1, step)[-5:] if args.rg_tail else range(1, 6)
                hits = first_five if args.unnumbered else (f"{n}:".encode() + line for n in numbers)
                expected = b"".join(row[:20] + b"\n" if args.rg_cut else row for row in hits)
            for clients in args.clients:
                for repeats in (1, 4):
                    if args.small_control and (size, clients, repeats) != (4096, 30, 4):
                        continue
                    for trial in range(args.rounds):
                        for name in rng.sample(names, len(names)):
                            ready = Barrier(clients)
                            jobs = [pool.submit(measure, name, size, repeats, ready)
                                    for _ in range(clients)]
                            start, end, usage = zip(*(job.result() for job in jobs))
                            print(json.dumps(dict(
                                size=size, clients=clients, pipelines=repeats, trial=trial, shell=name, hits=args.hits,
                                agent_pipe=args.agent_pipe, wall_ms=(max(end) - min(start)) / 1e6,
                                cpu_ms=sum(u.ru_utime + u.ru_stime for u in usage) * 1000 / clients,
                                rss_mib=statistics.median(u.ru_maxrss for u in usage) / (1 << 20),
                                blocks=sum(u.ru_inblock + u.ru_oublock for u in usage),
                                faults=sum(u.ru_minflt for u in usage) / clients,
                            )), flush=True)


if __name__ == "__main__":
    main()
