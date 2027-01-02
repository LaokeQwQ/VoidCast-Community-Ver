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


SKIP = re.compile(
    r'//[^\n]*|/\*|r(?P<fence>#{0,255})".*?"(?P=fence)|'
    r"'(?:\\.|[^'\\\n])'" r'|"(?:[^"\\]|\\.)*"', re.S
)
BLOCK = re.compile(r"/\*|\*/")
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
        chunks.append((" " if token[0].startswith(("//", "/*")) else "◊") + "\n" * text.count("\n", i, end))
        start = end
    return "".join(chunks) + text[start:]


# This is a source lint, not a Rust front end. Resolve only paths with a
# provable chain of imports back to crate::msg. E.g. a random enum's RESET
# must never keep either desk.RESET or inputs.RESET alive.
USE_OR_BLOCK = re.compile(
    r"\buse\s+(?P<tree>[\w\s:,*{}]+);|\bmod\s+(?P<mod>\w+)\s*(?P<end>[;{])|[{}]"
)
PATH = re.compile(r"\b(?:\w+\s*::\s*)+\$?\w+")
TOKEN = re.compile(r"\w+|::|=>|\S")
MACRO = re.compile(r"\bmacro_rules\s*!\s*(\w+)\s*\{")
BANG = re.compile(r"\s*!(?!=)")
INVOCATION = re.compile(r"\b(\w+)\s*!\s*[({\[]")
GROUP = {"(": ")", "[": "]", "{": "}"}


def imports(tree):
    """Flatten a Rust use tree into (local binding, path) pairs."""
    tokens = TOKEN.findall(tree)
    pos = 0

    def take(value):
        nonlocal pos
        if pos >= len(tokens) or tokens[pos] != value:
            return False
        pos += 1
        return True

    def branch(base):
        nonlocal pos
        path = list(base)
        take("::")
        while True:
            if take("{"):
                while not take("}"):
                    yield from branch(path)
                    take(",")
                return
            if take("*"):
                yield "*", tuple(path)
                return
            name = tokens[pos]
            pos += 1
            if name != "self" or not path:
                path.append(name)
            if not take("::"):
                break
        if take("as"):
            name = tokens[pos]
            pos += 1
        elif name == "self":
            name = path[-1]
        if name != "_":
            yield name, tuple(path)

    try:
        yield from branch([])
    except IndexError as exc:
        raise ValueError(f"invalid Rust import: {tree}") from exc


def end_group(code, start):
    close = [GROUP[code[start]]]
    for i in range(start + 1, len(code)):
        if code[i] in GROUP:
            close.append(GROUP[code[i]])
        elif code[i] == close[-1]:
            close.pop()
            if not close:
                return i
    raise ValueError("unterminated Rust token group")


class Scope:
    def __init__(self, parent=None, module=True):
        self.parent = parent
        self.module = self if module else parent.module
        self.children = {}
        self.named = defaultdict(list)
        self.globs = []
        self.macros = {}

    def child(self, name):
        if name not in self.children:
            self.children[name] = Scope(self)
        return self.children[name]


def scopes(source, module):
    """Collect imports before resolving uses, including use items inside functions."""
    # Most braces (e.g. struct literals) do not need their own scope.
    # Discover the few blocks declaring imports before walking them, so a
    # local 'use' shadows the parent over its whole block, not just below it.
    starts, nested = [], set()
    for event in USE_OR_BLOCK.finditer(source):
        if event["tree"] is not None:
            if starts:
                nested.add(starts[-1])
        elif event[0].endswith("{"):
            starts.append(event.start())
        elif event[0] == "}" and starts:
            starts.pop()

    parts, stack = [], []
    current = module
    start = 0
    for event in USE_OR_BLOCK.finditer(source):
        tree, name, end = event.groups()
        if tree is not None:
            parts.append((start, event.start(), current))
            start = event.end()
            for alias, path in imports(tree):
                if alias == "*":
                    current.globs.append(path)
                else:
                    current.named[alias].append(path)
        elif event[0].endswith("{"):
            split = bool(name) or event.start() in nested
            stack.append(split)
            if split:
                parts.append((start, event.start(), current))
                current = current.child(name) if name else Scope(current, module=False)
                start = event.end()
        elif event[0] == "}" and stack and stack.pop():
            parts.append((start, event.start(), current))
            current = current.parent
            start = event.end()
    parts.append((start, len(source), current))
    return parts


def macro_pattern(pattern):
    """Recognize fixed arguments and a trailing flat $(... ),* or + group.

    The identifier forwarded to a catalog path must occupy the *same* place
    as the metavariable in the matcher. Other argument identifiers are not
    messages, even when spelled exactly like a key.
    """
    tokens = TOKEN.findall(pattern)

    def unit(items):
        fields = []
        while items:
            token = items.pop(0)
            if token == "$":
                if len(items) < 3 or items[1] != ":":
                    raise ValueError(f"unsupported message macro pattern: {pattern}")
                fields.append((items[0], items[2]))
                del items[:3]
            else:
                fields.append((None, token))
        return fields

    repeat = re.search(r"\$\s*\(([^()]*)\)\s*([,;]?)\s*([+*])", pattern)
    if repeat:
        prefix = unit(TOKEN.findall(pattern[:repeat.start()]))
        suffix = re.sub(r"\s", "", pattern[repeat.end():])
        if suffix not in ("", "$(,)?", "$(;)?"):
            raise ValueError(f"unsupported message macro pattern: {pattern}")
        return prefix, unit(TOKEN.findall(repeat[1])), repeat[2], repeat[3] == "+"
    return unit(tokens), [], "", False


def macro_args(pattern, body):
    prefix, repeat, separator, required = pattern
    tokens = list(TOKEN.finditer(body))
    result = defaultdict(list)
    pos = 0

    def consume(items):
        nonlocal pos
        for name, typ in items:
            if pos >= len(tokens):
                return False
            token = tokens[pos]
            pos += 1
            if name is None:
                if typ != token[0]:
                    return False
            elif typ == "ident" and not token[0].isidentifier():
                return False
            else:
                result[name].append((token[0], token.start()))
        return True

    if not consume(prefix):
        return None
    if repeat:
        if required and pos == len(tokens):
            return None
        while pos < len(tokens):
            if not consume(repeat):
                return None
            if separator and pos < len(tokens):
                if tokens[pos][0] != separator:
                    return None
                pos += 1
    return result if pos == len(tokens) else None


class RustReferences:
    def __init__(self, keys):
        self.keys = keys
        self.domains = {key.split(".", 1)[0] for key in keys}
        self.root = Scope()
        self.files = []
        self.cache = {}
        self.used = set()
        self.calls = 0
        self.bare = set()

    def add(self, rel, source):
        # Both a.rs and a/mod.rs declare a; ordinary child modules do not
        # inherit parent imports unless they explicitly import them.
        path = Path(rel).with_suffix("").parts[1:]
        if path in (("lib",), ("main",)) or path[-1] == "mod":
            path = path[:-1]
        module = self.root
        for component in path:
            module = module.child(component)
        parts = scopes(source, module)
        self.files.append((rel, source, parts))

    def resolve(self, scope, path):
        current = scope
        for name in path:
            if current is None:
                return None
            if isinstance(current, tuple):
                current += (name,)
            elif name == "crate":
                current = self.root
            elif name == "self":
                current = current.module
            elif name == "super":
                current = current.module.parent
            elif current is self.root and name == "msg":
                current = ()
            else:
                current = self.binding(current, name)
        return current

    def binding(self, scope, name):
        key = (scope, name)
        if key in self.cache:
            return self.cache[key]
        self.cache[key] = None  # recursive glob or re-export
        if name in scope.named:
            values = {self.resolve(scope, path) for path in scope.named[name]}
        elif name in scope.children:
            values = {scope.children[name]}
        else:
            values = set()
            for path in scope.globs:
                base = self.resolve(scope, path)
                if base == () and name not in self.domains:
                    continue
                if isinstance(base, tuple) and len(base) == 1 and f"{base[0]}.{name}" not in self.keys:
                    continue
                value = self.resolve(base, (name,))
                if value is not None:
                    values.add(value)
            if not values and scope.module is not scope:
                values.add(self.binding(scope.parent, name))
        if len(values) == 1:
            self.cache[key] = values.pop()
        return self.cache[key]

    def record(self, parts, macro, offset):
        key = ".".join(parts)
        kind = "format" if macro else "text"
        if key not in self.keys or self.keys[key][1] != kind:
            line = self.source.count("\n", 0, offset) + 1
            raise ValueError(f"{self.rel}:{line}: expected {kind} key {key}")
        self.used.add(key)
        self.calls += 1

    def definitions(self, code, scope):
        # Capture the label metavariable and its catalog at the definition,
        # not the invocation. A wrapper can use either an imported alias or
        # a fully qualified path. Non-catalog macro_rules! are ignored.
        for macro in MACRO.finditer(code):
            end = end_group(code, macro.end() - 1)
            arm = code[macro.end():end]
            if "::$" not in re.sub(r"\s", "", arm):
                continue
            for opening in re.finditer(r"(?:^|;)\s*\(", arm):
                close = end_group(arm, opening.end() - 1)
                arrow = re.match(r"\s*=>\s*([({\[])", arm[close + 1:])
                if not arrow:
                    continue
                start = close + arrow.end()
                output = arm[start + 1:end_group(arm, start)]
                labels = set()
                for ref in PATH.finditer(output):
                    path = tuple(re.split(r"\s*::\s*", ref[0]))
                    if path[-1].startswith("$"):
                        domain = self.resolve(scope, path[:-1])
                        if isinstance(domain, tuple) and len(domain) == 1:
                            labels.add((path[-1][1:], domain[0], is_macro(output, ref.end())))
                if labels:
                    matcher = macro_pattern(arm[opening.end():close])
                    scope.macros.setdefault(macro[1], []).append((matcher, labels))

    def wrappers(self, code, offset, scope):
        for call in INVOCATION.finditer(code):
            current = scope
            while current and call[1] not in current.macros:
                current = current.parent
            if not current:
                continue
            body = code[call.end():end_group(code, call.end() - 1)]
            for pattern, labels in current.macros[call[1]]:
                args = macro_args(pattern, body)
                if args is not None:
                    for param, domain, macro in labels:
                        for value, start in args[param]:
                            self.record((domain, value), macro, offset + call.end() + start)
                    break
            else:
                line = self.source.count("\n", 0, offset + call.start()) + 1
                raise ValueError(f"{self.rel}:{line}: unsupported arguments for {call[1]}!")

    def check(self):
        # Explicit key imports need not be used: count call sites, never the
        # 'use' statement itself. Restrict bare-name scanning to real imports.
        seen = set()
        for rel, source, parts in self.files:
            for start, end, scope in parts:
                if scope not in seen:
                    seen.add(scope)
                    for name in scope.named:
                        symbol = self.binding(scope, name)
                        if isinstance(symbol, tuple) and len(symbol) == 2:
                            self.bare.add(name)
                    for path in scope.globs:
                        base = self.resolve(scope, path)
                        if isinstance(base, tuple) and len(base) == 1:
                            self.bare.update(k.split(".")[1] for k in self.keys
                                             if k.startswith(base[0] + "."))
                if "macro_rules" in source[start:end]:
                    self.definitions(source[start:end], scope)
        bare = re.compile(r"\b(?:" + "|".join(map(re.escape, sorted(self.bare))) + r")\b") if self.bare else None
        for rel, source, parts in self.files:
            self.rel, self.source = rel, source
            for start, end, scope in parts:
                code = source[start:end]
                for ref in PATH.finditer(code):
                    path = tuple(re.split(r"\s*::\s*", ref[0]))
                    if path[-1].startswith("$"):
                        continue
                    value = self.resolve(scope, path)
                    if isinstance(value, tuple) and len(value) >= 2:
                        self.record(value[:2], is_macro(code, ref.end()), start + ref.start())
                if bare:
                    for ref in bare.finditer(code):
                        if code[:ref.start()].rstrip().endswith(("::", ".", "$")):
                            continue
                        value = self.binding(scope, ref[0])
                        if isinstance(value, tuple) and len(value) == 2:
                            self.record(value, is_macro(code, ref.end()), start + ref.start())
                if "!" in code:
                    self.wrappers(code, start, scope)
        return self.used, self.calls


def is_macro(code, end):
    return bool(BANG.match(code, end))


def check(root, report):
    studio = root / "crates" / "voidcast-studio"
    keys = load_keys(studio / "catalog")
    references = RustReferences(keys)
    spots = defaultdict(list)
    for path in sorted((studio / "src").rglob("*.rs")):
        rel = path.relative_to(studio).as_posix()
        review = report and rel.startswith("src/gpui_app") and "test" not in rel
        code = rust_code(path.read_text(encoding="utf-8"), spots[rel] if review else None)
        references.add(rel, code)
    used, calls = references.check()
    unused = sorted(keys.keys() - used)
    if unused:
        raise ValueError(f"unused messages ({len(unused)}): {', '.join(unused[:10])}")
    print(f"Catalog OK: {len(keys)} messages, {calls} resolved call sites, {', '.join(LOCALES)}")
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
