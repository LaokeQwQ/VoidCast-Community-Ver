"""Offline checks for the Mac packager. No vendor downloads or installer runs."""

import contextlib
import hashlib
import importlib.util
import io
import json
import os
import plistlib
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import call, patch

spec = importlib.util.spec_from_file_location("mac_package", Path(__file__).with_name("package.py"))
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class PackageTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.base = Path(temporary.name)
        self.contents = self.base / "模拟 Applications" / package.APP / "Contents"
        self.resources = self.contents / "Resources"
        self.resources.mkdir(parents=True)
        self.original = self.base / "Vendor Installer.pkg"
        payload = b"installer fixture"
        self.original.write_bytes(payload)
        self.installer = self.resources / "Runtime" / package.NDI_NAME
        self.enterContext(patch.object(package, "NDI_SIZE", len(payload)))
        self.enterContext(patch.object(package, "NDI_SHA256", hashlib.sha256(payload).hexdigest()))
        self.run_check = self.enterContext(patch.object(
            package, "run", return_value=(
                "   Status: signed by a developer certificate issued by Apple for distribution\n"
                "   Signed with a trusted timestamp on: 2026-11-17 20:15:34 +0000\n"
                f"   Certificate Chain:\n    1. {package.NDI_PUBLISHER}\n")))

    def test_busy_volume_retries_without_repeating_the_copy(self):
        busy = subprocess.CalledProcessError(16, "hdiutil")
        self.run_check.side_effect = [None, busy, busy, None]
        with patch.object(package.time, "sleep") as pause, package.package_directory(self.base) as tmp:
            with package.mounted_image(self.original, tmp) as mount:
                self.assertTrue(mount.is_dir())
            self.assertFalse(mount.exists())
        self.assertFalse(tmp.exists())
        self.assertEqual([p.args[0] for p in pause.call_args_list], [1, 2])
        commands = [c.args for c in self.run_check.call_args_list]
        self.assertEqual(commands[0], ("hdiutil", "attach", "-nobrowse", "-noautoopen", "-readonly",
                                       "-mountpoint", mount, self.original))
        self.assertEqual(commands[1:], [("hdiutil", "detach", mount)] * 3)

    def test_verification_failure_still_ejects(self):
        with self.assertRaisesRegex(RuntimeError, "invalid image"):
            with package.package_directory(self.base) as tmp:
                with package.mounted_image(self.original, tmp) as mount:
                    raise RuntimeError("invalid image")
        self.run_check.assert_called_with("hdiutil", "detach", mount)
        self.assertFalse(tmp.exists())

    def test_unreleased_volume_is_never_recursively_cleaned(self):
        for code, attempts in ((16, 5), (1, 1)):
            with self.subTest(code=code), contextlib.redirect_stderr(io.StringIO()):
                self.run_check.reset_mock()
                failed = subprocess.CalledProcessError(code, "hdiutil")
                self.run_check.side_effect = [None] + [failed] * attempts
                with patch.object(package.time, "sleep") as pause, self.assertRaises(
                        subprocess.CalledProcessError) as caught:
                    with package.package_directory(self.base) as tmp:
                        with package.mounted_image(self.original, tmp) as mount:
                            marker = mount / "keep"
                            marker.touch()
                self.assertIs(caught.exception, failed)
                self.assertEqual(pause.call_count, attempts - 1)
                self.assertEqual(self.run_check.call_count, attempts + 1)
                self.assertTrue(marker.is_file())

    def test_failed_attach_keeps_the_error_and_does_not_detach(self):
        self.run_check.side_effect = subprocess.CalledProcessError(1, "hdiutil")
        with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(subprocess.CalledProcessError):
            with package.package_directory(self.base) as tmp:
                with package.mounted_image(self.original, tmp):
                    self.fail("Unsuccessful attachment exposed a mount")
        self.assertTrue(tmp.exists())
        self.assertEqual(self.run_check.call_count, 1)

    def test_command_line_handles_native_builds_and_optional_runtime(self):
        for arch in ("arm64", "x86_64"):
            args = package.parse_options(["--community", f"--arch={arch}", "--ndi-runtime",
                                          str(self.original)])
            self.assertEqual(args.arch, arch)
            self.assertTrue(args.community)
            self.assertEqual(args.ndi_runtime, self.original)
        self.assertIsNone(package.parse_options([]).ndi_runtime)
        self.assertIsNone(package.parse_options([]).arch)
        for switches in (["--unknown-mode"], ["--arch=invalid"], ["--comm"]):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                package.parse_options(switches)
        self.run_check.assert_not_called()

    def test_native_architecture_and_disk_image_names(self):
        with patch.object(package.sys, "platform", "darwin"):
            for cpu in ("arm64", "x86_64"):
                with self.subTest(cpu=cpu), patch.object(package, "CPU", cpu):
                    self.assertEqual(package.target_arch(None), cpu)
                    self.assertEqual(package.target_arch(cpu), cpu)
                    self.assertEqual(package.image_name("1.2.3", cpu),
                                     f"VoidCast-Community-1.2.3-macOS-{cpu}.dmg")
            with patch.object(package, "CPU", "x86_64"), self.assertRaisesRegex(RuntimeError, "Cannot verify"):
                package.target_arch("arm64")
            with patch.object(package, "CPU", "unknown"), self.assertRaises(RuntimeError):
                package.target_arch(None)
        with patch.object(package.sys, "platform", "linux"), self.assertRaises(RuntimeError):
            package.target_arch("x86_64")
        self.run_check.assert_not_called()

    def test_intel_on_apple_silicon_requires_a_working_rosetta_process(self):
        with patch.object(package.sys, "platform", "darwin"), patch.object(package, "CPU", "arm64"):
            self.run_check.side_effect = [OSError("bad CPU type"),
                                          subprocess.CalledProcessError(1, "arch"),
                                          "arm64", "x86_64"]
            for _ in range(3):
                with self.assertRaisesRegex(RuntimeError, "Rosetta"):
                    package.target_arch("x86_64")
            self.assertEqual(package.target_arch("x86_64"), "x86_64")
            self.run_check.assert_called_with("/usr/bin/arch", "-x86_64", "/usr/bin/uname",
                                              "-m", quiet=True)

    def test_binary_must_match_only_the_requested_architecture_and_system_libraries(self):
        tool = self.base / "tool"
        with self.assertRaisesRegex(RuntimeError, "regular executable"):
            package.check_binary(tool, "arm64")
        tool.touch()
        for target, other in (("arm64", "x86_64"), ("x86_64", "arm64")):
            for wrong in (other, "arm64 x86_64"):
                self.run_check.side_effect = None
                self.run_check.return_value = wrong
                with self.assertRaisesRegex(RuntimeError, "architecture"):
                    package.check_binary(tool, target)
            self.run_check.side_effect = [target, "tool:"]
            with self.assertRaisesRegex(RuntimeError, "No system libraries"):
                package.check_binary(tool, target)
            self.run_check.side_effect = [target, "tool:\n  /opt/local/lib/bad.dylib"]
            with self.assertRaisesRegex(RuntimeError, "unexpected dependencies"):
                package.check_binary(tool, target)
            self.run_check.side_effect = [target, "tool:\n  /usr/lib/libSystem.B.dylib"]
            package.check_binary(tool, target)
            self.run_check.assert_called_with("xcrun", "otool", "-arch", target, "-L",
                                              tool, quiet=True)

    def test_intel_image_and_slice_report_use_target_not_packaging_python(self):
        self.enterContext(patch.object(package.sys, "platform", "darwin"))
        self.enterContext(patch.object(package.sys, "argv", ["package.py", "--arch=x86_64"]))
        self.enterContext(patch.object(package, "CPU", "arm64"))
        self.enterContext(patch.object(package, "DIST", self.base / "dist"))
        self.enterContext(patch.object(package, "studio_version", return_value="1.2.3"))
        self.run_check.return_value = "x86_64"
        checks = self.enterContext(patch.object(package, "check_binary"))
        assemble = self.enterContext(patch.object(package, "assemble"))
        verify = self.enterContext(patch.object(package, "verify", return_value={}))

        def image(tmp, app, version, target):
            path = tmp / package.image_name(version, target)
            path.write_bytes(b"fixture")
            return path

        self.enterContext(patch.object(package, "image", side_effect=image))
        checks.side_effect = [None] * (len(package.TOOLS) - 1) + [RuntimeError("mixed slices")]
        with self.assertRaisesRegex(RuntimeError, "mixed slices"):
            package.main()
        self.assertFalse(package.DIST.exists())
        assemble.assert_not_called()
        checks.reset_mock(side_effect=True)
        with contextlib.redirect_stdout(io.StringIO()):
            package.main()
        self.assertEqual(checks.call_args_list, [call(package.ROOT / path, "x86_64")
                                                for path in package.TOOLS.values()])
        self.assertEqual(assemble.call_args.args[-1], "x86_64")
        self.assertEqual(verify.call_args.args[-1], "x86_64")
        report = json.loads((package.DIST / "verification.json").read_text(encoding="utf-8"))
        self.assertEqual((report["arch"], report["slices"]), ("x86_64", ["x86_64"]))
        self.assertEqual(report["image"], "VoidCast-Community-1.2.3-macOS-x86_64.dmg")
        self.assertTrue((package.DIST / report["image"]).is_file())

    def test_version_and_bundle_identity_come_from_the_community_tree(self):
        manifest = self.base / "crates/voidcast-studio/Cargo.toml"
        manifest.parent.mkdir(parents=True)
        manifest.write_text('[package]\nversion = "1.2.3"\n', encoding="utf-8")
        metadata = package.info(package.studio_version(self.base))
        self.assertEqual(metadata["CFBundleVersion"], "1.2.3")
        self.assertEqual(metadata["CFBundleShortVersionString"], "1.2.3")
        self.assertEqual(metadata["CFBundleDisplayName"], "VoidCast Community")
        self.assertEqual(metadata["CFBundleIdentifier"], "io.voidcast.studio.community")
        self.assertEqual(package.APP, "VoidCast Community.app")
        self.assertEqual(package.DIST.name, "dist-community")
        self.assertEqual(package.TOOLS["voidcast-studio"],
                         "target/mac-community/release/voidcast-studio")
        self.assertEqual({key for key in metadata if key.endswith("UsageDescription")},
                         {"NSAudioCaptureUsageDescription", "NSMicrophoneUsageDescription",
                          "NSLocalNetworkUsageDescription"})

    def prepare_copy(self):
        self.bridge = self.enterContext(patch.object(package, "verify_syphon",
                                                     return_value={"version": package.syphon.VERSION}))
        version = "1.2.3"
        bins = self.contents / "MacOS"
        bins.mkdir()
        for name in package.TOOLS:
            (bins / name).touch()
        (self.contents / "Info.plist").write_bytes(plistlib.dumps(package.info(version)))
        for name in ("随拍光球", "潮汐练习室"):
            lesson = self.resources / "Lessons" / name
            lesson.mkdir(parents=True)
            (lesson / f"{name}.voidshow").touch()
        return version

    def test_drag_copy_checks_the_edition_and_only_the_expected_windows(self):
        version = self.prepare_copy()

        def run(*args, **kwargs):
            if args[1] == "--print-format":
                return media_format
            if args[1] == "--edition":
                return edition
            if args[1] == "--audio-backends":
                return "coreaudio,system-output,app-output"
            if args[1] == "--inspect-show":
                return json.dumps({"clips": [{"online": True}] * 13})
            if args[1] == "swift":
                self.assertEqual(args[2:], (package.HERE / "window.swift", self.contents.parent,
                                            self.base / "gui-settings"))
                return gui
            if args[1] in ("--self-test", "-version", "--verify"):
                return None
            self.fail(f"Unexpected probe: {args[1]}")

        self.run_check.side_effect = run
        with patch.dict(os.environ, {"GITHUB_ACTIONS": "true"}), \
                patch.object(package, "check_binary"), contextlib.redirect_stdout(io.StringIO()):
            media_format = "v1"
            with self.assertRaisesRegex(RuntimeError, "ML-DSA-65"):
                package.test_copy(self.contents.parent, self.base, version, False, package.CPU)
            media_format = "v2:ML-DSA-65"
            edition = "other"
            with self.assertRaisesRegex(RuntimeError, "Wrong Studio edition"):
                package.test_copy(self.contents.parent, self.base, version, False, package.CPU)
            edition = "community"
            for gui, count in (("NO_METAL", 0), ("WINDOW_OPEN", 2)):
                report = package.test_copy(self.contents.parent, self.base, version, False, package.CPU)
                self.assertEqual(report["native_window"], gui)
                self.assertEqual(report["smoke_test"], "direct")
                self.assertEqual(report["edition"], edition)
                self.assertEqual(len(report["practice_windows"]), count)
            gui = "unexpected"
            with self.assertRaisesRegex(RuntimeError, "Unexpected launch result"):
                package.test_copy(self.contents.parent, self.base, version, False, package.CPU)

    def test_intel_drag_copy_rechecks_all_architectures_before_translated_execution(self):
        version = self.prepare_copy()
        bins = self.contents / "MacOS"
        self.enterContext(patch.dict(os.environ, {"GITHUB_ACTIONS": "false"}))
        self.enterContext(patch.object(package, "CPU", "arm64"))
        checks = self.enterContext(patch.object(package, "check_binary"))
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))

        def verify():
            return package.test_copy(self.contents.parent, self.base, version, False, "x86_64")

        outsider = bins / "unknown"
        outsider.touch()
        with self.assertRaisesRegex(RuntimeError, "executable set"):
            verify()
        outsider.unlink()
        checks.side_effect = [None] * (len(package.TOOLS) - 1) + [RuntimeError("wrong slice")]
        with self.assertRaisesRegex(RuntimeError, "wrong slice"):
            verify()
        self.assertEqual([cmd.args[0] for cmd in self.run_check.call_args_list], ["codesign"] * 2)
        checks.reset_mock(side_effect=True)
        self.run_check.reset_mock()
        lesson = json.dumps({"clips": [{"online": True}] * 13})
        self.run_check.side_effect = [None, "v2:ML-DSA-65", None, None, "community", None,
                                      "coreaudio,system-output,app-output", lesson, lesson]
        report = verify()
        self.bridge.assert_called_once_with(self.contents, self.base, self.run_check.call_args.kwargs["env"], "x86_64")
        self.assertEqual(report["syphon"]["version"], package.syphon.VERSION)
        self.assertEqual(report["packager_arch"], "arm64")
        self.assertEqual(report["smoke_test"], "arch -x86_64")
        self.assertEqual(checks.call_args_list, [call(bins / name, "x86_64") for name in package.TOOLS])
        probes = self.run_check.call_args_list[1:]
        self.assertEqual([cmd.args[3] for cmd in probes], ["--print-format", "-version", "-version", "--edition",
                         "--self-test", "--audio-backends", "--inspect-show", "--inspect-show"])
        for cmd in probes:
            self.assertEqual(cmd.args[:2], ("/usr/bin/arch", "-x86_64"))
            self.assertEqual(cmd.args[2].parent, bins)
            self.assertEqual(cmd.kwargs["env"]["VOIDCAST_STUDIO_HOME"], str(self.base / "settings"))

    def test_offline_bundle_is_checked_after_drag_copy(self):
        package.bundle_ndi(self.resources, self.original)
        self.assertEqual(self.original.read_bytes(), self.installer.read_bytes())
        report = package.verify_ndi(self.contents, True)
        self.assertEqual(report["launch"], "manual")
        self.assertEqual(report["publisher"], package.NDI_PUBLISHER)
        self.assertEqual(self.run_check.call_count, 3)
        for call in self.run_check.call_args_list:
            self.assertEqual(call.args[:2], ("/usr/sbin/pkgutil", "--check-signature"))
        self.installer.write_bytes(b"x" * package.NDI_SIZE)
        with self.assertRaisesRegex(RuntimeError, "digest"):
            package.verify_ndi(self.contents, True)

    def test_unbundled_build_does_not_consult_pkgutil(self):
        package.bundle_ndi(self.resources, None)
        self.assertIsNone(package.verify_ndi(self.contents, False))
        self.run_check.assert_not_called()
        with self.assertRaisesRegex(RuntimeError, "installer set"):
            package.verify_ndi(self.contents, True)

    def test_rejects_modified_installer_before_signature_check(self):
        for payload in (b"", b"x" * package.NDI_SIZE):
            self.original.write_bytes(payload)
            with self.assertRaises(RuntimeError):
                package.bundle_ndi(self.resources, self.original)
        self.run_check.assert_not_called()
        self.assertFalse(self.installer.exists())

    def test_rejects_untrusted_or_unexpected_signer(self):
        self.run_check.return_value = f"1. Other\n   2. {package.NDI_PUBLISHER}"
        with self.assertRaisesRegex(RuntimeError, "publisher"):
            package.bundle_ndi(self.resources, self.original)
        self.run_check.return_value = f"Status: untrusted\n   1. {package.NDI_PUBLISHER}"
        with self.assertRaisesRegex(RuntimeError, "signature"):
            package.bundle_ndi(self.resources, self.original)
        self.run_check.side_effect = subprocess.CalledProcessError(1, "pkgutil")
        with self.assertRaises(subprocess.CalledProcessError):
            package.bundle_ndi(self.resources, self.original)
        self.assertFalse(self.installer.exists())

    def test_rejects_loose_runtime_or_extra_installer(self):
        package.bundle_ndi(self.resources, self.original)
        for item in ("libndi.dylib", "libndi.6.dylib", "other.pkg"):
            path = self.resources / item
            path.touch()
            with self.assertRaises(RuntimeError):
                package.verify_ndi(self.contents, True)
            path.unlink()


class SyphonTests(unittest.TestCase):
    def setUp(self):
        self.base = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.sdk = package.syphon

    def test_offline_archive_never_falls_back_to_network(self):
        archive = self.base / "Syphon Framework.tar.gz"
        data = b"source fixture"
        source = self.sdk
        with (patch.dict(os.environ, VOIDCAST_SYPHON_ARCHIVE=str(archive)),
              patch.object(source, "SIZE", len(data)),
              patch.object(source, "SHA256", hashlib.sha256(data).hexdigest()),
              patch.object(source.urllib.request, "urlopen") as download):
            with self.assertRaises(FileNotFoundError):
                source.archive()
            for damaged in (data[:-1], data + b"x", b"X" + data[1:]):
                archive.write_bytes(damaged)
                with self.assertRaisesRegex(ValueError, "SHA-256"):
                    source.archive()
            archive.write_bytes(data)
            self.assertEqual(source.archive(), data)
            download.assert_not_called()

    def test_download_only_caches_verified_data(self):
        data = b"archive fixture"
        sdk = self.sdk
        with (patch.dict(os.environ, VOIDCAST_SYPHON_ARCHIVE=""),
              patch.object(sdk, "ROOT", self.base), patch.object(sdk, "SIZE", len(data)),
              patch.object(sdk, "SHA256", hashlib.sha256(data).hexdigest()),
              patch.object(sdk.urllib.request, "urlopen", side_effect=[
                  io.BytesIO(data[:-1]), io.BytesIO(data)]) as download):
            with self.assertRaises(ValueError):
                sdk.archive()
            self.assertFalse((self.base / "target").exists())
            self.assertEqual(sdk.archive(), data)
            self.assertEqual(sdk.archive(), data)
            self.assertEqual(download.call_count, 2)
            self.assertEqual(download.call_args.args[0], sdk.URL)

    @unittest.skipUnless(os.getenv("VOIDCAST_SYPHON_ARCHIVE"), "optional pinned archive test")
    def test_exact_upstream_runtime_shader(self):
        src = self.base / "Syphon"
        self.sdk.prepare_sources(self.sdk.archive(), src)
        self.assertEqual(len(list(src.glob("Syphon*.[mc]"))), 34)
        code = (src / "SyphonServerRendererMetal.m").read_text(encoding="utf-8")
        self.assertEqual(code.count("newLibraryWithSource:"), 1)
        self.assertNotIn("newDefaultLibraryWithBundle:", code)
        shader = code.split("newLibraryWithSource:", 1)[1].split("options:nil", 1)[0]
        self.assertNotIn("simd/simd.h", shader)
        self.assertIn("metal::float2 position", code)
        self.assertIn("metal::uint2 *viewportSizePointer", code)
        self.assertEqual(hashlib.sha256((src / "License.txt").read_bytes()).hexdigest(),
                         self.sdk.LICENSE_SHA256)

    def test_only_bridge_and_framework_allow_syphon_and_only_at_bundle_rpath(self):
        sdk = self.sdk
        dep = f"{sdk.INSTALL_NAME} (compatibility version 1.0.0, current version 1.0.0)"
        helper = self.base / sdk.HELPER
        dylib = self.base / sdk.DYLIB
        dylib.parent.mkdir(parents=True)
        for binary in (helper, dylib, self.base / "voidcast-studio"):
            binary.touch()
        system = "/usr/lib/libobjc.A.dylib"
        path = f"          path {sdk.RPATH} (offset 12)"
        values = {"lipo": "arm64", "-l": path, "-D": "file:\n" + sdk.INSTALL_NAME,
                  "-L": f"file:\n {dep}\n {system}"}

        def otool(*args, **_):
            return values["lipo" if args[1] == "lipo" else args[4]]

        with patch.object(package, "run", otool):
            package.check_binary(helper, "arm64")
            package.check_binary(dylib, "arm64")
            with self.assertRaises(RuntimeError):
                package.check_binary(self.base / "voidcast-studio", "arm64")
            for command, error, file in (
                    ("lipo", "arm64 x86_64", helper),
                    ("-L", "file:\n " + system, helper),
                    ("-L", values["-L"] + "\n /opt/local/libSyphon.dylib", helper),
                    ("-l", path + "\n path /Library/Frameworks (offset 12)", helper),
                    ("-D", "file:\n/usr/local/Syphon", dylib)):
                with patch.dict(values, {command: error}), self.assertRaises(RuntimeError):
                    package.check_binary(file, "arm64")

    def test_syphon_probe_checks_copied_slice_version_and_optional_loopback(self):
        sdk = self.sdk
        contents = self.base / "Contents"
        env = {"TEST": "1"}
        with patch.object(package, "check_syphon_files") as files, \
                patch.object(package, "check_binary") as binary, \
                patch.object(package, "run", side_effect=[None, sdk.VERSION, None]) as run, \
                patch.dict(os.environ, {"VOIDCAST_SYPHON_LOOPBACK": "1"}):
            report = package.verify_syphon(contents, self.base, env, "arm64")
            files.assert_called_once_with(contents)
            binary.assert_called_once_with(contents / sdk.DYLIB, "arm64")
            self.assertEqual(report["loopback"], "passed")
            self.assertEqual(report["source_sha256"], sdk.SHA256)
            self.assertEqual(run.call_args.args[2], contents / "MacOS" / sdk.HELPER)
            run.side_effect = [None, "wrong version"]
            with self.assertRaisesRegex(RuntimeError, "Unexpected Syphon bridge"):
                package.verify_syphon(contents, self.base, env, "arm64")

    def test_missing_or_changed_material_fails_copy_verification(self):
        sdk = self.sdk
        bundle = self.base / "Contents"
        license_bytes = b"original license fixture"
        (self.base / "License.txt").write_bytes(license_bytes)
        (self.base / "Info.plist").write_bytes(plistlib.dumps({"CFBundlePackageType": "FMWK"}))
        try:
            sdk.make_bundle(bundle, self.base, package.MIN_OS)
        except OSError as exc:
            if getattr(exc, "winerror", None) == 1314:
                self.skipTest("Creating symlinks needs developer mode on this Windows host")
            raise
        (bundle / sdk.DYLIB).touch()
        (bundle / "MacOS").mkdir()
        helper = bundle / "MacOS" / sdk.HELPER
        helper.touch()
        with patch.object(sdk, "LICENSE_SHA256", hashlib.sha256(license_bytes).hexdigest()):
            package.check_syphon_files(bundle)
            staged = self.base / "App Staging" / "Contents"
            stale = sdk.FRAMEWORK / "Versions/A/Resources/unrelated.dylib"
            (bundle / stale).touch()
            with (patch.object(sdk, "NATIVE", bundle), patch.object(package, "run"),
                  patch.object(package, "check_binary") as check, patch.object(package, "sign") as sign):
                package.bundle_syphon(staged, "arm64")
                check.assert_called_once_with(staged / sdk.DYLIB, "arm64")
                sign.assert_called_once_with(staged / sdk.FRAMEWORK)
            self.assertFalse((staged / stale).exists())
            (staged / "MacOS").mkdir()
            (staged / "MacOS" / sdk.HELPER).touch()
            package.check_syphon_files(staged)
            with patch.object(sdk, "NOTICE", "different source"):
                with self.assertRaisesRegex(RuntimeError, "revision"):
                    package.check_syphon_files(bundle)
            helper.unlink()
            with self.assertRaisesRegex(RuntimeError, "Missing"):
                package.check_syphon_files(bundle)
        helper.touch()
        with self.assertRaisesRegex(RuntimeError, "license"):
            package.check_syphon_files(bundle)


if __name__ == "__main__":
    unittest.main()
