"""Package one prebuilt VoidCast Community architecture into a disk image."""

import argparse
import contextlib
import errno
import hashlib
import json
import os
from pathlib import Path
import platform
import importlib.util
import plistlib
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
# Load our build manifest even when package.py is imported by path for tests.
_spec = importlib.util.spec_from_file_location("mac_syphon", HERE / "syphon.py")
syphon = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(syphon)
ART = HERE / "art"
CPU = platform.machine()
NDI_NAME = "libNDI_for_Mac.pkg"
NDI_SIZE = 4_794_396
NDI_SHA256 = "b6ee5bba56b561877ce8493cf14392fe9b20941428e2c54490cf37cec23e7a93"
NDI_PUBLISHER = "Developer ID Installer: NewTek, Inc. (W8U66ET244)"


def parse_options(argv):
    parser = argparse.ArgumentParser(description=__doc__, allow_abbrev=False)
    parser.add_argument("--community", action="store_true",
                        help="Compatibility flag. This script always packages Community.")
    parser.add_argument("--arch", choices=("arm64", "x86_64"),
                        help="Target slice (default: native). Intel on Apple silicon needs Rosetta "
                             "and prebuilt x86_64 inputs. Does not cross-compile.")
    parser.add_argument("--ndi-runtime", type=Path, metavar="PKG",
                        help="Bundle the original signed NDI runtime for manual installation in F8")
    return parser.parse_args(argv)


EDITION = "community"
TITLE = "VoidCast Community"
APP = TITLE + ".app"
DIST = ROOT / "dist-community"
STUDIO_TARGET = "target/mac-community"
IMAGE_PREFIX = TITLE.replace(" ", "-")
MIN_OS = os.environ.get("MACOSX_DEPLOYMENT_TARGET", "12.0")
ID = "io.voidcast.studio.community"
TOOLS = {
    "voidcast-studio": f"{STUDIO_TARGET}/release/voidcast-studio",
    syphon.HELPER: syphon.NATIVE / "MacOS" / syphon.HELPER,
    "voidcast-network": "target/native/voidcast-network",
    "voidcast-transfer": "target/native/voidcast-transfer",
    "ffmpeg": "target/media/ffmpeg",
    "ffprobe": "target/media/ffprobe",
}
LAYOUT = {APP: (160, 172), "Applications": (500, 172)}
PROFILE = os.environ.get("VOIDCAST_MAC_IDENTITY") or "-"
NOTARY = os.environ.get("VOIDCAST_MAC_NOTARY_PROFILE")


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def target_arch(requested):
    require(sys.platform == "darwin" and CPU in ("arm64", "x86_64"), "Requires macOS")
    if requested is None or requested == CPU:
        return CPU
    require((CPU, requested) == ("arm64", "x86_64"),
            f"Cannot verify {requested} on {CPU}")
    # Verify a real translated process before creating a distribution directory.
    # Never install Rosetta or treat a file inspection as a successful launch.
    try:
        machine = run("/usr/bin/arch", "-x86_64", "/usr/bin/uname", "-m", quiet=True)
    except (OSError, subprocess.SubprocessError) as error:
        raise RuntimeError("Intel verification requires working Rosetta 2") from error
    require(machine == requested, f"Rosetta reported {machine}, expected {requested}")
    return requested


def studio_version(root):
    with (root / "crates/voidcast-studio/Cargo.toml").open("rb") as stream:
        return tomllib.load(stream)["package"]["version"]


def run(*args, quiet=False, cwd=ROOT, env=None):
    proc = subprocess.run([os.fspath(a) for a in args], check=True, cwd=cwd, env=env,
                          stdout=subprocess.PIPE if quiet else None, text=True, timeout=1200)
    return proc.stdout.strip() if quiet else None


def check_ndi_package(path):
    # This is the original NDIRedistV6Apple download. Never extract its payload,
    # re-sign the installer, or run it while building/testing the app.
    require(path.is_file() and not path.is_symlink() and path.stat().st_size == NDI_SIZE,
            "Expected the original NDI redistributable (.pkg)")
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    require(digest == NDI_SHA256, "Unrecognized NDI runtime digest")
    signature = run("/usr/sbin/pkgutil", "--check-signature", path.absolute(), quiet=True,
                    env=dict(os.environ, LC_ALL="C", LANG="C"))
    lines = {line.strip() for line in signature.splitlines()}
    require(f"1. {NDI_PUBLISHER}" in lines, "Unexpected NDI installer publisher")
    require("Status: signed by a developer certificate issued by Apple for distribution" in lines
            and any(line.startswith("Signed with a trusted timestamp on:") for line in lines),
            "Untrusted NDI installer signature")


def bundle_ndi(res, source):
    if source is None:
        return
    check_ndi_package(source)
    runtime = res / "Runtime"
    runtime.mkdir()
    dest = runtime / NDI_NAME
    shutil.copyfile(source, dest)
    check_ndi_package(dest)


def verify_ndi(contents, expected):
    package = contents / "Resources" / "Runtime" / NDI_NAME
    packages = set()
    for path in contents.rglob("*"):
        name = path.name.lower()
        require(not (name.startswith("libndi") and name.endswith(".dylib")),
                f"Unexpected loose NDI library: {path}")
        if name.endswith(".pkg"):
            packages.add(path)
    require(packages == ({package} if expected else set()), "Unexpected bundled installer set")
    if not expected:
        return None
    require(not package.parent.is_symlink() and not package.parent.parent.is_symlink(),
            "Invalid runtime directory")
    check_ndi_package(package)
    return {"path": str(package.relative_to(contents.parent)), "sha256": NDI_SHA256,
            "bytes": NDI_SIZE, "publisher": NDI_PUBLISHER, "launch": "manual"}


def info(version):
    return {
        "CFBundleDevelopmentRegion": "zh_CN",
        "CFBundleDisplayName": TITLE,
        "CFBundleName": TITLE,
        "CFBundleIdentifier": ID,
        "CFBundleExecutable": "voidcast-studio",
        "CFBundleIconFile": "VoidCast.icns",
        "CFBundleInfoDictionaryVersion": "6.0",
        "CFBundlePackageType": "APPL",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "LSMinimumSystemVersion": MIN_OS,
        "LSApplicationCategoryType": "public.app-category.video",
        "NSHighResolutionCapable": True,
        "NSSupportsAutomaticGraphicsSwitching": True,
        "NSAudioCaptureUsageDescription": "开启后，VoidCast 在本机分析系统或所选应用的声音，让画面跟随节拍。不保存音频。",
        "NSMicrophoneUsageDescription": "VoidCast 用麦克风或声卡检测节拍。",
        "NSBonjourServices": ["_ndi._tcp"],
        "NSLocalNetworkUsageDescription": "VoidCast 通过局域网接收 DJ 播放器状态，发现、接收和发送 NDI 视频。",
    }


def sign(file, entitlements=None):
    cmd = ["codesign", "--force", "--sign", PROFILE,
           "--timestamp=none" if PROFILE == "-" else "--timestamp"]
    if PROFILE != "-":
        cmd += ["--options", "runtime"]
    if entitlements:
        cmd += ["--entitlements", entitlements]
    run(*cmd, file)


def check_binary(file, target):
    require(file.is_file() and not file.is_symlink(), f"Expected a regular executable: {file}")
    arch = run("xcrun", "lipo", "-archs", file, quiet=True)
    require(arch == target, f"Wrong architecture: {file} ({arch}); expected only {target}")
    deps = run("xcrun", "otool", "-arch", target, "-L", file, quiet=True).splitlines()[1:]
    require(deps, f"No system libraries reported for {file}")
    external = [dep.strip().split(" (", 1)[0] for dep in deps
                if not dep.strip().startswith(("/usr/lib/", "/System/Library/"))]
    uses_syphon = file.name in (syphon.HELPER, syphon.DYLIB.name)
    require(external == ([syphon.INSTALL_NAME] if uses_syphon else []),
            f"{file.name} has unexpected dependencies: {external}")
    if file.name == syphon.HELPER:
        commands = run("xcrun", "otool", "-arch", target, "-l", file, quiet=True)
        paths = [line.strip()[5:].split(" (offset ", 1)[0] for line in commands.splitlines()
                 if line.strip().startswith("path ")]
        require(paths == [syphon.RPATH], f"Unexpected Syphon search paths: {paths}")
    elif file.name == syphon.DYLIB.name:
        identity = run("xcrun", "otool", "-arch", target, "-D", file, quiet=True)
        require([line.strip() for line in identity.splitlines()[1:]] == [syphon.INSTALL_NAME],
                "Wrong Syphon install name")


def check_syphon_files(contents):
    framework = contents / syphon.FRAMEWORK
    licenses = contents / syphon.LICENSES
    for link, expected in (("Versions/Current", "A"), ("Syphon", "Versions/Current/Syphon"),
                           ("Resources", "Versions/Current/Resources")):
        path = framework / link
        require(path.is_symlink() and os.readlink(path) == os.fspath(Path(expected)), f"Broken Syphon link: {link}")
    for name in (syphon.DYLIB, Path("MacOS") / syphon.HELPER,
                 syphon.FRAMEWORK / "Versions/A/Resources/Info.plist",
                 syphon.LICENSES / "License.txt", syphon.LICENSES / "NOTICE.txt"):
        path = contents / name
        require(path.is_file() and path.resolve() == contents.resolve() / name,
                f"Missing or redirected Syphon file: {name}")
    info = plistlib.loads((framework / "Resources/Info.plist").read_bytes())
    require(info.get("CFBundleIdentifier") == "info.v002.Syphon"
            and info.get("CFBundleExecutable") == "Syphon"
            and info.get("CFBundlePackageType") == "FMWK"
            and info.get("LSMinimumSystemVersion") == MIN_OS,
            "Unexpected Syphon framework metadata")
    require(hashlib.sha256((licenses / "License.txt").read_bytes()).hexdigest()
            == syphon.LICENSE_SHA256 and (licenses / "NOTICE.txt").read_bytes()
            == syphon.NOTICE.encode("utf-8"), "Wrong Syphon license or source revision")


def bundle_syphon(contents, target):
    source = syphon.NATIVE
    check_syphon_files(source)
    run("codesign", "--verify", "--strict", source / syphon.FRAMEWORK)
    run("codesign", "--verify", "--strict", source / "MacOS" / syphon.HELPER)
    framework = contents / syphon.FRAMEWORK
    binary = contents / syphon.DYLIB
    # Recreate a minimal versioned framework. Never carry over stale signatures,
    # build products, headers or other binaries from an earlier stage.
    syphon.make_bundle(contents, source / syphon.FRAMEWORK / "Resources", MIN_OS,
                       license_file=source / syphon.LICENSES / "License.txt")
    shutil.copyfile(source / syphon.DYLIB, binary)
    binary.chmod(0o755)
    check_binary(binary, target)
    sign(framework)


def verify_syphon(contents, tmp, env, target):
    check_syphon_files(contents)
    check_binary(contents / syphon.DYLIB, target)
    run("codesign", "--verify", "--strict", contents / syphon.FRAMEWORK)
    helper = contents / "MacOS" / syphon.HELPER
    version = run(helper, "--version", quiet=True, cwd=tmp, env=env)
    require(version == syphon.VERSION, f"Unexpected Syphon bridge: {version}")
    # CI runners may have no physical Metal GPU or logged-in desktop.
    loopback = os.environ.get("VOIDCAST_SYPHON_LOOPBACK") == "1"
    if loopback:
        run(sys.executable, ROOT / "tools/syphon/check.py", helper, cwd=tmp, env=env)
    print("Syphon:", version)
    return {"version": version, "commit": syphon.COMMIT, "source_sha256": syphon.SHA256,
            "install_name": syphon.INSTALL_NAME, "loopback": "passed" if loopback else "not run"}


def assemble(tmp, version, ndi_runtime, target):
    app = tmp / APP
    root = app / "Contents"
    bins = root / "MacOS"
    res = root / "Resources"
    lic = res / "Licenses"
    bins.mkdir(parents=True)
    lic.mkdir(parents=True)
    (root / "Info.plist").write_bytes(plistlib.dumps(info(version)))
    run("plutil", "-lint", root / "Info.plist")
    shutil.copyfile(ART / "VoidCast.icns", res / "VoidCast.icns")
    for file in ("LICENSE", "LICENSE-EXCEPTION-PLUGINS.md", "NOTICE"):
        shutil.copyfile(ROOT / file, lic / file)
    shutil.copytree(ROOT / "target/media/Licenses", lic / "FFmpeg")
    shutil.copytree(ROOT / "assets/samples", res / "assets/samples")
    shutil.copytree(ROOT / "assets/community", res / "assets/community")
    shutil.copytree(HERE / "Lessons", res / "Lessons")
    bundle_ndi(res, ndi_runtime)
    bundle_syphon(root, target)
    for name, src in TOOLS.items():
        tool = bins / name
        shutil.copyfile(ROOT / src, tool)
        tool.chmod(0o755)
        check_binary(tool, target)
        if name != "voidcast-studio":
            sign(tool)
    ent = tmp / "Audio.plist"
    ent.write_bytes(plistlib.dumps({"com.apple.security.device.audio-input": True}))
    sign(app, ent)
    run("codesign", "--verify", "--strict", "--deep", "--verbose=2", app)
    return app


def image_name(version, target):
    return f"{IMAGE_PREFIX}-{version}-macOS-{target}.dmg"


def image(tmp, app, version, target):
    import dmgbuild
    file = tmp / image_name(version, target)
    dmgbuild.build_dmg(str(file), TITLE, settings={
        "format": "UDZO",
        "filesystem": "HFS+",
        "files": [str(app)],
        "icon": str(ART / "VoidCast.icns"),
        "symlinks": {"Applications": "/Applications"},
        "icon_locations": LAYOUT,
        # Setting FinderInfo on the application breaks strict signature checks.
        "hide_extensions": [],
        "background": str(ART / "background.png"),
        "window_rect": ((160, 140), (660, 400)),
        "icon_size": 112,
        "label_pos": "bottom",
        "text_size": 13,
        "default_view": "icon-view",
        "show_toolbar": False,
        "show_sidebar": False,
        "show_status_bar": False,
        "show_pathbar": False,
        "arrange_by": None,
    })
    if PROFILE != "-":
        run("codesign", "--force", "--timestamp", "--sign", PROFILE, file)
    if NOTARY:
        require(PROFILE != "-", "Notarization requires a Developer ID identity.")
        run("xcrun", "notarytool", "submit", file, "--keychain-profile", NOTARY, "--wait")
        run("xcrun", "stapler", "staple", file)
        run("xcrun", "stapler", "validate", file)
    return file


def test_copy(root, tmp, version, includes_ndi, target):
    run("codesign", "--verify", "--deep", "--strict", "--verbose=2", root)
    bins = root / "Contents/MacOS"
    res = root / "Contents/Resources"
    ndi_runtime = verify_ndi(root / "Contents", includes_ndi)
    studio = bins / "voidcast-studio"
    env = dict(os.environ, VOIDCAST_STUDIO_HOME=str(tmp / "settings"),
               PATH="/usr/bin:/bin:/usr/sbin:/sbin")
    for name in list(env):
        if name.startswith("VOIDCAST_") and name != "VOIDCAST_STUDIO_HOME":
            del env[name]
    require({item.name for item in bins.iterdir()} == set(TOOLS), "Unexpected executable set")
    for name in TOOLS:
        check_binary(bins / name, target)
    syphon_report = verify_syphon(root / "Contents", tmp, env, target)
    launcher = ("/usr/bin/arch", "-x86_64") if target != CPU else ()

    def probe(*args, quiet=True):
        return run(*launcher, *args, cwd=tmp, env=env, quiet=quiet)

    media_format = probe(bins / "voidcast-transfer", "--print-format")
    require(media_format == "v2:ML-DSA-65", "Expected a v2 ML-DSA-65 transfer helper")
    for name in ("ffmpeg", "ffprobe"):
        probe(bins / name, "-version")
    metadata = plistlib.loads((root / "Contents/Info.plist").read_bytes())
    require(metadata == info(version), "Wrong application metadata")
    edition = probe(studio, "--edition")
    require(edition == EDITION, f"Wrong Studio edition: expected {EDITION}, got {edition}")
    probe(studio, "--self-test", quiet=False)
    backends = probe(studio, "--audio-backends")
    require(backends == "coreaudio,system-output,app-output", f"Wrong audio backend: {backends}")
    print("Audio:", backends)
    clips = {}
    for file in sorted((res / "Lessons").glob("*/*.voidshow")):
        result = json.loads(probe(studio, "--inspect-show", file))
        require(result["clips"] and all(c["online"] or c["kind"] == "audio_input" for c in result["clips"]), f"Missing media in {file.name}")
        clips[file.stem] = len(result["clips"])
    require(clips == {"随拍光球": 13, "潮汐练习室": 13}, f"Unexpected lesson data: {clips}")
    gui = "not tested"
    if os.environ.get("GITHUB_ACTIONS") == "true":
        gui = run("xcrun", "swift", HERE / "window.swift", root, tmp / "gui-settings", quiet=True)
        require(gui in ("NO_METAL", "WINDOW_OPEN"), f"Unexpected launch result: {gui}")
    return {"audio": backends, "clips": clips, "native_window": gui, "ndi_runtime": ndi_runtime,
            "syphon": syphon_report,
            "packager_arch": CPU, "smoke_test": "arch -x86_64" if launcher else "direct",
            "edition": edition, "application": APP, "bundle_id": ID,
            "practice_windows": sorted(clips) if gui == "WINDOW_OPEN" else []}


@contextlib.contextmanager
def package_directory(dist):
    # Never let recursive cleanup descend into an image which was not
    # successfully ejected. A failed build keeps its temporary files and
    # original exception, not a secondary 'read-only filesystem' error.
    root = dist.resolve(strict=True)
    tmp = Path(tempfile.mkdtemp(prefix="voidcast-", dir=root))
    try:
        yield tmp
    finally:
        require(tmp.parent == root and tmp.resolve(strict=True) == tmp, "Unexpected package directory")
        if any(p.name.startswith(".volume-") for p in tmp.iterdir()):
            print(f"Check the disk image before removing {tmp}", file=sys.stderr)
        else:
            shutil.rmtree(tmp)


def eject(mount):
    # macOS can keep the newly verified read-only image busy for a few
    # seconds. Retry only EBUSY and never force-detach a volume.
    for delay in (1, 2, 4, 6):
        try:
            run("hdiutil", "detach", mount)
            return
        except subprocess.CalledProcessError as error:
            if error.returncode != errno.EBUSY:
                raise
            time.sleep(delay)
    run("hdiutil", "detach", mount)


@contextlib.contextmanager
def mounted_image(file, tmp):
    mount = tmp / ".volume-preview"
    mount.mkdir()
    run("hdiutil", "attach", "-nobrowse", "-noautoopen", "-readonly", "-mountpoint", mount, file)
    try:
        yield mount
    finally:
        eject(mount)
        # hdiutil sometimes removes the empty mount point itself.
        with contextlib.suppress(FileNotFoundError):
            mount.rmdir()


def verify(file, tmp, version, includes_ndi, target):
    from ds_store import DSStore
    run("hdiutil", "verify", file)
    installed = tmp / "模拟 Applications" / APP
    installed.parent.mkdir()
    with mounted_image(file, tmp) as mount:
        require(os.readlink(mount / "Applications") == "/Applications", "Wrong Applications link")
        visible = {f.name for f in mount.iterdir() if not f.name.startswith(".")}
        require(visible == set(LAYOUT), f"Unexpected disk image entries: {visible}")
        with DSStore.open(str(mount / ".DS_Store"), "r") as ds:
            for name, position in LAYOUT.items():
                require(tuple(ds[name]["Iloc"]) == position, f"Invalid icon position: {name}")
        run("ditto", mount / APP, installed)
    return test_copy(installed, tmp, version, includes_ndi, target)


def main():
    options = parse_options(sys.argv[1:])
    target = target_arch(options.arch)
    version = studio_version(ROOT)
    for src in TOOLS.values():
        check_binary(ROOT / src, target)
    dist = DIST
    dist.mkdir(exist_ok=False)
    with package_directory(dist) as tmp:
        app = assemble(tmp, version, options.ndi_runtime, target)
        file = image(tmp, app, version, target)
        result = verify(file, tmp, version, options.ndi_runtime is not None, target)
        with file.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        result.update(version=version, arch=target, slices=[target], minimum_macos=MIN_OS, image=file.name,
                      sha256=digest, developer_id=PROFILE != "-", notarized=bool(NOTARY),
                      applications="/Applications", layout=LAYOUT)
        (dist / (file.name + ".sha256")).write_text(f"{digest}  {file.name}\n")
        report = json.dumps(result, ensure_ascii=False, indent=2)
        (dist / "verification.json").write_text(report + "\n", encoding="utf-8")
        file.rename(dist / file.name)
        print(report)


if __name__ == "__main__":
    main()
