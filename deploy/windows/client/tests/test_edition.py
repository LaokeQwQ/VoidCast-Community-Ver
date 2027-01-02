"""Client packaging checks without a Windows SDK or a running installer."""

import contextlib
import importlib.util
import io
from pathlib import Path
import unittest
from unittest.mock import call, patch

spec = importlib.util.spec_from_file_location("windows_client", Path(__file__).parents[1] / "build.py")
build = importlib.util.module_from_spec(spec)
spec.loader.exec_module(build)


class EditionTests(unittest.TestCase):
    def test_exact_staged_transfer_format(self):
        helper = Path("Client/Runtime/voidcast-transfer.exe")
        with patch.object(build, "invoke", return_value=b"v2:ML-DSA-65\n") as probe:
            build.verify_transfer(helper)
            probe.assert_called_once_with(helper, "--print-format", cwd=helper.parent, capture=True)
            for stale in (b"", b"v1", b"v2:ML-DSA-44"):
                probe.return_value = stale
                with self.assertRaisesRegex(ValueError, "ML-DSA-65"):
                    build.verify_transfer(helper)

    base = ["--studio=s", "--media=m", "--notices=n", "--wix=w", "--out=o"]

    def test_variant_does_not_depend_on_qa_install_location(self):
        for flags in ([], ["--edition=Community"]):
            for qa in ([], ["--test-root=vc-test-qa"]):
                with self.subTest(flags=flags, qa=qa):
                    options = build.parse_options(self.base + flags + qa)
                    self.assertEqual(options.edition, "Community")
                    self.assertEqual(options.variant, "community")
                    self.assertEqual(options.app_name, "VoidCast Community.exe")
                    self.assertEqual(bool(options.test_root), bool(qa))

    def test_rejects_other_editions_and_invalid_test_roots(self):
        for flag in ("--edition=Other", "--test-root=vc-test-", "--test-root=not-qa",
                     "--test-root=vc-test-foo[bar]"):
            with self.subTest(flag=flag), contextlib.redirect_stderr(io.StringIO()), \
                    self.assertRaises(SystemExit) as exc:
                build.parse_options(self.base + [flag])
            self.assertEqual(exc.exception.code, 2)

    def test_rejects_wrong_manifest_before_staging_or_probing(self):
        options = build.parse_options(self.base)
        manifest = {"schema": 2, "architecture": "x64", "platform": "windows",
                    "product": "Other", "audio_backends": build.AUDIO_BACKENDS,
                    "components": {"go": True, "spout": True}}
        with patch.object(Path, "read_text", return_value=build.json.dumps(manifest)), \
                patch.object(build, "copy") as copy, patch.object(build, "invoke") as invoke, \
                self.assertRaisesRegex(ValueError, "Community package"):
            build.stage(options, Path("Client"))
        copy.assert_not_called()
        invoke.assert_not_called()

    def test_only_matching_staged_edition_passes(self):
        app = Path("Client/VoidCast Community.exe")
        for actual in ("community", "other", "", "other\ncommunity"):
            with self.subTest(actual=actual), \
                    patch.object(build, "pe_subsystem", return_value=2), \
                    patch.object(build, "invoke", side_effect=[
                        (actual + "\r\n").encode(),
                        b"dshow,wasapi,system-output,app-output\r\n"]) as invoke:
                accepted = actual == "community"
                with contextlib.nullcontext() if accepted else self.assertRaisesRegex(
                        ValueError, "Wrong Studio edition"):
                    build.verify_studio(app)
                probes = [call(app, "--edition", cwd=app.parent, capture=True)]
                if accepted:
                    probes.append(call(app, "--audio-backends", cwd=app.parent, capture=True))
                self.assertEqual(invoke.call_args_list, probes)

    def test_matching_edition_still_requires_matching_audio(self):
        with patch.object(build, "pe_subsystem", return_value=2), \
                patch.object(build, "invoke", side_effect=[b"community", b"wasapi"]), \
                self.assertRaisesRegex(ValueError, "Wrong Studio audio"):
            build.verify_studio(Path("Client/VoidCast Community.exe"))

    def test_console_binary_is_never_probed(self):
        with patch.object(build, "pe_subsystem", return_value=3), \
                patch.object(build, "invoke") as invoke, \
                self.assertRaisesRegex(ValueError, "GUI application"):
            build.verify_studio(Path("Client/VoidCast Community.exe"))
        invoke.assert_not_called()

    def test_upgrade_identity_and_shell_folders_are_isolated(self):
        families = set()
        for flags in ([], ["--test-root=vc-test-a"], ["--test-root=vc-test-b"]):
            options = build.parse_options(self.base + flags)
            xml, code, family = build.author(options, Path("Client"), "0.3.0", [options.app_name])
            _, newer, same = build.author(options, Path("Client"), "0.3.1", [options.app_name])
            self.assertNotEqual(newer, code)
            self.assertEqual(same, family)
            self.assertNotIn(family, families)
            families.add(family)
            root = build.XML.fromstring(xml)
            props = {p.get("Id"): p.get("Value") for p in root.findall(".//{*}Property")}
            self.assertEqual((props["VCDESKTOP"], props["VCSTARTUP"]), ("1", "0"))
            links = {s.get("Id"): s for s in root.findall(".//{*}Shortcut")}
            self.assertEqual(set(links), {"MenuLaunch", "DesktopLaunch", "StartupLaunch",
                                          "Practice0", "Practice1", "QuickStart"})
            for key, link in links.items():
                target = "使用指南.txt" if key == "QuickStart" else "VoidCast Community.exe"
                self.assertEqual(link.get("Target"), "[INSTALLDIR]" + target)
            reg = {v.get("Key") for v in root.findall(".//{*}RegistryValue")}
            if options.test_root:
                suffix = build.identifier("", str(options.test_root))
                self.assertEqual(reg, {r"Software\VoidCast.Community.Test." + suffix})
                self.assertEqual(props["VCTESTROOT"], str(options.test_root))
                self.assertEqual(links["DesktopLaunch"].get("Directory"), "TestDesktop")
                self.assertEqual(links["StartupLaunch"].get("Directory"), "TestStartup")
                dirs = {d.get("Id") for d in root.findall(".//{*}Directory")}
                self.assertTrue({"DesktopFolder", "StartupFolder", "ProgramMenuFolder"}.isdisjoint(dirs))
            else:
                self.assertEqual(family, build.guid("VoidCast.Community"))
                self.assertEqual(reg, {r"Software\VoidCast\Install\Community"})
                self.assertNotIn("VCTESTROOT", props)
                self.assertEqual(links["DesktopLaunch"].get("Directory"), "DesktopFolder")
                self.assertEqual(links["StartupLaunch"].get("Directory"), "StartupFolder")


if __name__ == "__main__":
    unittest.main()
