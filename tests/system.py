"""Exercise the release binary against native Darwin processes and a real PTY."""
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import pty
import resource
import select
import signal
import subprocess
import tempfile
import time
import unittest

from compat import JBASH, TARGET, environment, run


class System(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(dir=TARGET)
        self.addCleanup(temp.cleanup)
        self.home = Path(temp.name)

    def test_terminal(self):
        (self.home / 'unique-file').touch()
        (self.home / '.bashrc').write_text("PS1='READY> '\nalias show='echo'\n")
        pid, fd = pty.fork()
        if pid == 0:
            os.chdir(self.home)
            os.execve(JBASH, [str(JBASH), '-i'], dict(environment(self.home), TERM='xterm-256color'))

        def until(marker, timeout=3):
            deadline = time.monotonic() + timeout
            data = bytearray()
            while marker not in data and time.monotonic() < deadline:
                if select.select([fd], [], [], .05)[0]:
                    chunk = os.read(fd, 16384)
                    if not chunk:
                        break
                    data.extend(chunk)
            self.assertIn(marker, bytes(data[-1024:]) if marker not in data else bytes(data))

        def command(keys, expected):
            os.write(fd, keys + b'\r')
            until(b'\r\n' + expected + b'\r\n')

        try:
            until(b'READY> ')
            command(b'show editedX\x7f', b'edited')
            command(b'\x1b[A', b'edited')
            command(b'echo unique-\t', b'unique-file')
            os.write(fd, b'/bin/sleep 6\r')
            until(b'\r\n')
            time.sleep(.1)
            os.write(fd, b'\x1a')
            until(b'Stopped')
            os.write(fd, b'fg\r')
            time.sleep(.15)
            os.write(fd, b'\x03')
            until(b'READY> ')
            command(b'echo status=$?', b'status=130')
            os.write(fd, b'exit 5\r')
            deadline = time.monotonic() + 3
            while time.monotonic() < deadline:
                done, status = os.waitpid(pid, os.WNOHANG)
                if done:
                    pid = None
                    self.assertEqual(os.waitstatus_to_exitcode(status), 5)
                    break
                time.sleep(.02)
            self.assertIsNone(pid)
        finally:
            if pid:
                try:
                    foreground = os.tcgetpgrp(fd)
                    if foreground > 0 and foreground != os.getpgrp() and foreground != pid:
                        os.killpg(foreground, signal.SIGKILL)
                except (OSError, ProcessLookupError):
                    pass
                os.kill(pid, signal.SIGKILL)
                os.waitpid(pid, 0)
            os.close(fd)
        history = self.home / '.jbash_history'
        self.assertIn('show edited', history.read_text())
        self.assertEqual(history.stat().st_mode & 0o077, 0)

    def test_cancel_group(self):
        for sig in (signal.SIGINT, signal.SIGTERM):
            with subprocess.Popen([JBASH, '-c', 'echo ready; /bin/sleep 6; touch bad'],
                                  cwd=self.home, env=environment(self.home), start_new_session=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE) as proc:
                try:
                    self.assertTrue(select.select([proc.stdout], [], [], 3)[0])
                    self.assertEqual(proc.stdout.readline(), b'ready\n')
                    time.sleep(.08)
                    os.killpg(proc.pid, sig)
                    self.assertEqual(proc.communicate(timeout=2), (b'', b''))
                    self.assertEqual(proc.returncode, -sig)
                    self.assertFalse((self.home / 'bad').exists())
                finally:
                    if proc.poll() is None:
                        os.killpg(proc.pid, signal.SIGKILL)

    def test_descriptor_budget(self):
        code = '''set -e
        for ((i=0; i<150; i++)); do
          printf x > f
          cat < f | cat > g
          test "$( <g )" = x
          exec 8>>h
          printf y >&8
          exec 8>&-
        done
        cat g h'''
        def limit():
            resource.setrlimit(resource.RLIMIT_NOFILE, (64, 64))
        result = subprocess.run([JBASH,'-c',code], cwd=self.home, env=environment(self.home),
                                capture_output=True, timeout=10, preexec_fn=limit)
        self.assertEqual((result.returncode, result.stderr, result.stdout), (0, b'', b'x'+b'y'*150))

    def test_parallel(self):
        def session(i):
            home = self.home / str(i)
            home.mkdir()
            code = 'echo "$1" > f; cat f | tr -d "\\n"; /usr/bin/false & wait "$!"'
            return run(JBASH, home, ['-c', code, 'test', str(i)])[:3]
        with ThreadPoolExecutor(30) as pool:
            self.assertEqual(list(pool.map(session, range(30))),
                             [(1, str(i).encode(), b'') for i in range(30)])

    def test_script_and_environment_errors(self):
        for args, status in [(['missing.sh'],127),(['.'],126),(['-c','nosuchcommand'],127),
                             (['-c', 'echo "'],2),(['-c', b'\xff'],2)]:
            result = run(JBASH, self.home, args)
            self.assertEqual(result[:2], (status,b''))
            self.assertTrue(result[2])
        self.assertEqual(run(JBASH,self.home,['-c','true'],extra={'BAD': b'\xff'})[0],1)

    def test_startup_exit(self):
        for name, flags in [('.bashrc', ['-i']), ('.bash_profile', ['-l'])]:
            (self.home / name).write_text('exit 19\n')
            self.assertEqual(run(JBASH, self.home, [*flags, '-c', 'echo bad'])[:2], (19,b''))

    def test_startup(self):
        (self.home / '.bash_profile').write_text("echo login\n")
        (self.home / '.bashrc').write_text("echo rc\n")
        (self.home / 'custom').write_text("echo custom\n")
        for args, expected in [(['--login'], b'login\n'), (['--noprofile','-l'], b''),
                               (['--norc','-i'], b''), (['--rcfile','custom','-i'], b'custom\n')]:
            self.assertEqual(run(JBASH, self.home, [*args, '-c', 'echo done'])[:2],
                             (0, expected + b'done\n'))


if __name__ == '__main__':
    unittest.main(verbosity=2)
