"""Measure Linux/macOS terminal round trips with synthetic input."""

import argparse
import importlib.util
import math
import os
from pathlib import Path
import platform
import statistics
import tempfile
import time

spec = importlib.util.spec_from_file_location(
    "pty_suite", Path(__file__).with_name("test-repl-pty.py")
)
suite = importlib.util.module_from_spec(spec)
spec.loader.exec_module(suite)


def measure(repl, keys, repaint):
    start = time.perf_counter_ns()
    repl.send(keys)
    repl.expect(repaint)
    return (time.perf_counter_ns() - start) / 1e6


def report(label, samples, budget):
    p95 = sorted(samples)[math.ceil(len(samples) * 0.95) - 1]
    print(f"{label}: median {statistics.median(samples):.2f} ms, "
          f"p95 {p95:.2f} ms, max {max(samples):.2f} ms, "
          f"target p95 < {budget} ms (n={len(samples)})")
    return p95 < budget


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--samples", type=int, default=100)
    parser.add_argument("--check", action="store_true", help="fail if a target is missed")
    args = parser.parse_args()
    if args.samples < 1:
        parser.error("--samples must be positive")
    binary = str(args.binary.resolve(strict=True))
    print(platform.platform(), platform.machine(), f"logical CPUs={os.cpu_count()}")
    os.environ["NO_COLOR"] = "1"
    passed = True
    for bindings in (0, 512):
        print(f"Session with {bindings} additional submitted bindings")
        edits, completions = collect(binary, args.samples, bindings)
        passed = report("Single-character editing", edits, 30) and passed
        passed = report("Cached binding completion", completions, 75) and passed
    benchmark_paste(binary)
    return int(args.check and not passed)


def collect(binary, samples, bindings):
    edits, completions = [], []
    with tempfile.TemporaryDirectory() as root, suite.Session(binary, root, columns=80) as repl:
        for index in range(bindings):
            repl.send(f"let synthetic_{index:04d} = {index}\r")
            repl.fresh_prompt()
        repl.send("let latency_fixture = 42\r")
        repl.fresh_prompt()
        for index in range(samples + 5):
            edit = measure(repl, "7", rb"7")
            repl.send("\x03")
            repl.fresh_prompt()

            # Go back one character so the inline prediction cannot supply the
            # expected repaint. Tab must insert the missing middle of the name.
            repl.send("latency_fe\x1b[D")
            repl.expect(rb"latency_fe")
            completion = measure(repl, "\t", rb"latency_fixture")
            repl.send("\x03")
            repl.fresh_prompt()
            if index >= 5:
                edits.append(edit)
                completions.append(completion)
        repl.finish()
    return edits, completions


def benchmark_paste(binary):
    size = 1024 * 1024
    marker = "end_of_paste"
    payload = "# " + "x" * (size - len(marker) - 2) + marker
    with tempfile.TemporaryDirectory() as root, suite.Session(
        binary, root, "--cell", columns=80,
    ) as repl:
        paste = measure(repl, "\x1b[200~" + payload + "\x1b[201~", marker.encode())
        cancelled = measure(repl, "\x03", rb"\x1b\[\?2004h\r\x1b\[K>> ")
        repl.send("6 * 7\r")
        repl.result(42, preview=True)
        repl.finish()
    print(f"1 MiB bracketed paste: {paste:.2f} ms to repaint, "
          f"{cancelled:.2f} ms to cancel (n=1)")


if __name__ == "__main__":
    raise SystemExit(main())
