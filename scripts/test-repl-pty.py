"""Exercise the actual Rust REPL through a Unix terminal (no Python packages)."""

import errno
import fcntl
import os
from pathlib import Path
import pty
import re
import select
import signal
import subprocess
import struct
import sys
import termios
import tempfile
import time


class Session:
    def __init__(self, executable, root, *flags, columns=None):
        self.pid, self.fd = pty.fork()
        self.pending = b""
        if self.pid == 0:
            try:
                if columns is not None:
                    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 24, columns, 0, 0))
                os.chdir(root)
                os.environ.update(TERM="xterm-256color", JECT_REPL_HISTORY="history")
                os.execv(executable, [executable, "repl", *flags])
            except OSError as exc:
                print(exc, file=sys.stderr, flush=True)
                os._exit(127)

    def send(self, value):
        remaining = memoryview(value.encode("utf-8"))
        while remaining:
            remaining = remaining[os.write(self.fd, remaining):]

    def expect(self, pattern):
        deadline = time.monotonic() + 8
        while not (match := re.search(pattern, self.pending)):
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([self.fd], [], [], remaining)[0]:
                raise AssertionError(f"Expected {pattern!r} in {self.pending[-2048:]!r}")
            try:
                chunk = os.read(self.fd, 8192)
            except OSError as exc:
                if exc.errno != errno.EIO:
                    raise
                chunk = b""
            if not chunk:
                raise AssertionError(f"REPL exited before {pattern!r}: {self.pending[-2048:]!r}")
            self.pending += chunk
        before = self.pending[:match.start()]
        self.pending = self.pending[match.end():]
        return before

    def prompt(self):
        self.expect(rb">> ")

    def fresh_prompt(self):
        # Unlike a repaint, a fresh readline enables bracketed paste again.
        self.expect(rb"\x1b\[\?2004h\r\x1b\[K>> ")

    def result(self, number, preview=False):
        digits = str(number).encode()
        colored = rb"\x1b\[33m" + digits + rb"\x1b\[0m"
        if preview:
            value = rb"integer = " + (digits if "NO_COLOR" in os.environ else colored)
        else:
            value = rb"(?:[a-zA-Z_ ]+ = )?(?:" + digits + rb"|" + colored + rb")"
        self.expect(rb"\r\n" + value + rb"\r\n")
        self.prompt()

    def finish(self):
        self.send("\x04")
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            pid, status = os.waitpid(self.pid, os.WNOHANG)
            if pid:
                self.pid = None
                assert os.waitstatus_to_exitcode(status) == 0, status
                return
            time.sleep(0.01)
        raise AssertionError("REPL did not exit on Ctrl+D")

    def __enter__(self):
        self.prompt()
        return self

    def __exit__(self, *_):
        try:
            if self.pid is not None:
                try:
                    os.kill(self.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                os.waitpid(self.pid, 0)
        finally:
            os.close(self.fd)


def preview_widths(executable):
    field = "東京" * 7
    source = f'["{field}", "{field}", "{field}"]'
    for columns, wrapped in [(40, True), (80, True), (120, False)]:
        with tempfile.TemporaryDirectory() as root, Session(executable, root, columns=columns) as repl:
            repl.send(source + "\r")
            repl.expect(rb"\r\narray = ")
            preview = repl.expect(rb"\x1b\[\?2004h\r\x1b\[K>> ")
            preview = re.sub(rb"\x1b\[[0-9;]*m", b"", preview).rstrip(b"\r\n")
            assert (b"\r\n" in preview) == wrapped, (columns, preview)
            assert preview.count(field.encode()) == 3, preview
            repl.finish()


def project_workflow(executable, project):
    root = project / "roundtrip"
    root.mkdir()
    exported = root / "saved draft.ject"
    with Session(executable, root) as repl:
        repl.send(":imports ans\r")
        repl.expect(rb'  import "answer"\r\n')
        repl.fresh_prompt()
        repl.send('import {value} from "answer"\r')
        repl.fresh_prompt()
        repl.send("let computed = value * 2; print computed\r")
        repl.result(84)
        repl.send(":show 1\r")
        repl.expect(rb"\| let computed = value \* 2; print computed")
        repl.fresh_prompt()
        repl.send(':save 2,1 "saved draft.ject"\r')
        before = repl.expect(rb'Saved 2 cells to "saved draft\.ject"\.')
        assert b"\r\n84\r\n" not in before, before
        repl.fresh_prompt()
        repl.finish()

    script = subprocess.run(
        [executable, exported.name], cwd=root, capture_output=True, timeout=8, check=True
    )
    assert script.stdout == b"84\n" and not script.stderr, script

    with Session(executable, root) as repl:
        repl.send(":record run.jrep\r")
        repl.expect(rb"Recording completed cells")
        repl.fresh_prompt()
        repl.send(':check "sav\t\r')
        before = repl.expect(rb'Checked "saved draft\.ject"\. Nothing ran\.')
        assert b"\r\n84\r\n" not in before, before
        repl.fresh_prompt()
        repl.send(':load "sav\t\r')
        repl.expect(rb"\r\n84\r\n")
        repl.expect(rb'Loaded "saved draft\.ject"\.')
        repl.fresh_prompt()
        repl.send(":stop\r")
        repl.expect(rb"Recording stopped \(1 completed cells\)\.")
        repl.fresh_prompt()
        repl.finish()

    exported.unlink()
    with Session(executable, root) as repl:
        repl.send(":restore run.jrep\r")
        repl.expect(rb"\r\n84\r\n")
        repl.expect(rb"Restored 1 completed cells\.")
        repl.fresh_prompt()
        repl.send("computed - 42\r")
        repl.result(42)
        repl.send('import "../exa\tim\t as helper\r')
        repl.prompt()
        repl.send("40 + helper.offset\r")
        repl.result(42)
        repl.finish()


def main(executable):
    with tempfile.TemporaryDirectory(prefix="Ject REPL ") as root:
        project = Path(root)
        package = project / "answer-library"
        package.mkdir()
        (project / "Ject.toml").write_text(
            '[package]\nname = "repl_test"\nversion = "0.1.0"\nentry = "main.ject"\n'
            '[dependencies]\nanswer = { path = "answer-library" }\n',
            encoding="utf-8",
        )
        (project / "main.ject").write_text("", encoding="utf-8")
        (package / "Ject.toml").write_text(
            '[package]\nname = "answer"\nversion = "0.1.0"\nentry = "lib.ject"\n',
            encoding="utf-8",
        )
        (package / "lib.ject").write_text("export const value = 42\n", encoding="utf-8")
        samples = project / "examples spaced"
        samples.mkdir()
        (samples / "script Résultat file.ject").write_text(
            "fn from_file() return récital + 1 end\n", encoding="utf-8"
        )
        (samples / "import résumé $ local.ject").write_text(
            "export const offset = 2\n", encoding="utf-8"
        )
        (samples / "import readme.txt").write_text("not a Ject source file", encoding="utf-8")
        with Session(executable, root) as repl:
            repl.send(":help rest\t\r")
            repl.expect(rb"Usage: :restore PATH")
            repl.expect(rb"may repeat side effects")
            repl.fresh_prompt()
            repl.send(":help :ke\t\r")
            repl.expect(rb"Ctrl\+D: exit at an empty prompt")
            repl.fresh_prompt()
            repl.send(":explain e31\t\r")
            repl.expect(rb"E3101: The module or export could not be resolved")
            repl.fresh_prompt()
            repl.send(":impo\t ans\t\r")
            repl.expect(rb'  import "answer"\r\n')
            repl.prompt()
            repl.send("let récital = 41\r")
            repl.expect("récital: integer = ".encode() + rb"(?:\x1b\[33m)?41(?:\x1b\[0m)?\r\n")
            repl.fresh_prompt()
            repl.send(':che\t "exa\tsc\t\r')
            repl.expect(rb'Checked "examples spaced/script [^"]+ file\.ject"\. Nothing ran\.')
            repl.prompt()
            # Complete a directory, then a Unicode source path in one quoted argument.
            repl.send(':loa\t "exa\tsc\t\r')
            repl.expect(rb'Loaded "examples spaced/script [^"]+ file\.ject"\.')
            repl.prompt()
            repl.send("from_file()\r")
            repl.result(42)
            repl.send('import {offset} from "./exa\tim\t\r')
            repl.prompt()
            repl.send("40 + offset\r")
            repl.result(42)
            repl.send("réc\t + 1\r")
            repl.result(42)
            repl.send("réc")
            repl.expect(rb"ital  \(integer\)")
            repl.send("\x1b[C + 1\r")
            repl.result(42)
            # Inline prediction inserts the shared Unicode prefix, without choosing a name.
            repl.send("let prédïction_sum = 42\r")
            repl.fresh_prompt()
            repl.send("let prédïction_total = 0\r")
            repl.fresh_prompt()
            repl.send("pré\x1b[Csum\r")
            repl.result(42, preview=True)
            repl.send("prédïction_\t\t")
            repl.expect("prédïction_sum  ".encode() + rb"(?:\x1b\[2m)?\(integer\)")
            repl.expect("prédïction_total  ".encode() + rb"(?:\x1b\[2m)?\(integer\)")
            repl.send("\x03")
            repl.fresh_prompt()
            repl.send("21 * 2\r")
            repl.result(42, preview=True)
            repl.send("21 *\x1b[C\r")
            repl.result(42, preview=True)
            repl.send('print "secret"\r')
            repl.expect(rb"\r\nsecret\r\n")
            repl.fresh_prompt()
            repl.send('print "sec\x1b[C"\r')
            repl.expect(rb"\r\nsec\r\n")
            repl.fresh_prompt()
            repl.send("let = 42\r")
            repl.expect(rb"Use :edit failed to reopen this cell at the error.")
            repl.fresh_prompt()
            repl.send(":edit failed\r")
            repl.fresh_prompt()
            repl.send("fixed_name \r")
            repl.expect(rb"fixed_name: integer = ")
            repl.fresh_prompt()
            repl.send("fixed_name\r")
            repl.result(42, preview=True)
            repl.send("fixed_nam + 1\r")
            repl.expect(rb"Use :edit failed to reopen this cell at the error.")
            repl.fresh_prompt()
            repl.send(":edit failed\r")
            repl.fresh_prompt()
            repl.send("\x1b[C" * len("fixed_nam") + "e\r")
            repl.result(43, preview=True)
            repl.send("fixed_nam + 1\r")
            repl.expect(rb"Use :fix to review the suggested correction.")
            repl.fresh_prompt()
            repl.send(":fix\r")
            repl.fresh_prompt()
            repl.send("\x03")
            cancelled = repl.expect(rb"\x1b\[\?2004h\r\x1b\[K>> ")
            assert b"integer = " not in cancelled, cancelled
            repl.send(":fix\r")
            repl.fresh_prompt()
            repl.send("\r")
            repl.result(43, preview=True)
            wide = "東京" * 10
            repl.send(f'["{wide}", "{wide}"]\r')
            repl.expect(rb'\r\narray = (?:\x1b\[2m)?\[(?:\x1b\[0m)?\r\n  (?:\x1b\[32m)?"')
            repl.expect(rb"\r\n(?:\x1b\[2m)?\](?:\x1b\[0m)?\r\n")
            repl.fresh_prompt()
            # Complete a Unicode name in the middle without duplicating its tail.
            repl.send("récal + 1" + "\x1b[D" * len("al + 1") + "\t\r")
            repl.result(42)
            # Complete an import before its existing closing quote.
            repl.send('import "mh" as midmath' + "\x1b[D" * len('h" as midmath') + "\t\r")
            repl.fresh_prompt()
            repl.send("midmath.gcd(84, 42)\r")
            repl.result(42)
            repl.send('import "ma\t as m\r')
            repl.prompt()
            repl.send("m.gcd(84, 42)\r")
            repl.result(42)
            repl.send(":inspect m.gc\t\r")
            repl.expect(rb"m.gcd: function = (?:\x1b\[36m)?fn")
            repl.prompt()
            repl.send('import {value} from "ans\t\r')
            repl.prompt()
            repl.send("value\r")
            repl.result(42)
            repl.send('let records = [{nested: {answer: 42}}]\r')
            repl.prompt()
            repl.send(":inspect records[0].nested.an")
            repl.expect(rb"swer  \(integer\)")
            repl.send("\x1b[C\r")
            repl.expect(rb"records\[0\]\.nested\.answer: integer = (?:\x1b\[33m)?42(?:\x1b\[0m)?\r\n")
            repl.prompt()
            repl.send(":members records[0].nested\r")
            repl.expect(rb'"answer": integer')
            repl.prompt()
            repl.send("let point = {latitude:42}\r")
            repl.prompt()
            repl.send("point.lat\t\r")
            repl.result(42)
            repl.send("fn double(value)\r")
            repl.expect(rb"\.\. ")
            repl.send("\r")
            repl.expect(rb"\.\. ")
            repl.send("return value * 2\r")
            repl.expect(rb"\.\. ")
            repl.send("end\r")
            repl.prompt()
            repl.send("double(21)\r")
            repl.result(42)
            repl.send("fn defaults(x = 2, y = [1, 2, 3]) return x end\r")
            repl.expect(rb"\r\ndefaults: function = ")
            signature = repl.expect(rb"\r\n")
            signature = re.sub(rb"\x1b\[[0-9;]*m", b"", signature)
            assert signature == "fn(x = 2, y = …)".encode(), signature
            repl.fresh_prompt()
            repl.send("\x1b[200~fn warning_probe()\nlet unused_local = 0\nreturn 42\nend\x1b[201~\r")
            heading = repl.expect(rb"warning_probe: function = ")
            assert b"unused variable" not in heading, heading
            repl.expect(rb"unused variable `unused_local`")
            trailing = repl.expect(rb"\x1b\[\?2004h\r\x1b\[K>> ")
            assert b"unused variable" not in trailing, trailing
            repl.send("warning_probe()\r")
            repl.result(42, preview=True)
            repl.send("fn aborted()\r")
            repl.expect(rb"\.\. ")
            repl.send("\x03")
            repl.expect(rb"\^C")
            repl.prompt()
            repl.send('print "loop-ready"; while true do end\r')
            repl.expect(rb"\r\nloop-ready\r\n")
            repl.send("\x03")
            repl.expect(rb"\^C")
            repl.prompt()
            repl.send(":inspect récital\r")
            repl.expect("récital: integer = ".encode() + rb"(?:\x1b\[33m)?41")
            repl.prompt()
            repl.send("6 * 7\r")
            repl.result(42)
            repl.finish()
        with Session(executable, root) as repl:
            repl.send("\x1b[A\r")
            repl.result(42)
            repl.finish()
        with Session(executable, root, "--cell") as repl:
            repl.send("fn cancelled()\r\treturn 100\x03")
            repl.expect(rb"\^C")
            repl.prompt()
            # Edit the body after pressing Enter, then submit all three lines.
            repl.send("fn revised()\r\treturn 4\r\x1b[A\x05\x7f9\x1b[Bend\r")
            repl.prompt()
            repl.send("revised()\r")
            repl.result(9)
            # Ctrl+O starts another row even though this declaration is complete.
            repl.send("let bonus = 40\x0fbonus + 2\r")
            repl.result(42)
            # Explicit newlines inherit source indentation, increase it after a
            # block opener, and allow outdenting without deleting any code.
            repl.send("if true then\x0flet rung = 41\x0fprint rung + 1\x0f\x1b[Zend\r")
            repl.result(42)
            repl.send(":show 1\r")
            repl.expect(rb"\r\n +1 \| if true then\r\n +2 \|     let rung = 41\r\n +3 \|     print rung \+ 1\r\n +4 \| end\r\n")
            repl.fresh_prompt()
            # A forced newline in a literal must not insert source indentation.
            repl.send('if true then\x0fprint "first\x0fsecond"\x0f\x1b[Zend\r')
            repl.expect(rb"\r\nfirst\r\nsecond\r\n")
            repl.fresh_prompt()
            repl.finish()
        recall_root = project / "recall"
        recall_root.mkdir()
        with Session(executable, recall_root, "--cell") as repl:
            repl.send("let visits = 0\r")
            repl.fresh_prompt()
            repl.send("visits = visits + 1\r")
            repl.fresh_prompt()
            repl.send("  12345\r")
            repl.result(12345)
            repl.send(":history 12345\r")
            repl.expect(rb"No matching history entries")
            repl.fresh_prompt()
            repl.send(":history visits +\r")
            repl.expect(rb"\r\n +1  visits = visits \+ 1\r\n")
            repl.fresh_prompt()
            repl.send(":sho\t 1\r")
            repl.expect(rb"\r\n +1 \| visits = visits \+ 1\r\n")
            repl.fresh_prompt()
            # Prefill, then cancel. Neither preview nor recall should rerun it.
            repl.send(":edit 1\r")
            repl.fresh_prompt()
            repl.send("\x03")
            repl.expect(rb"\^C")
            repl.fresh_prompt()
            repl.send("visits\r")
            repl.result(1)
            repl.send(":edit 2\r")
            repl.fresh_prompt()
            repl.send("\x05\x7f9\r")
            repl.fresh_prompt()
            repl.send("visits\r")
            repl.result(10)
            repl.send("fn recall_test()\r\treturn 8\rend\r")
            repl.fresh_prompt()
            repl.finish()
        with Session(executable, recall_root, "--cell") as repl:
            # Search includes later lines, and the complete cell survives a restart.
            repl.send(":history return 8\r")
            repl.expect(rb" +1  fn recall_test\(\)\\n +return 8\\nend")
            repl.fresh_prompt()
            repl.send(":show 1\r")
            repl.expect(rb" +1 \| fn recall_test\(\)\r\n +2 \| +return 8\r\n +3 \| end\r\n")
            repl.fresh_prompt()
            repl.send(":edit 1\r")
            repl.fresh_prompt()
            repl.send("\x1b[A\x05\x7f7\x1b[B\r")
            repl.fresh_prompt()
            repl.send("recall_test()\r")
            repl.result(7)
            repl.send(":edit 0\r")
            repl.expect(rb"Usage: :edit NUMBER")
            repl.fresh_prompt()
            repl.finish()
        with Session(executable, root) as repl:
            repl.send(":record crashed.jrep\r")
            repl.expect(rb"Recording completed cells")
            repl.prompt()
            repl.send('let checkpoint = 41; print "checkpoint durable"\r')
            repl.expect(rb"\r\ncheckpoint durable\r\n")
            repl.prompt()
            # Deliberately skip normal shutdown; __exit__ sends SIGKILL.
        with Session(executable, root) as repl:
            repl.send(":restore cra\t\r")
            repl.expect(rb"Restored 1 completed cells\.")
            repl.prompt()
            repl.send(":type checkpoint\r")
            repl.expect(rb"checkpoint: integer")
            repl.prompt()
            repl.send("checkpoint + 1\r")
            repl.result(42)
            repl.finish()
        project_workflow(executable, project)
    print("REPL PTY: Unicode hints and Tab (including inside existing names), import (named and local) and member completion, multiline, both Ctrl+C modes, inspection, EOF, history, whole-cell indentation and editing, safe history recall, crash recovery, and project export/check/load/restore passed.")


if __name__ == "__main__":
    executable = str(Path(sys.argv[1]).resolve(strict=True))
    preview_widths(executable)
    main(executable)
