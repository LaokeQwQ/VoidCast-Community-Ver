#if NDI_RUNTIME
using Microsoft.Win32.SafeHandles;
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Security;
using System.Security.Cryptography;
using System.Text;

namespace VoidCast.Client
{
    // The MSI owns the original installer, not the system-wide NDI runtime.
    internal static class NdiRuntime
    {
        private const string RelativePath = @"Runtime\NDI 6 Runtime.exe";
        private const long InstallerSize = 11277792;
        internal const string Deferred = "可稍后按 F8 安装运行库。";
        internal const string Detected = "已检测到运行库。";

        // Same Windows locations as internal/media/ndi. Read headers only:
        // never load a third-party DLL into the setup process.
        internal static bool Installed(string folder)
        {
            string programs = Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles);
            foreach (string version in new[] { "6", "5" })
            {
                string key = "NDI_RUNTIME_DIR_V" + version;
                foreach (EnvironmentVariableTarget scope in new[] {
                    EnvironmentVariableTarget.Process, EnvironmentVariableTarget.User, EnvironmentVariableTarget.Machine })
                {
                    try { if (HasLibrary(Environment.GetEnvironmentVariable(key, scope))) return true; }
                    catch (SecurityException) { }
                }
                string root = Path.Combine(programs, "NDI", "NDI " + version + " Runtime");
                if (HasLibrary(Path.Combine(root, "v" + version)) || HasLibrary(root)) return true;
            }
            return HasLibrary(Path.Combine(folder, "Runtime", "ndi"));
        }

        internal static bool HasLibrary(string directory)
        {
            if (string.IsNullOrWhiteSpace(directory) || directory.Length < 3 ||
                directory[1] != ':' || (directory[2] != '\\' && directory[2] != '/')) return false;
            foreach (string name in new[] { "Processing.NDI.Lib.x64.dll", "Processing.NDI.Lib.v6.x64.dll" })
            {
                try
                {
                    var drive = new DriveInfo(Path.GetPathRoot(directory));
                    if (drive.DriveType != DriveType.Fixed && drive.DriveType != DriveType.Removable
                        && drive.DriveType != DriveType.Ram) return false;
                    using (var file = File.OpenRead(Path.Combine(directory, name)))
                    using (var reader = new BinaryReader(file))
                    {
                        if (file.Length < 64 || reader.ReadUInt16() != 0x5a4d) continue;
                        file.Position = 60;
                        int offset = reader.ReadInt32();
                        if (offset < 64 || offset > file.Length - 26) continue;
                        file.Position = offset;
                        if (reader.ReadUInt32() != 0x4550 || reader.ReadUInt16() != 0x8664) continue;
                        file.Position = offset + 22;
                        if ((reader.ReadUInt16() & 0x2000) != 0 && reader.ReadUInt16() == 0x20b) return true;
                    }
                }
                catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException ||
                    ex is SecurityException || ex is ArgumentException || ex is NotSupportedException) { }
            }
            return false;
        }

        // Keep every directory and the file open without delete sharing from
        // validation through launch. Never follow a junction or file symlink.
        [StructLayout(LayoutKind.Sequential)]
        private struct FileInfo
        {
            internal FileAttributes Attributes;
            internal System.Runtime.InteropServices.ComTypes.FILETIME Created, Accessed, Written;
            internal uint Volume, SizeHigh, SizeLow, Links, IndexHigh, IndexLow;
        }

        [DllImport("kernel32.dll", ExactSpelling = true, SetLastError = true)]
        private static extern bool GetFileInformationByHandle(SafeFileHandle file, out FileInfo value);

        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern uint GetFinalPathNameByHandleW(SafeFileHandle file, StringBuilder path, uint count, uint flags);

        internal sealed class VerifiedInstaller : IDisposable
        {
            private readonly Stack<IDisposable> locks = new Stack<IDisposable>();
            internal readonly string FileName;

            internal VerifiedInstaller(string folder)
            {
                FileName = Path.Combine(InstallPlan.Normalize(folder), RelativePath);
                try
                {
                    var chain = new Stack<string>();
                    for (var parent = Directory.GetParent(FileName); parent != null; parent = parent.Parent)
                        chain.Push(parent.FullName);
                    while (chain.Count != 0) Lock(chain.Pop(), true);
                    var stream = new FileStream(Lock(FileName, false), FileAccess.Read);
                    locks.Push(stream);
                    int index = Array.IndexOf(Product.Files, RelativePath);
                    using (var hash = SHA256.Create())
                        if (index < 0 || stream.Length != InstallerSize ||
                            Setup.Hex(hash.ComputeHash(stream)) != Product.Digests[index])
                            throw new InvalidDataException("运行库安装包校验失败。");
                }
                catch { Dispose(); throw; }
            }

            private SafeFileHandle Lock(string name, bool directory)
            {
                const uint Read = 0x80000000, OpenExisting = 3, NoFollow = 0x00200000, BackupSemantics = 0x02000000;
                var file = InstallPlan.CreateFileW(name, Read, (uint)(directory ? FileShare.ReadWrite : FileShare.Read),
                    IntPtr.Zero, OpenExisting, NoFollow | BackupSemantics, IntPtr.Zero);
                locks.Push(file);
                if (file.IsInvalid || !GetFileInformationByHandle(file, out FileInfo info))
                    throw new Win32Exception(Marshal.GetLastWin32Error());
                if ((info.Attributes & (FileAttributes.Directory | FileAttributes.ReparsePoint)) !=
                    (directory ? FileAttributes.Directory : 0) || (!directory && info.Links != 1))
                    throw new InvalidDataException("运行库安装路径含链接。");
                var canonical = new StringBuilder(512);
                uint length = GetFinalPathNameByHandleW(file, canonical, (uint)canonical.Capacity, 0);
                if (length == 0 || length >= canonical.Capacity ||
                    !String.Equals(canonical.ToString(), @"\\?\" + name, StringComparison.OrdinalIgnoreCase))
                    throw new InvalidDataException("运行库安装路径不一致。");
                return file;
            }

            public void Dispose()
            {
                while (locks.Count != 0) locks.Pop().Dispose();
            }
        }

        internal static string Complete(string directory, bool selected, int msiCode, Action<string> log)
        {
            try
            {
                if (msiCode != 0) return "重启电脑后，可按 F8 检查运行库。";
                if (Installed(directory)) return Detected;
                if (!selected || !string.IsNullOrEmpty(Product.TestRoot)) return Deferred;
#if TEST_BUILD
                return Deferred;
#else
                using (var installer = new VerifiedInstaller(directory))
                {
                    log("运行库安装包校验通过");
                    int exit = RunWizard(installer);
                    log("原厂向导返回 " + exit);
                    return Outcome(exit, Installed(directory));
                }
#endif
            }
            catch (Win32Exception ex) when (ex.NativeErrorCode == 1223)
            {
                return "已取消运行库安装。可按 F8 补装。";
            }
            catch (Exception ex)
            {
                log("运行库安装未完成  " + ex.Message);
                return "未能完成运行库安装。可按 F8 重试。";
            }
        }

        internal static string Outcome(int exit, bool detected)
        {
            if (exit == 3010) return "重启电脑后，可按 F8 检查运行库。";
            if (exit == 0 && detected) return Detected;
            return "未确认运行库安装完成。可按 F8 检查。";
        }

#if !TEST_BUILD
        // No arguments: the original wizard owns UAC, licence consent and cancel.
        private static int RunWizard(VerifiedInstaller installer)
        {
            using (var process = Process.Start(new ProcessStartInfo {
                FileName = installer.FileName,
                WorkingDirectory = Environment.SystemDirectory,
                UseShellExecute = true
            }))
            {
                if (process == null) throw new InvalidOperationException();
                process.WaitForExit();
                return process.ExitCode;
            }
        }
#endif
    }
}
#endif
