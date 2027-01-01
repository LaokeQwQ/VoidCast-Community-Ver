"""Build the app-local Syphon.framework and bridge from a pinned source archive.

Set VOIDCAST_SYPHON_ARCHIVE to use a previously downloaded .tar.gz, with
exactly the same verification as a fresh download. Does not require xcodebuild,
the optional Metal Toolchain, a running WindowServer, or a system-wide SDK.
"""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[2]
NATIVE = ROOT / "target/native/syphon"
BRIDGE = ROOT / "tools/syphon/bridge.mm"
COMMIT = "f13dd7e56f01ab324f136d8832c2eb8e3d049880"
URL = f"https://codeload.github.com/Syphon/Syphon-Framework/tar.gz/{COMMIT}"
SIZE = 290457
SHA256 = "5e9d4153068634ba95318796d4b7a769fa637c12127c7b7fe7ac6b7e5c2a4545"
LICENSE_SHA256 = "4c1c8c6b54732b990dd6cc549672c9b17dd541b4f2be0b3d4233f9d0f014ac49"

FRAMEWORK = Path("Frameworks/Syphon.framework")
DYLIB = FRAMEWORK / "Versions/A/Syphon"
INSTALL_NAME = "@rpath/Syphon.framework/Versions/A/Syphon"
RPATH = "@executable_path/../Frameworks"
LICENSES = Path("Resources/Licenses/Syphon")
HELPER = "voidcast-syphon"
VERSION = "VoidCast Syphon 1 (Metal)"
NOTICE = f"""Syphon Framework
https://github.com/Syphon/Syphon-Framework/tree/{COMMIT}
Source archive SHA-256: {SHA256}

Copyright 2010 bangnoise (Tom Butterworth) & vade (Anton Marini).
Copyright 2010-2011 bangnoise (Tom Butterworth) & vade (Anton Marini).
Copyright 2010-2020 bangnoise (Tom Butterworth) & vade (Anton Marini).
Copyright 2010-2023 bangnoise (Tom Butterworth) & vade (Anton Marini).
Copyright 2016 bangnoise (Tom Butterworth) & vade (Anton Marini).
Copyright 2020-2023 Maxime Touroute & Philippe Chaurand (www.millumin.com),
bangnoise (Tom Butterworth) & vade (Anton Marini). All rights reserved.

See License.txt for the redistribution conditions and disclaimer.
VoidCast embeds the original shaders and compiles them at renderer
initialization instead of loading a separate default.metallib.
"""


def verified(stream):
    data = stream.read(SIZE + 1)
    if len(data) != SIZE or hashlib.sha256(data).hexdigest() != SHA256:
        raise ValueError(f"Expected the original Syphon source archive ({URL}, SHA-256 {SHA256})")
    return data


def archive():
    override = os.environ.get("VOIDCAST_SYPHON_ARCHIVE")
    cache = ROOT / f"target/syphon-cache/Syphon-Framework-{COMMIT}.tar.gz"
    if override or cache.exists():
        # Never fall back to a download when the caller requested offline input.
        with (Path(override) if override else cache).open("rb") as f:
            return verified(f)
    with urllib.request.urlopen(URL, timeout=45) as response:
        data = verified(response)
    cache.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=cache.parent) as stage:
        tmp = Path(stage) / cache.name
        tmp.write_bytes(data)
        tmp.replace(cache)
    return data


def prepare_sources(data, src):
    # Only plain files needed by clang; no archive paths, links or build scripts.
    prefix = f"Syphon-Framework-{COMMIT}/"
    src.mkdir()
    with tarfile.open(mode="r:gz", fileobj=io.BytesIO(data)) as tar:
        for item in tar:
            name = item.name.removeprefix(prefix)
            if not item.isfile() or not item.name.startswith(prefix):
                continue
            if name in ("License.txt", "Info.plist", "Exported_Symbols.exp") or re.fullmatch(
                    r"Syphon\w*\.(?:[chm]|pch|metal)", name, re.ASCII):
                (src / name).write_bytes(tar.extractfile(item).read())
    adapt_shaders(src)


def adapt_shaders(src):
    # newLibraryWithSource cannot search project or host SDK include paths.
    # Use the same two-component MSL types as the simd aliases in the shared header.
    types = (src / "SyphonServerMetalTypes.h").read_text(encoding="utf-8")
    shader = (src / "SyphonMetalShaders.metal").read_text(encoding="utf-8")
    shader = shader.replace('#include "SyphonServerMetalTypes.h"', types)
    shader = shader.replace("#include <simd/simd.h>", "")
    shader = shader.replace("vector_float2", "metal::float2").replace("vector_uint2", "metal::uint2")
    renderer = src / "SyphonServerRendererMetal.m"
    code = renderer.read_text(encoding="utf-8")
    old = """NSBundle *bundle = [NSBundle bundleForClass:[self class]];
        id<MTLLibrary> defaultLibrary = [device newDefaultLibraryWithBundle:bundle error:&error];
        if(error)"""
    new = f"""id<MTLLibrary> defaultLibrary = [device newLibraryWithSource:@{json.dumps(shader)}
                                                          options:nil error:&error];
        if (!defaultLibrary) return nil;
        if(error)"""
    if code.count(old) != 1 or '#include "' in shader or "SYPHONTextureVertex;" not in shader:
        raise RuntimeError("Recheck the Syphon Metal renderer and shader includes")
    renderer.write_text(code.replace(old, new), encoding="utf-8")


def make_bundle(contents, src, minimum, *, license_file=None):
    framework = contents / FRAMEWORK
    resources = framework / "Versions/A/Resources"
    resources.mkdir(parents=True)
    (framework / "Versions/Current").symlink_to("A", target_is_directory=True)
    (framework / "Syphon").symlink_to(Path("Versions/Current/Syphon"))
    (framework / "Resources").symlink_to(Path("Versions/Current/Resources"), target_is_directory=True)
    info = plistlib.loads((src / "Info.plist").read_bytes())
    info.update(CFBundleExecutable="Syphon", CFBundleName="Syphon",
                CFBundleIdentifier="info.v002.Syphon", LSMinimumSystemVersion=minimum)
    (resources / "Info.plist").write_bytes(plistlib.dumps(info))
    licenses = contents / LICENSES
    licenses.mkdir(parents=True)
    license_source = license_file if license_file is not None else src / "License.txt"
    (licenses / "License.txt").write_bytes(license_source.read_bytes())
    (licenses / "NOTICE.txt").write_bytes(NOTICE.encode("utf-8"))


def build(arch):
    minimum = os.environ.get("MACOSX_DEPLOYMENT_TARGET", "12.0")
    sdk = os.environ.get("SDKROOT") or subprocess.check_output(
        ["xcrun", "--sdk", "macosx", "--show-sdk-path"], text=True).strip()
    flags = ["-arch", arch, "-isysroot", sdk, f"-mmacosx-version-min={minimum}",
             "-O2", "-fblocks", "-fobjc-arc", "-DGL_SILENCE_DEPRECATION"]
    frameworks = ["-framework", "Foundation", "-framework", "CoreFoundation",
                  "-framework", "AppKit", "-framework", "Metal"]
    data = archive()
    NATIVE.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=NATIVE.parent) as stage:
        tmp = Path(stage)
        src = tmp / "Syphon"
        out = tmp / "Contents"
        helper = out / "MacOS" / HELPER
        prepare_sources(data, src)
        make_bundle(out, src, minimum)
        flags += ["-I", str(tmp)]
        sources = sorted(p.name for p in src.glob("Syphon*.[mc]"))
        subprocess.run(["xcrun", "clang", *flags, "-std=gnu99", "-fmodules", "-DSYPHON_CORE_SHARE",
                        "-include", "Syphon_Prefix.pch", "-dynamiclib", *sources, *frameworks,
                        "-framework", "OpenGL", "-framework", "IOSurface",
                        "-Wl,-exported_symbols_list,Exported_Symbols.exp",
                        "-install_name", INSTALL_NAME, "-current_version", "1",
                        "-compatibility_version", "1", "-o", out / DYLIB], cwd=src, check=True)
        helper.parent.mkdir()
        subprocess.run(["xcrun", "clang++", *flags, "-std=c++17", BRIDGE, *frameworks,
                        "-F", out / "Frameworks", "-framework", "Syphon",
                        f"-Wl,-rpath,{RPATH}", "-o", helper], cwd=src, check=True)
        for item in (out / FRAMEWORK, helper):
            subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", item],
                           check=True)
        if arch == platform.machine():
            version = subprocess.check_output([helper, "--version"], text=True, timeout=15).strip()
            if version != VERSION:
                raise RuntimeError("Unexpected Syphon bridge version: " + version)
        if NATIVE.exists():
            NATIVE.rename(tmp / "previous")
        try:
            out.rename(NATIVE)
        except OSError:
            if (tmp / "previous").exists():
                (tmp / "previous").rename(NATIVE)
            raise
    print(f"Syphon {COMMIT} ({arch}) -> {NATIVE}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--arch", choices=("arm64", "x86_64"), default=platform.machine())
    args = parser.parse_args()
    if sys.platform != "darwin" or args.arch not in ("arm64", "x86_64"):
        parser.error("Build on macOS with the macOS SDK and Apple clang.")
    build(args.arch)
