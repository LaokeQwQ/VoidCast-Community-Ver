#!/usr/bin/env python3
"""Check Studio's source catalogs without running a build or opening a profile."""
import argparse
import json
import re
import sys
from collections import defaultdict
from pathlib import Path

LOCALES = ("zh-CN", "en-US")
TABLES = {"desk.json", "fx.json", "sources.json"}


def unique(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError(f"duplicate JSON key {key!r}")
        result[key] = value
    return result


def read(path):
    try:
        data = json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)
        if not isinstance(data, dict) or data.get("schema") != 1:
            raise ValueError("expected an object with schema 1")
        return data
    except ValueError as exc:
        raise ValueError(f"{path}: {exc}") from exc


def match_keys(expected, found, where):
    missing = sorted(set(expected) - set(found))
    extra = sorted(set(found) - set(expected))
    if missing or extra:
        raise ValueError(f"{where}: missing {missing[:8]}, unexpected {extra[:8]}")


def index(rows, field, where):
    result = {}
    for row in rows:
        key = row[field] if field else row
        if key in result:
            raise ValueError(f"{where}: duplicate identifier {key!r}")
        result[key] = row
    return result


def compare(left, right, path):
    """Compare shape, not spelling or the number of localized search aliases."""
    if type(left) is not type(right):
        raise ValueError(f"{path}: different types")
    if isinstance(left, dict):
        match_keys(left, right, path)
        for key in left:
            compare(left[key], right[key], f"{path}.{key}")
    elif isinstance(left, list):
        if len(left) != len(right):
            raise ValueError(f"{path}: different list sizes")
        for i, (a, b) in enumerate(zip(left, right)):
            compare(a, b, f"{path}[{i}]")
    elif isinstance(left, str):
        if bool(left.strip()) != bool(right.strip()):
            raise ValueError(f"{path}: one translation is empty")
    elif left != right:
        raise ValueError(f"{path}: non-text values differ")


def check_table(name, catalog, pair):
    if name == "desk.json":
        if not all(isinstance(d.get("strings"), dict) and d["strings"] for d in pair):
            raise ValueError(f"{name}: expected a non-empty strings table")
        compare(*pair, name)
        return
    spec = read(catalog / name)
    sources = name == "sources.json"
    if sources:
        for locale, doc in zip(LOCALES, pair):
            if doc.get("locale") != locale:
                raise ValueError(f"{name}: expected locale {locale}")
    sections = {"rows": spec["rows"]} if sources else {
        "groups": spec["groups"], "effects": spec["effects"],
        "presets": spec["presets"], "drums": spec["drums"]["pads"],
    }
    compare(*[{k: v for k, v in doc.items() if k not in sections} for doc in pair], name)
    for section, rows in sections.items():
        path = f"{name}.{section}"
        field = "id" if sources else "key"
        expected = index(rows, None if section == "groups" else field, path)
        if section == "effects":
            match_keys(expected, index(spec["order"], None, "fx.order"), "fx.order")
        localized = []
        for lang, doc in zip(LOCALES, pair):
            table = index(doc[section], field, f"{lang}/{path}")
            match_keys(expected, table, f"{lang}/{path}")
            # An inline abbreviation is optional per language.
            localized.append({key: {k: v for k, v in row.items() if k not in ("inline", "aliases")}
                              for key, row in table.items()})
        compare(*localized, path)


def load_keys(catalog):
    zh, en = [set(p.name for p in (catalog / tag).glob("*.json")) for tag in LOCALES]
    match_keys(zh, en, "en-US vs zh-CN")
    missing = (TABLES | {"studio.json"}) - zh
    if missing:
        raise ValueError(f"missing catalog files: {sorted(missing)}")
    keys = {}
    for name in sorted(zh):
        pair = [read(catalog / language / name) for language in LOCALES]
        if name in TABLES:
            check_table(name, catalog, pair)
            continue
        for lang, doc in zip(LOCALES, pair):
            match_keys({"schema", "text", "format"}, doc, f"{lang}/{name}")
        for kind in ("text", "format"):
            a, b = [doc[kind] for doc in pair]
            if not isinstance(a, dict) or not isinstance(b, dict):
                raise ValueError(f"{name}.{kind}: expected objects")
            match_keys(a, b, f"{name}.{kind}, en-US vs zh-CN")
            if kind == "text" and not a:
                raise ValueError(f"{name}: empty text catalog")
            for key in a:
                if key in keys:
                    raise ValueError(f"{name}.{kind}: {key} also in {keys[key][0]}.{keys[key][1]}")
                if any(not isinstance(value, str) or not value.strip() for value in (a[key], b[key])):
                    raise ValueError(f"{name}.{kind}: empty or invalid text at {key}")
                keys[key] = name, kind
    return keys


# Only fully qualified uses are supported. Mask comments and literals so a
# commented-out call or a code example in a prompt cannot keep a dead ID alive.
SKIP = re.compile(
    r'//[^\n]*|/\*|r(?P<fence>#{0,255})".*?"(?P=fence)|'
    r"'(?:\\.|[^'\\\n])'" r'|"(?:[^"\\]|\\.)*"', re.S
)
BLOCK = re.compile(r"/\*|\*/")
REF = re.compile(r"\bcrate\s*::\s*msg\s*::\s*(\w+)\s*::\s*(\w+)(\s*!(?!=))?")
TEST = re.compile(r"#\s*\[\s*cfg\s*\(\s*test\s*\)\s*\]\s*mod\s+\w+\s*\{")
UI = re.compile(r"\b(?:tr|t|flash|label|heading|body_text|hint|tooltip|title|placeholder|child|button)"
                r"\s*\(\s*(?:format!\(\s*)?$")


def rust_code(text, spots=None):
    chunks, start = [], 0
    boundary = TEST.search(text) if spots is not None else None
    while token := SKIP.search(text, start):
        i, end = token.span()
        chunks.append(text[start:i])
        if token[0] == "/*":
            depth = 1
            while depth:
                mark = BLOCK.search(text, end)
                if not mark:
                    raise ValueError("unterminated Rust block comment")
                depth += 1 if mark[0] == "/*" else -1
                end = mark.end()
        elif (spots is not None and (not boundary or i < boundary.start())
              and token[0].startswith('"') and re.search(r"[\u3400-\u9fff]{2}", token[0])
              and UI.search(text[max(0, i - 80):i])):
            spots.append(1 + text.count("\n", 0, i))
        chunks.append(" " + "\n" * text.count("\n", i, end))
        start = end
    return "".join(chunks) + text[start:]


def check(root, report):
    studio = root / "crates" / "voidcast-studio"
    keys = load_keys(studio / "catalog")
    used, spots = set(), defaultdict(list)
    calls = 0
    for path in sorted((studio / "src").rglob("*.rs")):
        rel = path.relative_to(studio).as_posix()
        review = report and rel.startswith("src/gpui_app") and "test" not in rel
        code = rust_code(path.read_text(encoding="utf-8"), spots[rel] if review else None)
        for ref in REF.finditer(code):
            key = f"{ref[1]}.{ref[2]}"
            kind = "format" if ref[3] else "text"
            if key not in keys or keys[key][1] != kind:
                line = code.count("\n", 0, ref.start()) + 1
                raise ValueError(f"{rel}:{line}: expected {kind} key {key}")
            used.add(key)
            calls += 1
    unused = sorted(keys.keys() - used)
    if unused:
        raise ValueError(f"unused messages ({len(unused)}): {', '.join(unused[:10])}")
    print(f"Catalog OK: {len(keys)} messages, {calls} direct call sites, {', '.join(LOCALES)}")
    if report:
        print("Review only: direct CJK literals in common UI calls (heuristic; not a coverage figure)")
        for path, lines in sorted(spots.items(), key=lambda item: -len(item[1]))[:10]:
            if lines:
                print(f"  {len(lines):4}  {path}:{', '.join(map(str, lines[:5]))}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=Path(__file__).resolve().parents[1],
                        help="repository containing crates/voidcast-studio")
    parser.add_argument("--report", action="store_true", help="show potential untranslated UI literals")
    args = parser.parse_args()
    try:
        check(args.root, args.report)
    except (ValueError, KeyError, TypeError, OSError) as exc:
        print(f"Catalog check failed: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
