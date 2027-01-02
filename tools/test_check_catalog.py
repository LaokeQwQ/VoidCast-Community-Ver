"""Regression tests for the standalone Studio catalog checker (no build needed)."""
import runpy
import unittest
from pathlib import Path


LINT = runpy.run_path(str(Path(__file__).with_name("check-catalog.py")))
KEYS = {
    key: ("sample.json", kind)
    for kind, names in (
        ("text", ["desk.RESET", "inputs.RESET", "desk.OPEN", "desk.CLOSE", "tools.OPEN"]),
        ("format", ["desk.TITLE", "tools.TITLE"]),
    )
    for key in names
}


def references(**files):
    refs = LINT["RustReferences"](KEYS)
    for name, code in files.items():
        refs.add(f"src/{name}.rs", LINT["rust_code"](code))
    return refs.check()


class CatalogTests(unittest.TestCase):
    def test_imports_renames_and_unused_imports(self):
        self.assertEqual(references(ui="""
            use crate::{msg::{self as message, desk::{self as d, RESET, TITLE as heading,
                CLOSE as unused}, inputs as i}, something::Else};
            let a = (d::OPEN.1, RESET, message::inputs::RESET.0, i::RESET);
            heading!(english, 3);
        """), ({"desk.OPEN", "desk.RESET", "inputs.RESET", "desk.TITLE"}, 5))

    def test_super_glob_and_named_imports_are_lexical(self):
        files = {
            "app/grid/panel": "use super::*; let _ = m::RESET;",
            "app/grid": "use super::labels as m;",
            "app/sidebar": "let _ = labels::OPEN; use super::labels;",
            "app/tools": "use super::*; use crate::msg::tools as labels; labels::TITLE!(true);",
            "app/mod": "use crate::msg::desk as labels; mod sidebar; mod grid; mod tools;",
            "app/other": "fn other() { let _ = labels::CLOSE; }",
        }
        self.assertEqual(references(**files), ({"desk.RESET", "desk.OPEN", "tools.TITLE"}, 3))

    def test_inline_modules_and_nested_blocks_do_not_leak(self):
        self.assertEqual(references(ui="""
            use crate::msg::desk as m;
            mod show { use super::*; fn name() { m::OPEN; } }
            mod hidden { fn name() { m::CLOSE; } }
            fn f() {
                { use crate::msg::tools as m; m::TITLE!(a); }
                m::RESET;
                use crate::msg::inputs as m;
            }
            fn after() { m::RESET; }
        """), ({"desk.OPEN", "inputs.RESET", "tools.TITLE", "desk.RESET"}, 4))

    def test_direct_key_globs_and_reexports(self):
        self.assertEqual(references(**{
            "common": "pub use crate::msg::desk::{TITLE as title, OPEN as label};",
            "ui": "use crate::common::*; use crate::msg::inputs::*; title!(false); label; RESET;",
            "misc": "let _ = (RESET, label); Other::OPEN; o.RESET;",
        }), ({"desk.TITLE", "desk.OPEN", "inputs.RESET"}, 3))

    def test_macros_only_record_mapped_arguments(self):
        self.assertEqual(references(ui="""
            use crate::msg::{self, desk};
            macro_rules! choices {
                ($kind:ident, $n:literal, $($name:ident => $label:ident),+ $(,)?) => {
                    $(msg::get(en, desk::$label);)+
                }
            }
            macro_rules! note { ($msg:ident) => { $crate::msg::tools::$msg!(en); } }
            choices!(OPEN, 2, CLOSE => RESET, RESET => OPEN,);
            note!(TITLE);
        """), ({"desk.RESET", "desk.OPEN", "tools.TITLE"}, 3))

    def test_unknown_and_mistyped_are_still_errors(self):
        cases = (
            ("crate::msg::desk::MISSING", "text key desk.MISSING"),
            ("use crate::msg::inputs as m; m::OPEN", "text key inputs.OPEN"),
            ("use crate::msg::desk as d; d::RESET!(a)", "format key desk.RESET"),
            ("use crate::msg::desk::TITLE as key; key", "text key desk.TITLE"),
            ("macro_rules! f { ($k:ident) => { crate::msg::tools::$k } } f!(BAD);",
             "text key tools.BAD"),
        )
        for code, error in cases:
            with self.subTest(code=code), self.assertRaisesRegex(ValueError, "ui.rs:2: expected " + error):
                references(ui="\n" + code)

    def test_comments_literals_and_similarly_named_identifiers_are_not_uses(self):
        self.assertEqual(references(ui=r"""
            // use crate::msg::inputs as m;
            /* crate::msg::tools::TITLE!(en); /* crate::msg::desk::RESET */ */
            const RAW: &str = r##"crate::msg::tools::OPEN"##;
            let _ = (m::RESET, unrelated::RESET, Thing::CLOSE);
            use crate::msg::desk as d;
            let _ = "d::OPEN";
            d::RESET != 0;
        """), ({"desk.RESET"}, 1))


if __name__ == "__main__":
    unittest.main()
