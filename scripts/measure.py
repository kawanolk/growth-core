"""Windows release benchmark. Run from repository root using CPython 3.10+."""
import argparse
import ctypes as c
import json
from pathlib import Path
from statistics import median
import subprocess as sp
from tempfile import TemporaryDirectory
from time import perf_counter

EXE = Path("target/release/growth-core.exe").resolve(strict=True)
N = 10


class Counters(c.Structure):
    _fields_ = [("cb", c.c_ulong), ("faults", c.c_ulong),
                ("peak", c.c_size_t), ("other", c.c_size_t * 7)]


def peak_kib(process):
    counters = Counters()
    counters.cb = c.sizeof(counters)
    read = c.WinDLL("psapi", use_last_error=True).GetProcessMemoryInfo
    if not read(c.c_void_p(int(process._handle)), c.byref(counters), counters.cb):
        raise c.WinError(c.get_last_error())
    return counters.peak // 1024


def send(p, method, params, seq=None):
    message = dict(jsonrpc="2.0", method=method, params=params)
    if seq is not None:
        message["id"] = seq
    p.stdin.write(json.dumps(message).encode() + b"\n")
    p.stdin.flush()
    if seq is not None:
        reply = json.loads(p.stdout.readline())
        assert reply["id"] == seq and not reply["result"].get("isError"), reply
        return reply["result"]


def measure(path, profile):
    args = [path, profile]
    sp.run([EXE, "init", *args], check=True, capture_output=True, timeout=10)
    resolve = {"api": 1, "request": {"op": "resolve"}}
    process = {"api": 1, "request": {"op": "process", "observation": {
        "event": "failure", "task": "sample", "version": 1, "kind": "failure",
        "note": "synthetic defect", "evidence": "synthetic-source"}}}
    with sp.Popen([EXE, "mcp", *args], stdin=sp.PIPE, stdout=sp.PIPE) as p:
        try:
            send(p, "initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                 "clientInfo": {"name": "local-bench", "version": "1"}}, 1)
            send(p, "notifications/initialized", {})
            for i, req in enumerate([resolve, process, resolve], 2):
                start = perf_counter()
                value = send(p, "tools/call", {"name": "growth_core", "arguments": req}, i)
                if i == 3:
                    elapsed = (perf_counter() - start) * 1000
                assert value["structuredContent"]["version"] == (1 if i == 2 else 2)
            peak = peak_kib(p)
        finally:
            p.stdin.close()
            try:
                p.wait(timeout=5)
            except sp.TimeoutExpired:
                p.kill()
                p.wait()
                raise
        assert p.returncode == 0
    start = perf_counter()
    result = sp.run([EXE, "call", *args], input=json.dumps(resolve).encode(),
                    capture_output=True, check=True, timeout=10)
    cli_ms = (perf_counter() - start) * 1000
    assert json.loads(result.stdout)["version"] == 2
    return peak, elapsed, cli_ms, path.stat().st_size


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("profiles", type=Path, nargs="+")
    for profile in parser.parse_args().profiles:
        with TemporaryDirectory() as tmp:
            rows = [measure(Path(tmp) / f"{i}.db", profile) for i in range(N)]
        peak, elapsed, cli, size = zip(*rows)
        print(profile.name, f"n={N}, max peak={max(peak)} KiB, median process={median(elapsed):.2f} ms,"
                   f" median CLI resolve={median(cli):.2f} ms, max DB={max(size)} bytes")
