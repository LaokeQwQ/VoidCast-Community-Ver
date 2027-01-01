#!/usr/bin/env python3
"""Opt-in macOS test: publish two temporary Syphon sources and check exact Metal frames."""

import argparse
from contextlib import contextmanager
from pathlib import Path
import struct
import subprocess
import threading
import time
import uuid


def check(ok, reason):
    if not ok:
        raise RuntimeError(reason)


@contextmanager
def bridge(exe, mode, name=None):
    args = [exe, mode] + ([name.hex()] if name is not None else [])
    with subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                          stderr=subprocess.DEVNULL) as proc:
        # Also bound a blocking pipe read/write, not just the poll loops.
        timer = threading.Timer(35, proc.kill)
        timer.start()
        try:
            yield proc
            proc.stdin.close()
            check(proc.wait(timeout=3) == 0, f"{mode} did not exit cleanly")
        finally:
            timer.cancel()
            if proc.poll() is None:
                proc.kill()


def reply(proc, request=b""):
    if request:
        proc.stdin.write(request)
        proc.stdin.flush()
    header = proc.stdout.read(12)
    check(len(header) == 12, f"{proc.args[1]}: incomplete reply")
    tag, a, b = struct.unpack("<4sII", header)
    if tag == b"BGRA":
        check(0 < a <= 4096 and 0 < b <= 4096 and a * b <= 4096 * 2160, "bad dimensions")
        size = a * b * 4
    elif tag in (b"NAME", b"FAIL"):
        check(0 < a <= 255 and b == 0, "bad text length")
        size = a
    else:
        check(tag in (b"WAIT", b"IDLE", b"SENT", b"DONE") and not (a or b), "bad status")
        size = 0
    data = proc.stdout.read(size)
    check(len(data) == size, "truncated payload")
    check(tag != b"FAIL", f"{proc.args[1]} reported failure")
    return tag, a, b, data


def identity(raw):
    key, _, label = raw.partition(b"\t")
    check(len(key) == 36 and label and b"\0" not in raw and b"\t" not in label, "bad NAME")
    label.decode("utf-8")
    check(str(uuid.UUID(key.decode("ascii"))).encode() == key.lower(), "bad UUID")
    return key.lower()


def discover(exe, source, expected):
    # Never open or log a source from the directory; only compare our own IDs.
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        found = {}
        with bridge(exe, "--list") as proc:
            for _ in range(257):
                tag, _, _, raw = reply(proc)
                if tag == b"DONE":
                    break
                check(tag == b"NAME", "bad directory reply")
                if source in raw:
                    key = identity(raw)
                    check(key not in found, "duplicate UUID in directory")
                    found[key] = raw
            else:
                raise RuntimeError("missing DONE")
        if found == {identity(name): name for name in expected}:
            return
        time.sleep(0.1)
    raise RuntimeError("directory did not reflect active test senders")


def publish(tx, w, h, seed, source=None):
    # Non-power-of-two tile spans multiple scanlines and varies every channel.
    tile = bytes((i * 37 + seed) % 256 for i in range(1012))
    count, tail = divmod(w * h * 4, len(tile))
    pixels = tile * count + tile[:tail]
    tx.stdin.write(struct.pack("<cII", b"S", w, h))
    tag, _, _, name = reply(tx, pixels)
    if source is not None:
        check(tag == b"NAME" and source in name, "missing published name")
        identity(name)
    else:
        check(tag == b"SENT", "missing SENT")
    return name, (w, h, pixels)


def receive(rx, expected):
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        tag, w, h, pixels = reply(rx, b"P")
        if tag == b"BGRA":
            check((w, h) == expected[:2], "wrong frame size")
            check(pixels == expected[2], f"BGRA or source mismatch at {w}x{h}")
            check(reply(rx, b"P")[0] == b"IDLE", "static frame repeated")
            print(f"PASS exact BGRA + alpha {w}x{h}, then idle")
            return
        check(tag in (b"IDLE", b"WAIT"), "unexpected poll response")
        time.sleep(0.02)
    raise RuntimeError("frame did not arrive")


def run(exe):
    source = f"VoidCast 回环 {uuid.uuid4().hex}".encode()
    version = subprocess.check_output([exe, "--version"], timeout=5, stderr=subprocess.DEVNULL)
    check(version == b"VoidCast Syphon 1 (Metal)\n", "unexpected helper version")
    with bridge(exe, "--send", source) as other, bridge(exe, "--send", source) as tx:
        alternate, _ = publish(other, 129, 77, 87, source)
        selected, frame = publish(tx, 129, 77, 1, source)
        check(identity(alternate) != identity(selected), "same-name senders share an ID")
        discover(exe, source, [alternate, selected])
        with bridge(exe, "--receive", selected) as rx:
            receive(rx, frame)  # Must work without another publish.
            for seed, (w, h) in enumerate([(129, 77), (833, 467), (1920, 1080), (3840, 2160)], 2):
                receive(rx, publish(tx, w, h, seed)[1])
            tx.stdin.close()
            check(tx.wait(timeout=3) == 0, "sender did not retire")
            discover(exe, source, [alternate])
            for seed in range(6, 9):
                publish(other, 129, 77, seed)
                check(reply(rx, b"P")[0] == b"WAIT", "lost source switched to a namesake")
                time.sleep(0.1)
        _, frame = publish(other, 129, 77, 9)
        with bridge(exe, "--receive", alternate) as rx:
            receive(rx, frame)
    discover(exe, source, [])

    for mode, name, payload in [
        ("--send", "00", b""),
        ("--send", "ff", b""),
        ("--receive", source.hex(), b"P"),
        ("--send", source.hex(), struct.pack("<cII", b"S", 4097, 1)),
        ("--send", source.hex(), struct.pack("<cII", b"S", 4096, 2161)),
        ("--send", source.hex(), struct.pack("<cII", b"S", 2, 2) + b"x"),
    ]:
        proc = subprocess.run([exe, mode, name], input=payload, timeout=5,
                              stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        check(proc.returncode > 0 and proc.stdout.startswith(b"FAIL"), "bad input not rejected")
    print("PASS discovery, UUID selection, resize, disconnect, cleanup and invalid input")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("helper", type=Path, help="path to the voidcast-syphon executable")
    try:
        run(parser.parse_args().helper.resolve(strict=True))
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as exc:
        parser.exit(1, f"FAIL: {exc}\n")
