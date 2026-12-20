"""Smoke-test the installed Ject executable through Windows ConPTY."""

import os
from pathlib import Path
import re
import select
import sys
import tempfile
import time

from winpty import Backend, PtyProcess


def smoke(binary, cwd):
    env = dict(os.environ, NO_COLOR="1", JECT_REPL_HISTORY=str(Path(cwd) / "history"))
    process = PtyProcess.spawn([str(binary), "repl"], cwd=cwd, env=env, backend=Backend.ConPTY)
    pending = ""

    def expect(pattern):
        nonlocal pending
        deadline = time.monotonic() + 10
        while not (match := re.search(pattern, pending)):
            remaining = deadline - time.monotonic()
            if remaining <= 0 or not select.select([process.fileobj], [], [], remaining)[0]:
                raise AssertionError(f"Expected {pattern!r} in {pending[-2048:]!r}")
            try:
                pending += process.read(4096)
            except EOFError as error:
                raise AssertionError(f"REPL exited before {pattern!r}: {pending[-2048:]!r}") from error
        pending = pending[match.end():]

    try:
        expect(r">> ")
        process.write("let probe_value = 41\r")
        expect(r"probe_value: integer = 41")
        expect(r">> ")
        process.write("probe_v\t + 1\r")
        expect(r"integer = 42")
        expect(r">> ")
        process.write(":quit\r")
        expect(r"Goodbye!")
        deadline = time.monotonic() + 10
        while process.isalive() and time.monotonic() < deadline:
            time.sleep(0.01)
        assert not process.isalive(), "REPL did not exit after :quit"
        assert process.exitstatus == 0, process.exitstatus
    finally:
        process.close()


if __name__ == "__main__":
    with tempfile.TemporaryDirectory() as root:
        smoke(Path(sys.argv[1]).resolve(strict=True), root)
    print("Windows ConPTY: declaration preview, Tab completion, and clean exit passed.")
