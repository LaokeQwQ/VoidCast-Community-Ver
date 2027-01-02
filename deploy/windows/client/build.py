"""Assemble the Windows x64 VoidCast Community installer.

The installed program is the original Studio GUI, not a bootstrap executable.
Its shortcuts point straight at that file. Only Setup contains the offline MSI.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import uuid
import xml.etree.ElementTree as XML

HERE = Path(__file__).resolve().parent
NAMESPACE = uuid.UUID("ef39f8cc-1351-44f3-aa6b-bfe453ab9df1")
MEDIA_SHA = {
    "ffmpeg.exe": "3ab4a9c404504ebff6662d6a48661db952f88ee7fb7d5949a711cad7a763b2cf",
    "ffprobe.exe": "ff181a5b52664aae7a9f673c3a718440706b33511e8a3e38064ff4f21f1a7bed",
}
# The bundled NDI® 6.4.0.2 redistributable is the original interactive
# installer, not a DLL or NDI Tools. Refresh this pin together with F8 and
# tools/verify-client.ps1 when updating the upstream package.
NDI_FILE = "Runtime/NDI 6 Runtime.exe"
NDI_SIZE = 11277792
NDI_SHA = "5972cca54649039318ff5f167fd9940270cafc09678b01e0c35695382270a144"
NDI_NOTICE = """NDI® is a registered trademark of Vizrt NDI AB.
https://ndi.video/

This package includes the unmodified NDI 6 Runtime installer from Vizrt AG.
Open the vendor wizard during setup or press F8 in VoidCast to run it later.
Review the license in that wizard and decide whether to install. Removing
VoidCast leaves the shared runtime installed.

安装 VoidCast 时可选择打开 Vizrt AG 的安装向导，也可以稍后在 VoidCast
按 F8 打开。请在原厂向导中阅读许可条款，自行决定是否安装。卸载
VoidCast 不会移除共享运行库。
"""
NOTICES = (
    "FFmpeg-SOURCES.md", "Gyan-FFmpeg-LICENSE.txt", "Gyan-FFmpeg-README.txt",
    "ffmpeg-L.txt", "ffprobe-L.txt", "ffmpeg-buildconf.txt", "ffprobe-buildconf.txt",
    "ffmpeg-version.txt", "ffprobe-version.txt", "Upstream-LICENSE.md",
    "Upstream-COPYING.GPLv2.txt", "Upstream-COPYING.GPLv3.txt",
    "Upstream-COPYING.LGPLv2.1.txt", "Upstream-COPYING.LGPLv3.txt",
)
RESOURCES = (
    "assets/brand/tokens.json", "assets/brand/voidcast-icon.ico",
    "assets/brand/voidcast-logo-256.png", "assets/brand/voidcast-logo.png",
    "assets/brand/voidcast-app-icon.png", "assets/community/night-signal.json",
    "assets/samples/stage_kinetic_loop.gif", "assets/samples/stage_monolith_still.png",
)
BRIDGES = ("voidcast-network.exe", "voidcast-transfer.exe", "voidcast-spout.exe")
LICENSES = ("LICENSE", "LICENSE-EXCEPTION-PLUGINS.md", "NOTICE",
            "Spout2-LICENSE.txt", "SpoutSDK-LICENSE.txt")
LESSONS = ("随拍光球", "潮汐练习室")
EDITION = "Community"
AUDIO_BACKENDS = ["dshow", "wasapi", "system-output", "app-output"]
ALLOWED = {"", ".md", ".txt", ".png", ".gif", ".ico", ".json", ".voidshow", ".lrc", ".exe"}


def check(ok, message):
    if not ok:
        raise ValueError(message)


def sha(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def copy(src, dest, digest=None):
    check(src.is_file() and not src.is_symlink(), f"Missing or linked source: {src}")
    check(not dest.exists() and dest.suffix in ALLOWED, f"Unexpected client file: {dest}")
    digest = digest or sha(src)
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dest)
    check(sha(dest) == digest, f"Checksum mismatch: {dest}")


def stage_ndi(source, folder):
    # The vendor bootstrapper is an x86 GUI executable containing the x64
    # redistributable. Keep the x64 requirement for all our own binaries.
    target = folder / NDI_FILE
    copy(source, target, NDI_SHA)
    check(target.stat().st_size == NDI_SIZE, "Unexpected NDI Runtime installer size")
    powershell = Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    # Data paths never enter a shell command. Check the staged bytes, not the
    # name or the path supplied by the caller. Reject unavailable trust status.
    script = r"""
$ErrorActionPreference = 'Stop'
Import-Module "$PSHOME\Modules\Microsoft.PowerShell.Security\Microsoft.PowerShell.Security.psd1"
$s = Get-AuthenticodeSignature -LiteralPath $env:VOIDCAST_CHECK_NDI_FILE
if ($s.Status -ne 'Valid' -or $s.SignatureType -ne 'Authenticode' -or
    $s.SignerCertificate.GetNameInfo('SimpleName', $false) -cne 'Vizrt AG') { exit 1 }
"""
    result = subprocess.run(
        [str(powershell), "-NoProfile", "-NonInteractive", "-Command", script],
        env=dict(os.environ, VOIDCAST_CHECK_NDI_FILE=str(target.resolve())),
        capture_output=True, creationflags=subprocess.CREATE_NO_WINDOW, timeout=90)
    check(result.returncode == 0, "NDI Runtime requires a valid Vizrt AG Authenticode signature")
    notice = folder / "Licenses/NDI/NOTICE.txt"
    notice.parent.mkdir(parents=True, exist_ok=True)
    with notice.open("x", encoding="utf-8-sig") as f:
        f.write(NDI_NOTICE)


def pe_subsystem(path):
    with path.open("rb") as f:
        check(f.read(2) == b"MZ", f"Not an executable: {path}")
        f.seek(60)
        pos = int.from_bytes(f.read(4), "little")
        f.seek(pos)
        check(f.read(6) == b"PE\0\0\x64\x86", f"Expected an x64 PE: {path}")
        f.seek(pos + 24)
        check(f.read(2) == b"\x0b\x02", f"Expected PE32+: {path}")
        f.seek(pos + 24 + 68)
        return struct.unpack("<H", f.read(2))[0]


def invoke(*args, cwd, capture=False):
    result = subprocess.run([str(a) for a in args], cwd=cwd, capture_output=True,
                            creationflags=subprocess.CREATE_NO_WINDOW, timeout=900)
    if not capture or result.returncode:
        print((result.stdout + result.stderr).decode("utf-8", "replace").strip(), flush=True)
    result.check_returncode()
    return result.stdout


def guid(name):
    return str(uuid.uuid5(NAMESPACE, name)).upper()


def identifier(prefix, path):
    return prefix + hashlib.sha256(path.encode()).hexdigest()[:24]


def verify_studio(app):
    check(pe_subsystem(app) == 2, "Studio must be a GUI application")
    # Probe the exact staged binary before it can enter the MSI.
    actual = invoke(app, "--edition", cwd=app.parent, capture=True).decode().strip()
    check(actual == EDITION.lower(), f"Wrong Studio edition: expected community, got {actual!r}")
    compiled = invoke(app, "--audio-backends", cwd=app.parent, capture=True)
    check(compiled.decode().strip() == ",".join(AUDIO_BACKENDS), "Wrong Studio audio variant")


def stage_guide(folder, version):
    source = HERE / "quickstart.zh-CN.txt"
    check(source.is_file() and not source.is_symlink(), "Missing or linked user guide")
    title, _, body = source.read_text(encoding="utf-8-sig").partition("\n")
    check(title.startswith("VoidCast Community 使用指南 · ") and body.strip(),
          "Expected a Community user guide")
    with (folder / "使用指南.txt").open("x", encoding="utf-8-sig") as out:
        out.write(f"VoidCast Community 使用指南 · {version}\n{body}")


def verify_transfer(helper):
    # Reject stale transfer helpers before the MSI is created. This command
    # never loads a publisher key, reads operator files or starts a listener.
    value = invoke(helper, "--print-format", cwd=helper.parent, capture=True)
    check(value.strip() == b"v2:ML-DSA-65", "Expected a v2 ML-DSA-65 transfer helper")


def stage(args, folder):
    data = json.loads((args.studio / "BUILD-MANIFEST.json").read_text(encoding="utf-8-sig"))
    check(data["architecture"] == "x64" and data["platform"] == "windows"
          and data["schema"] == 2 and data["product"] == "VoidCast Community"
          and data["audio_backends"] == AUDIO_BACKENDS
          and data["components"]["go"] is True and data["components"]["spout"] is True,
          "Expected a verified full Windows x64 Community package")
    version = data["version"]
    check(re.fullmatch(r"\d+\.\d+\.\d+", version), f"Unexpected version: {version}")
    sums = {r["path"]: r["sha256"] for r in data["files"]}
    app = folder / args.app_name
    copy(args.studio / "voidcast-studio.exe", app, sums["voidcast-studio.exe"])
    verify_studio(app)
    for rel in RESOURCES:
        copy(args.studio / rel, folder / rel, sums[rel])
    for rel in LICENSES:
        copy(args.studio / rel, folder / "Licenses" / rel, sums[rel])
    for rel in BRIDGES:
        copy(args.studio / rel, folder / "Runtime" / rel, sums[rel])
    verify_transfer(folder / "Runtime" / "voidcast-transfer.exe")
    for rel, digest in MEDIA_SHA.items():
        copy(args.media / rel, folder / "Runtime" / rel, digest)
    for filename in NOTICES:
        copy(args.notices / filename, folder / "Licenses" / "FFmpeg" / filename)
    for p in (folder / "Runtime").glob("*.exe"):
        pe_subsystem(p)
    if args.ndi_runtime is not None:
        stage_ndi(args.ndi_runtime, folder)
    for name in LESSONS:
        rel = Path(name) / (name + ".voidshow")
        copy(args.practice / rel, folder / "Lessons" / rel)
    for rel in ("随拍光球/media/pool.png", "随拍光球/media/coral.png",
                "随拍光球/media/cyan.png", "潮汐练习室/雨点点名.lrc"):
        copy(args.practice / rel, folder / "Lessons" / rel)
    stage_guide(folder, version)
    files = {p.relative_to(folder).as_posix(): sha(p) for p in sorted(folder.rglob("*")) if p.is_file()}
    if args.ndi_runtime is not None:
        check(files[NDI_FILE] == NDI_SHA, "Staged NDI Runtime changed during assembly")
    check(set(p.name for p in folder.glob("*.exe")) == {args.app_name},
          "An unexpected application is visible at the root")
    for path in files:
        check(not any(c in path for c in "$![]"), f"Invalid WiX filename: {path}")
        path.encode("cp936")
    return version, files


def author(args, folder, version, files):
    """All components have HKCU keypaths. No service, Active Setup or custom action."""
    identity = "VoidCast." + args.edition
    reg = r"Software\VoidCast\Install" + "\\" + args.edition
    if args.test_root:
        # Separate product and upgrade family. Even the shell folders live under
        # the test directory; no production identity can be used in this mode.
        identity += ".Test." + identifier("", str(args.test_root))
        reg = "Software\\" + identity
    upgrade = guid(identity)
    # Keep the upgrade family stable, but publish a new Studio version for
    # every changed release. Only the exact installed MSI can perform repair.
    product_code = guid(identity + "|" + version)
    node = XML.SubElement
    wix = XML.Element("Wix", xmlns="http://schemas.microsoft.com/wix/2006/wi")
    prod = node(wix, "Product", Id=product_code, UpgradeCode=upgrade, Manufacturer="VoidCast",
                Name=args.product, Language="2052", Codepage="936", Version=version)
    node(prod, "Package", InstallScope="perUser", InstallPrivileges="limited", InstallerVersion="500",
         Compressed="yes", SummaryCodepage="936", Description=args.product)
    node(prod, "MajorUpgrade", Schedule="afterInstallInitialize",
         MigrateFeatures="no", DowngradeErrorMessage="已安装更高版本。")
    node(prod, "MediaTemplate", EmbedCab="yes", CompressionLevel="medium")
    node(prod, "Icon", Id="VoidCast.ico", SourceFile=str(folder / "assets/brand/voidcast-icon.ico"))
    for key, value in {"ARPPRODUCTICON": "VoidCast.ico", "ARPNOMODIFY": "1", "ARPNOREPAIR": "1",
                       "MSIRESTARTMANAGERCONTROL": "Disable", "REBOOT": "ReallySuppress"}.items():
        node(prod, "Property", Id=key, Value=value)
    location = node(prod, "Property", Id="INSTALLDIR", Secure="yes")
    node(location, "RegistrySearch", Id="ExistingInstall", Root="HKCU", Key=reg,
         Type="raw", Name="Location", Win64="yes")
    # Keep the explicit destination even if a stale registry entry survived
    # an earlier removal. The system uninstaller still needs the saved path.
    for name in ("InstallUISequence", "InstallExecuteSequence"):
        sequence = node(prod, name)
        node(sequence, "AppSearch", Before="CostInitialize").text = "NOT INSTALLDIR"
    node(prod, "Property", Id="VCDESKTOP", Value="1", Secure="yes")
    node(prod, "Property", Id="VCSTARTUP", Value="0", Secure="yes")
    tree = node(prod, "Directory", Id="TARGETDIR", Name="SourceDir")
    if args.test_root:
        node(prod, "Property", Id="VCTESTROOT", Value=str(args.test_root))
        qa_parent = node(tree, "Directory", Id="LocalAppDataFolder")
        sandbox = node(qa_parent, "Directory", Id="VCTESTROOT", Name="TestOnly")
        local = node(sandbox, "Directory", Id="TestLocal", Name="Local")
        shell = node(sandbox, "Directory", Id="TestMenu", Name="Menu")
        desktop = node(sandbox, "Directory", Id="TestDesktop", Name="Desktop")
        startup = node(sandbox, "Directory", Id="TestStartup", Name="Startup")
        node(prod, "Property", Id="ARPSYSTEMCOMPONENT", Value="1")
    else:
        local = node(tree, "Directory", Id="LocalAppDataFolder")
        shell = node(tree, "Directory", Id="ProgramMenuFolder")
        desktop = node(tree, "Directory", Id="DesktopFolder")
        startup = node(tree, "Directory", Id="StartupFolder")
    programs = node(local, "Directory", Id="UserPrograms", Name="Programs")
    vendor = node(programs, "Directory", Id="Vendor", Name="VoidCast")
    install = node(vendor, "Directory", Id="INSTALLDIR", Name=args.edition)
    menu = node(shell, "Directory", Id="ClientMenu", Name="VoidCast " + args.edition)
    feature = node(prod, "Feature", Id="Client", Title=args.product, Level="1", Absent="disallow")
    dirs = {"": install}
    to_remove = {id(d): d for d in (programs, vendor, install, menu)}

    if args.test_root:
        for d in (sandbox, local, shell, desktop, startup):
            to_remove[id(d)] = d

    def directory(rel):
        if rel not in dirs:
            parent, _, name = rel.rpartition("/")
            d = node(directory(parent), "Directory", Id=identifier("D", rel), Name=name)
            to_remove[id(d)] = d
            dirs[rel] = d
        return dirs[rel]

    def component(parent, label):
        cid = identifier("C", label)
        comp = node(parent, "Component", Id=cid, Guid=guid(identity + "|" + label), Win64="yes")
        node(comp, "RegistryValue", Root="HKCU", Key=reg, Name=cid,
             Type="integer", Value="1", KeyPath="yes")
        node(feature, "ComponentRef", Id=cid)
        return comp

    for rel in files:
        dirname, _, name = rel.rpartition("/")
        file = node(component(directory(dirname), rel), "File", Id=identifier("F", rel),
                    Name=name, Source=str(folder / rel), KeyPath="no")
        if name == args.app_name:
            file.set("Vital", "yes")

    shortcuts = component(install, "shortcuts")
    node(shortcuts, "RegistryValue", Root="HKCU", Key=reg, Name="Location",
         Type="string", Value="[INSTALLDIR]")
    node(shortcuts, "RegistryValue", Root="HKCU", Key=reg, Name="Desktop",
         Type="string", Value="[VCDESKTOP]")
    node(shortcuts, "RegistryValue", Root="HKCU", Key=reg, Name="Startup",
         Type="string", Value="[VCSTARTUP]")
    # Each option is independent. MSI re-evaluates transitive components when
    # repairing an installation, and owns their removal and rollback.
    optional = {}
    for label, folder_node, setting in (("desktop", desktop, "VCDESKTOP"),
                                        ("startup", startup, "VCSTARTUP")):
        comp = component(install, label)
        comp.set("Transitive", "yes")
        node(comp, "Condition").text = f'{setting} = "1"'
        optional[folder_node] = comp
    for d in to_remove.values():
        node(shortcuts, "RemoveFolder", Id="Rm" + d.get("Id"), Directory=d.get("Id"), On="uninstall")
    # Windows removes these only if empty. Never delete unknown files or operator profiles.
    def target(rel):
        return "[INSTALLDIR]" + rel.replace("/", "\\")

    def link(where, sid, name, description, args_string=None, document=None):
        attrs = dict(Id=sid, Directory=where.get("Id"), Name=name, Description=description,
                     WorkingDirectory="INSTALLDIR", Target=target(document or args.app_name))
        if not document:
            attrs.update(Icon="VoidCast.ico", IconIndex="0")
        if args_string:
            attrs["Arguments"] = args_string
        node(optional.get(where, shortcuts), "Shortcut", **attrs)

    name = "VoidCast " + args.edition
    link(desktop, "DesktopLaunch", name, "打开 " + name)
    link(startup, "StartupLaunch", name, "登录时打开 " + name)
    link(menu, "MenuLaunch", name, "打开 " + name)
    for i, lesson in enumerate(LESSONS):
        arg = '"--practice=' + target(f"Lessons/{lesson}/{lesson}.voidshow") + '"'
        link(menu, f"Practice{i}", lesson, "打开练习工程：" + lesson, arg)
    link(menu, "QuickStart", "使用指南", "打开使用指南", document="使用指南.txt")
    XML.indent(wix)
    return XML.tostring(wix, encoding="utf-8", xml_declaration=True), product_code, upgrade


def cs_string(text):
    return json.dumps(str(text), ensure_ascii=False)


def package_code(path):
    """Read the actual PackageCode assigned by WiX to this MSI (PID_REVNUMBER)."""
    from ctypes import (WinDLL, byref, c_uint, c_void_p, c_wchar_p, create_unicode_buffer)
    from ctypes.wintypes import DWORD

    api = WinDLL("msi.dll")
    summary = c_uint()
    get = api.MsiGetSummaryInformationW
    get.argtypes = (c_uint, c_wchar_p, c_uint, c_void_p)
    get.restype = c_uint
    rc = get(0, str(path), 0, byref(summary))
    check(rc == 0, f"Cannot open MSI summary: {rc}")
    try:
        query = api.MsiSummaryInfoGetPropertyW
        query.argtypes = (c_uint, c_uint, c_void_p, c_void_p, c_void_p, c_wchar_p, c_void_p)
        query.restype = c_uint
        value, length, kind = create_unicode_buffer(64), DWORD(64), c_uint()
        rc = query(summary, 9, byref(kind), None, None, value, byref(length))
        check(rc == 0 and kind.value == 30, f"Invalid MSI revision property: {rc}")
        code = "{" + str(uuid.UUID(value.value)).upper() + "}"
        check(code == value.value, "Expected an uppercase MSI package GUID")
        return code
    finally:
        api.MsiCloseHandle(summary)


def configure(args, version, code, upgrade, folder, files, msi):
    # No developer paths enter a release binary. Test-only data is generated
    # at compile time and cannot be enabled through an argument or environment.
    practice = "Lessons\\" + LESSONS[0] + "\\" + LESSONS[0] + ".voidshow"
    constants = {
        "Name": args.product,
        "Edition": args.edition,
        "Executable": args.app_name,
        "Lesson": practice,
        "Version": version,
        "Code": "{" + code + "}",
        "UpgradeCode": "{" + upgrade + "}",
        "PackageCode": package_code(msi),
        "MsiHash": sha(msi),
        "AppHash": files[args.app_name],
        "TestRoot": args.test_root or "",
    }
    size = sum((folder / p).stat().st_size for p in files)
    text = ('using System.Reflection;\n'
            '[assembly: AssemblyCompany("VoidCast")]\n'
            f'[assembly: AssemblyTitle("{args.product} 安装程序")]\n'
            f'[assembly: AssemblyProduct("{args.product}")]\n'
            f'[assembly: AssemblyVersion("{version}.0")]\n'
            f'[assembly: AssemblyFileVersion("{version}.0")]\n'
            'namespace VoidCast.Client {\n    static class Product {\n')
    for key, value in constants.items():
        text += f"        internal const string {key} = {cs_string(value)};\n"
    text += f"        internal const long InstalledBytes = {size}L;\n"
    text += f"        internal const long PayloadBytes = {msi.stat().st_size}L;\n"
    reg = ("Software\\VoidCast." + args.edition + ".Test." + identifier("", str(args.test_root))
           if args.test_root else "Software\\VoidCast\\Install\\" + args.edition)
    text += f"        internal const string InstallKey = {cs_string(reg)};\n"
    for label, entries in (
        ("Files", [key.replace("/", "\\") for key in files]),
        ("Digests", list(files.values())),
    ):
        text += "        internal static readonly string[] " + label + " = {\n"
        text += "".join(f"            {cs_string(entry)},\n" for entry in entries)
        text += "        };\n"
    text += "    }\n}\n"
    (args.out / "Product.cs").write_text(text, encoding="utf-8")
    return dict(version=version, name=args.product, variant=args.variant, test=bool(args.test_root),
                product_code=constants["Code"], upgrade_code=constants["UpgradeCode"],
                package_code=constants["PackageCode"], msi=constants["MsiHash"],
                installed_bytes=size, files=files, ndi_runtime=NDI_FILE in files)


def compile_setup(csc, out, icon, setup, with_ndi=False, test=False):
    defines = ["/define:NDI_RUNTIME"] if with_ndi else []
    if test:
        defines.append("/define:TEST_BUILD")
    invoke(csc, *defines, "/nologo", "/target:winexe", "/platform:x64", "/optimize+", "/debug-",
           "/utf8output", "/codepage:65001", "/deterministic+", "/warnaserror+", "/langversion:7.3",
           "/r:System.dll", "/r:System.Drawing.dll", "/r:System.Windows.Forms.dll", "/r:System.Core.dll",
           "/win32manifest:" + str(HERE / "app.manifest"), "/win32icon:" + str(icon),
           "/resource:Payload.msi,VoidCast.Payload", "/resource:" + str(HERE / "pulse.png") + ",VoidCast.Pulse",
           "/resource:" + str(icon.with_name("voidcast-logo-256.png")) + ",VoidCast.Mark",
           "/out:" + str(setup), "Product.cs", HERE / "Setup.cs", HERE / "Window.cs",
           HERE / "NdiRuntime.cs", HERE / "InstallPlan.cs", HERE / "Widgets.cs", HERE / "FolderPicker.cs", cwd=out)
    check(pe_subsystem(setup) == 2, "Setup must not open a console")


def resolve_csc(explicit):
    if explicit:
        return explicit.resolve(strict=True)
    for env in ("ProgramFiles(x86)", "ProgramFiles"):
        base = Path(os.environ.get(env, ".")) / "Microsoft Visual Studio"
        for path in sorted(base.glob("*/*/MSBuild/Current/Bin/Roslyn/csc.exe"), reverse=True):
            return path
    raise FileNotFoundError("Roslyn not found. Pass --csc <path to csc.exe>")


def parse_options(argv=None):
    cli = argparse.ArgumentParser(description=__doc__)
    for option in ("studio", "media", "notices", "wix", "out"):
        cli.add_argument("--" + option, type=Path, required=True)
    cli.add_argument("--practice", type=Path, default=HERE.parents[1] / "macos" / "Lessons",
                     help="Practice shows shared by Windows and macOS")
    cli.add_argument("--edition", choices=[EDITION], default=EDITION)
    cli.add_argument("--csc", type=Path)
    cli.add_argument("--ndi-runtime", type=Path, metavar="FILE",
                     help="Optional signed offline NDI 6 Runtime installer")
    cli.add_argument("--test-root", type=Path,
                     help="Produce a distinct non-deliverable isolated QA package")
    args = cli.parse_args(argv)
    args.variant = EDITION.lower()
    args.product = "VoidCast " + EDITION
    args.app_name = args.product + ".exe"
    if args.test_root:
        args.test_root = args.test_root.resolve()
        if (not re.fullmatch(r"vc-test-.+", args.test_root.name)
                or not args.test_root.is_absolute()
                or str(args.test_root).startswith("\\\\")
                or set(str(args.test_root)).intersection('[]!$"')):
            cli.error("Use a local test-only folder named vc-test-<id>")
        args.product += " (QA " + identifier("", str(args.test_root))[:8] + ")"
    return args


def main():
    args = parse_options()
    check(os.name == "nt" and sys.version_info >= (3, 11), "Requires Windows and Python 3.11+")
    for option in ("studio", "practice", "media", "notices", "wix"):
        setattr(args, option, getattr(args, option).resolve(strict=True))
    csc = resolve_csc(args.csc)
    args.out = args.out.resolve()
    args.out.mkdir(parents=True, exist_ok=False)
    folder = args.out / "Client"
    version, files = stage(args, folder)
    print(f"Verified {len(files)} client files: {args.product} {version} ({args.variant})", flush=True)
    xml, code, upgrade = author(args, folder, version, files)
    (args.out / "Product.wxs").write_bytes(xml)
    invoke(args.wix / "candle.exe", "-nologo", "-wx", "-arch", "x64",
           "-out", "Product.wixobj", "Product.wxs", cwd=args.out)
    # ICE91 is expected for current-user folders. The QA-only package pins
    # a test directory instead of using real shell folders (ICE48).
    excluded = ["-sice:ICE91"] + (["-sice:ICE48"] if args.test_root else [])
    invoke(args.wix / "light.exe", "-nologo", "-wx", *excluded,
           "-out", "Payload.msi", "Product.wixobj", cwd=args.out)
    msi = args.out / "Payload.msi"
    report = configure(args, version, code, upgrade, folder, files, msi)
    prefix = "TestOnly-" if args.test_root else ""
    exe = args.out / (prefix + "VoidCast-" + args.edition + "-Setup.exe")
    compile_setup(csc, args.out, folder / "assets/brand/voidcast-icon.ico", exe,
                  report["ndi_runtime"], report["test"])
    report["setup"] = sha(exe)
    (args.out / "verified-build.json").write_text(
        json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(f"{exe}\nSHA-256: {report['setup']}")


if __name__ == "__main__":
    main()
