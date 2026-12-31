"""Opt-in Windows/Direct3D smoke test for two independent bridge processes."""

import contextlib
import os
from pathlib import Path
import struct
import subprocess
import sys
import threading
import time


EXE = Path(sys.argv[1] if len(sys.argv) > 1 else "target/release/voidcast-spout.exe").resolve()
SOURCE = f"VoidCast test {os.getpid()}".encode()


@contextlib.contextmanager
def bridge(mode, name=SOURCE):
    args = [EXE, mode]
    if mode != "--list":
        args.append(name.hex())
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          creationflags=subprocess.CREATE_NO_WINDOW) as proc:
        timer = threading.Timer(30, proc.kill)
        timer.start()
        try:
            yield proc
            proc.stdin.close()
            assert proc.wait(timeout=3) == 0
        finally:
            timer.cancel()
            if proc.poll() is None:
                proc.kill()


def exchange(proc, request=b""):
    if request:
        proc.stdin.write(request)
        proc.stdin.flush()
    header = proc.stdout.read(12)
    assert len(header) == 12, (header, proc.poll())
    tag, w, h = struct.unpack("<4sII", header)
    length = w * h * 4 if tag == b"BGRA" else w
    assert length <= 4096 * 2160 * 4
    data = proc.stdout.read(length)
    assert tag != b"FAIL", data.decode(errors="replace")
    assert len(data) == length
    return tag, w, h, data


def names():
    sources = set()
    with bridge("--list") as proc:
        for _ in range(257):
            tag, _, _, name = exchange(proc)
            if tag == b"DONE":
                return sources
            assert tag == b"NAME"
            sources.add(name)
    raise AssertionError("too many sources")


def roundtrip(tx, rx, w, h, seed, first=False):
    pixels = bytes((x * 3 + seed) % 256 for x in range(256)) * ((w * h + 63) // 64)
    pixels = pixels[:w * h * 4]
    tag, _, _, message = exchange(tx, struct.pack("<cII", b"S", w, h) + pixels)
    if first:
        assert (tag, message) == (b"NAME", SOURCE), (tag, message)
        assert SOURCE in names()
    else:
        assert tag == b"SENT"
    for _ in range(40):
        tag, width, height, image = exchange(rx, b"P")
        if tag in (b"WAIT", b"IDLE"):
            time.sleep(0.01)
            continue
        assert (tag, width, height) == (b"BGRA", w, h), (tag, width, height)
        assert pixels == image, (pixels[:24], image[:24])
        print(f"PASS exact BGRA + alpha {w}x{h} seed={seed}")
        return
    raise AssertionError("sender frame unavailable")


if __name__ == "__main__":
    assert SOURCE not in names()
    with bridge("--receive") as rx:
        assert exchange(rx, b"P")[0] == b"WAIT"
        with bridge("--send") as tx:
            roundtrip(tx, rx, 129, 77, 1, first=True)
            roundtrip(tx, rx, 768, 432, 2)
            roundtrip(tx, rx, 768, 432, 3)
            roundtrip(tx, rx, 1920, 1080, 4)
            roundtrip(tx, rx, 3840, 2160, 5)
        assert exchange(rx, b"P")[0] == b"WAIT"
        assert SOURCE not in names()
        with bridge("--send") as tx:
            roundtrip(tx, rx, 833, 467, 6, first=True)
    assert SOURCE not in names()
    for payload in [b"S" + b"\xff" * 8, b"S\x01", b"S" + struct.pack("<II", 8, 8) + b"x"]:
        proc = subprocess.run([EXE, "--send", SOURCE.hex()], timeout=5, input=payload,
                              stdout=subprocess.PIPE, creationflags=subprocess.CREATE_NO_WINDOW)
        assert proc.returncode != 0 and proc.stdout.startswith(b"FAIL"), proc
    assert SOURCE not in names()
    print("PASS discovery, resize, disconnect, reconnect, cleanup, malformed input")
