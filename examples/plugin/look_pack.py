#!/usr/bin/env python3
"""Offline, reproducible builder for this repository's look-v1 catalog (Python 3.9+)."""

import argparse
import hashlib
import io
import json
import re
import stat
import sys
import unicodedata
import zipfile
from pathlib import Path

MARKET = Path(__file__).resolve().parents[2] / "marketplace"
SHARED = ("id", "name", "version", "kind", "author", "license", "sha256")
INDEX_LIMIT = 1024 * 1024
JSON_LIMIT = 16 * 1024


def require(ok, message):
    if not ok:
        raise ValueError(message)


def digest(data):
    return hashlib.sha256(data).hexdigest()


def regular(path, directory=False):
    meta = path.lstat()
    is_expected = stat.S_ISDIR if directory else stat.S_ISREG
    require(is_expected(meta.st_mode) and not getattr(meta, "st_file_attributes", 0) & 0x400,
            f"{path}: expected an ordinary {'directory' if directory else 'file'}")


def read(path, limit):
    regular(path)
    with path.open("rb") as stream:
        data = stream.read(limit + 1)
    require(len(data) <= limit, f"{path}: larger than {limit} bytes")
    return data


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def decode(raw):
    require(b"\r" not in raw and raw.endswith(b"\n"), "use UTF-8 without BOM and LF line endings, including a final LF")
    return json.loads(raw.decode("utf-8"), object_pairs_hook=unique)


def fields(obj, keys):
    require(type(obj) is dict and obj.keys() == set(keys), f"expected exactly: {', '.join(keys)}")


def label(value, key, limit):
    require(type(value) is str and 0 < len(value) <= limit and value == value.strip()
            and all(c.isprintable() and unicodedata.category(c) != "Cf" for c in value),
            f"{key}: expected 1–{limit} printable characters without outer spaces")


def identifier(value):
    label(value, "id", 72)
    require(re.fullmatch(r"community\.[a-z][a-z0-9]*(?:-[a-z0-9]+)*", value),
            f"invalid ID {value!r}; use community.my-look")


def version(value):
    label(value, "version", 32)
    require(re.fullmatch(r"(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}", value),
            f"expected major.minor.patch, got {value!r}")
    return tuple(map(int, value.split(".")))


def validate_index(raw):
    index = decode(raw)
    fields(index, ("schema_version", "items"))
    items = index["items"]
    require(index["schema_version"] == "1" and type(items) is list and 1 <= len(items) <= 256,
            "expected index schema 1 with 1–256 items")
    by_id = {}
    for item in items:
        fields(item, (*SHARED, "profile", "min_studio", "preview", "source"))
        key = item["id"]
        identifier(key)
        require(key not in by_id, f"duplicate catalog ID: {key}")
        require(item["kind"] == "show-template" and item["profile"] == "look-v1",
                f"{key}: only show-template / look-v1 is listed here")
        version(item["version"])
        require(version(item["min_studio"]) >= (0, 3, 0), f"{key}: minimum supported Studio is 0.3.0")
        for field, limit in (("name", 64), ("author", 48), ("license", 160), ("source", 320)):
            label(item[field], f"{key}.{field}", limit)
        fields(item["preview"], ("en", "zh-CN"))
        for language, text in item["preview"].items():
            label(text, f"{key}.preview.{language}", 160)
        require(type(item["sha256"]) is str and re.fullmatch("[0-9a-f]{64}", item["sha256"]),
                f"{key}: expected a lowercase SHA-256")
        by_id[key] = item
    require(list(by_id) == sorted(by_id), "sort items by ID")
    return by_id


def check_versions(current, previous):
    for key in current.keys() & previous.keys():
        now, before = current[key], previous[key]
        changed = any(now[k] != before[k] for k in SHARED if k != "version")
        new, old = version(now["version"]), version(before["version"])
        require(new > old or (new == old and not changed), f"{key}: bump the package version")


def validate_payload(payload):
    fields(payload, ("profile", "content"))
    require(payload["profile"] == "look-v1", "expected look-v1")
    look = payload["content"]
    fields(look, ("version", "name", "author", "tags", "bpm", "layers"))
    require(type(look["version"]) is int and look["version"] == 1, "expected Look version 1")
    label(look["name"], "name", 64)
    label(look["author"], "author", 48)
    tags = look["tags"]
    require(type(tags) is list and len(tags) <= 8, "expected up to 8 tags")
    for tag in tags:
        label(tag, "tag", 24)
    bpm = look["bpm"]
    require(type(bpm) in (float, int) and 40 <= bpm <= 240, "expected 40–240 BPM")
    layers = look["layers"]
    require(type(layers) is list and len(layers) == 4 and layers.count(None) < 4
            and all(x is None or (type(x) is int and 0 <= x < 12) for x in layers),
            "expected four layers, each null or a generator ID 0–11, with at least one generator")
    return look


def validate_package(item, manifest, payload):
    fields(manifest, (*SHARED, "entry_point", "engine_api_min", "schema_version", "permissions"))
    require(manifest["schema_version"] == "1" and manifest["engine_api_min"] == "1"
            and manifest["entry_point"] == "payload.json", "expected schema 1, API 1 and payload.json")
    perms = manifest["permissions"]
    fields(perms, ("allow_network", "allow_filesystem"))
    require(all(v is False for v in perms.values()), "permissions must be false")
    for field in SHARED:
        require(manifest[field] == item[field], f"{field}: manifest and index disagree")
    require(digest(payload) == manifest["sha256"], "payload digest mismatch; check LF and run digest")
    look = validate_payload(decode(payload))
    for field in ("name", "author"):
        require(look[field] == item[field], f"{field}: Look and manifest disagree")


def pack(manifest, payload):
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", allowZip64=False) as archive:
        for name, data in (("manifest.json", manifest), ("payload.json", payload)):
            # Fixed DOS epoch, regular non-executable file, no compression or platform extras.
            info = zipfile.ZipInfo(name, (1980, 1, 1, 0, 0, 0))
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            archive.writestr(info, data, compress_type=zipfile.ZIP_STORED)
    return buf.getvalue()


def layout(folder, expected):
    regular(folder, directory=True)
    names = {path.name for path in folder.iterdir()}
    if "README.md" in names:
        read(folder / "README.md", 64 * 1024).decode("utf-8")
        names.remove("README.md")
    require(names == expected, f"{folder}: missing or unexpected entries: {sorted(names ^ expected)}")


def catalog(folder):
    regular(folder, directory=True)
    index = read(folder / "index.json", INDEX_LIMIT)
    items = validate_index(index)
    layout(folder, {"index.json", *items})
    bundles = {}
    for key, item in items.items():
        try:
            path = folder / key
            layout(path, {"manifest.json", "payload.json"})
            manifest = read(path / "manifest.json", JSON_LIMIT)
            payload = read(path / "payload.json", JSON_LIMIT)
            validate_package(item, decode(manifest), payload)
            bundles[key] = pack(manifest, payload)
        except (ValueError, RecursionError) as exc:
            raise ValueError(f"{key}: {exc}") from exc
    return index, items, bundles


def output_file(path, data):
    require(MARKET not in path.resolve().parents, "keep build output outside marketplace/")
    with path.open("xb") as stream:
        stream.write(data)


def release(folder, index, items, bundles):
    require(MARKET not in (folder.resolve(), *folder.resolve().parents), "choose a separate output directory")
    folder.mkdir(parents=True, exist_ok=True)
    regular(folder, directory=True)
    require(not any(folder.iterdir()), f"{folder}: expected an empty output directory")
    files = {f"{key}-{items[key]['version']}.voidpkg": blob for key, blob in bundles.items()}
    files["index.json"] = index
    for name, blob in files.items():
        output_file(folder / name, blob)
    sums = "".join(f"{digest(blob)}  {name}\n" for name, blob in sorted(files.items()))
    output_file(folder / "SHA256SUMS", sums.encode("ascii"))


def verify_bundle(path, bundles):
    # A release check, not a general ZIP reader. Never open or extract untrusted members.
    data = read(path, 2 * 1024 * 1024)
    for key, blob in bundles.items():
        if blob == data:
            return key
    raise ValueError(f"{path}: not a byte-for-byte match for a package from this checkout")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="action", required=True)
    sub.add_parser("list", help="show the checked catalog")
    sub.add_parser("test", help="run offline regression checks")
    check = sub.add_parser("check", help="validate all sources and optionally compare a built package")
    check.add_argument("package", nargs="?", type=Path)
    check.add_argument("--previous", type=Path, help="check version bumps against an earlier index")
    sub.add_parser("digest", help="hash a draft payload before updating the index").add_argument("id")
    build = sub.add_parser("build", help="write one package to a new file")
    build.add_argument("id")
    build.add_argument("output", type=Path)
    sub.add_parser("release", help="write all packages, index and SHA256SUMS").add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.action == "digest":
        identifier(args.id)
        regular(MARKET, directory=True)
        regular(MARKET / args.id, directory=True)
        payload = read(MARKET / args.id / "payload.json", JSON_LIMIT)
        validate_payload(decode(payload))
        print(digest(payload))
        return
    index, items, bundles = catalog(MARKET)
    if args.action == "list":
        for key, item in items.items():
            print(f"{key}  {item['name']}  {item['version']}  Studio >= {item['min_studio']}  {item['license']}")
    elif args.action == "check":
        if args.previous:
            check_versions(items, validate_index(read(args.previous, INDEX_LIMIT)))
        if args.package:
            print("Matched:", verify_bundle(args.package, bundles))
        print(f"Checked {len(items)} Looks.")
    elif args.action == "build":
        require(args.id in items, "unknown package ID; see list")
        require(args.output.suffix == ".voidpkg", "expected an output filename ending in .voidpkg")
        output_file(args.output, bundles[args.id])
        print(f"{digest(bundles[args.id])}  {args.output}")
    elif args.action == "release":
        release(args.directory, index, items, bundles)
        print(f"Released {len(items)} Looks to {args.directory}")
    elif args.action == "test":
        self_test(index, items, bundles)


def self_test(index, items, bundles):
    import tempfile

    def rejects(fn, *args):
        try:
            fn(*args)
        except (ValueError, FileExistsError):
            return
        raise AssertionError(f"{fn.__name__} accepted invalid input")

    key = next(iter(items))
    item = items[key]
    folder = MARKET / key
    payload = read(folder / "payload.json", JSON_LIMIT)
    manifest = decode(read(folder / "manifest.json", JSON_LIMIT))
    look = decode(payload)["content"]
    rejects(decode, b'{"a":1,"a":2}\n')
    rejects(identifier, "../example")
    duplicate = {"schema_version": "1", "items": [item, item]}
    rejects(validate_index, (json.dumps(duplicate) + "\n").encode())
    rejects(check_versions, {key: dict(item, name="Changed" + item["name"])}, items)
    rejects(validate_package, item, manifest, payload + b"\n")
    rejects(validate_package, item, dict(manifest, id="community.different-" + key.split(".")[1]), payload)
    grants = dict(manifest["permissions"], allow_network=True)
    rejects(validate_package, item, dict(manifest, permissions=grants), payload)
    for changes in ({"layers": [None] * 4}, {"layers": [True, 1, 2, 3]}, {"layers": [12, 1, 2, 3]},
                    {"bpm": float("nan")}, {"version": True}, {"name": "a\u202eb"}, {"extra": 0}):
        rejects(validate_payload, {"profile": "look-v1", "content": dict(look, **changes)})
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "dist"
        release(out, index, items, bundles)
        rejects(release, out, index, items, bundles)
        rejects(output_file, out / "index.json", index)
        rejects(verify_bundle, out / "index.json", bundles)
        fresh = catalog(MARKET)[2]
        for name, owner in items.items():
            path = out / f"{name}-{owner['version']}.voidpkg"
            require(verify_bundle(path, fresh) == name, "non-reproducible package")
            with zipfile.ZipFile(path) as archive:
                require(archive.namelist() == ["manifest.json", "payload.json"], "unexpected ZIP layout")
                validate_package(owner, decode(archive.read("manifest.json")), archive.read("payload.json"))
        for line in (out / "SHA256SUMS").read_text("ascii").splitlines():
            checksum, filename = line.split("  ")
            require(digest((out / filename).read_bytes()) == checksum, "release digest mismatch")
    print(f"Passed catalog, rejection, reproducibility and release checks for {len(items)} Looks.")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, RecursionError) as error:
        sys.exit(f"look_pack: {error}")
