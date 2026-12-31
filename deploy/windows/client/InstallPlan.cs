using Microsoft.Win32;
using Microsoft.Win32.SafeHandles;
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.IO;
using System.Linq;
using System.Runtime.InteropServices;
using System.Security;
using System.Text.RegularExpressions;

namespace VoidCast.Client
{
    internal sealed class InstallPlan
    {
        private const long MiB = 1024L * 1024L;
        private static readonly StringComparer Paths = StringComparer.OrdinalIgnoreCase;
        private static readonly Regex DeviceName = new Regex(
            @"^(?:AUX|CON|PRN|NUL|COM[0-9]|LPT[0-9])(?:\.|$)",
            RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);
        internal readonly string DirectoryName;
        internal readonly Mode Operation;
        internal readonly bool Desktop, Startup;
        internal readonly long Required, Available;
        internal string Studio => Path.Combine(DirectoryName, Product.Executable);
        internal static string Title => Path.GetFileNameWithoutExtension(Product.Executable);

        private InstallPlan(string folder, Mode mode, bool desktop, bool startup, long required, long free)
        {
            DirectoryName = folder;
            Operation = mode;
            Desktop = desktop;
            Startup = startup;
            Required = required;
            Available = free;
        }

        private static string Special(Environment.SpecialFolder folder, string testPath, bool optional = false)
        {
            string value = string.IsNullOrEmpty(Product.TestRoot)
                ? Environment.GetFolderPath(folder, folder == Environment.SpecialFolder.Startup
                    ? Environment.SpecialFolderOption.DoNotVerify : Environment.SpecialFolderOption.None)
                : Path.Combine(Product.TestRoot, testPath);
            if (string.IsNullOrEmpty(value) || !Path.IsPathRooted(value))
            {
                if (optional) return null;
                if (folder == Environment.SpecialFolder.DesktopDirectory)
                    throw new InstallProblem(3, "找不到桌面目录，请取消勾选桌面快捷方式。");
                if (folder == Environment.SpecialFolder.Startup)
                    throw new InstallProblem(3, "找不到 Windows 启动文件夹。请取消勾选开机自启动。");
                throw new InstallProblem(3, "找不到当前账户的 " + folder + " 目录。");
            }
            return value;
        }

        internal static string InitialFolder(Mode mode, out bool desktop)
        {
            desktop = true;
            if (mode != Mode.Install)
            {
                using (var key = Registry.CurrentUser.OpenSubKey(Product.InstallKey))
                {
                    string previous = key?.GetValue("Location") as string;
                    desktop = (key?.GetValue("Desktop") as string) != "0";
                    if (!string.IsNullOrEmpty(previous)) return previous.TrimEnd('\\');
                }
            }
            return Path.Combine(Special(Environment.SpecialFolder.LocalApplicationData, "Local"),
                                "Programs", "VoidCast", Product.Edition);
        }

        // Older installers did not create a startup link. A missing value, or
        // a link explicitly removed by the user, must never opt them back in.
        internal static bool StartupEnabled(Mode mode)
        {
            if (mode == Mode.Install) return false;
            using (var key = Registry.CurrentUser.OpenSubKey(Product.InstallKey))
                if ((key?.GetValue("Startup") as string) != "1") return false;
            string folder = Special(Environment.SpecialFolder.Startup, "Startup", true);
            return folder != null && File.Exists(Path.Combine(folder, Title + ".lnk"));
        }

        internal static string FromPicker(string selected)
        {
            // An empty folder selected or created in the dialog is already a destination.
            // If the user picks a drive or a shared parent, give the app its own folder.
            var path = new DirectoryInfo(selected);
            if (path.Parent == null || (!Paths.Equals(path.Name, Title)
                && Directory.EnumerateFileSystemEntries(path.FullName).Any()))
                return Path.Combine(path.FullName, Title);
            return path.FullName;
        }

        internal static string Size(long bytes)
        {
            return bytes >= 1024 * MiB ? (bytes / (1024d * MiB)).ToString("0.0") + " GB"
                : ((bytes + MiB - 1) / MiB) + " MB";
        }

        private static string[] DestinationFiles(Mode operation)
        {
#if !NDI_RUNTIME
            // MajorUpgrade also removes earlier, optional components. Include
            // their locks and rollback bytes, but never touch the system runtime.
            if (operation == Mode.Update)
            {
                using (var key = Registry.CurrentUser.OpenSubKey(Product.InstallKey))
                {
                    // WiX HKCU keypath: identifier("C", "Runtime/NDI 6 Runtime.exe").
                    if (key?.GetValue("Cc1d6e2a7095dc45273ea575e") is int installed && installed == 1)
                        return Product.Files.Concat(new[] {
                            @"Runtime\NDI 6 Runtime.exe", @"Licenses\NDI\NOTICE.txt"
                        }).ToArray();
                }
            }
#endif
            return Product.Files;
        }

        internal static void RecheckDestination(InstallPlan plan, Action<string> log = null)
        {
            string dir = Normalize(plan.DirectoryName);
            long existing = 0;
            var parent = FindParent(dir, true);
            if (plan.Operation == Mode.Install)
            {
                if (Paths.Equals(dir, parent.FullName) && Directory.EnumerateFileSystemEntries(dir).Any())
                    throw new InstallProblem(183, "安装目录中出现了新文件。请选择空文件夹。", dir);
            }
            else
            {
                if (!Paths.Equals(dir, Normalize(InitialFolder(plan.Operation, out _))))
                    throw new InstallProblem(1638, "安装位置已变化。请重新打开安装程序。");
                var files = DestinationFiles(plan.Operation);
                foreach (string folder in files.Select(Path.GetDirectoryName).Distinct(Paths))
                    if (!string.IsNullOrEmpty(folder)) FindParent(Path.Combine(dir, folder), true);
                foreach (string file in files)
                {
                    string path = Path.Combine(dir, file);
                    CheckFile(path);
                    if (File.Exists(path)) existing = checked(existing + new FileInfo(path).Length);
                }
            }
            // Extraction has already consumed its allocation. Re-evaluate the
            // rollback and installer cache on the current volumes just before MSI.
            CheckSpace(Path.GetPathRoot(dir), Path.GetPathRoot(Path.GetTempPath()),
                Path.GetPathRoot(Environment.SystemDirectory), existing,
                root => new DriveInfo(root).AvailableFreeSpace, out _, log ?? (_ => { }), true);
            CheckMenu(Path.Combine(Special(Environment.SpecialFolder.Programs, "Menu"), Title), plan.Operation);
            bool previous = false;
            if (plan.Operation != Mode.Install) InitialFolder(plan.Operation, out previous);
            CheckDesktop(plan.Desktop, previous);
            CheckStartup(plan.Startup, StartupEnabled(plan.Operation));
        }

        internal static string Normalize(string value)
        {
            string raw = (value ?? "").Trim().Replace('/', '\\');
            if (raw.Length < 3 || !Regex.IsMatch(raw, @"^[A-Za-z]:\\"))
                throw new InstallProblem(123, "请输入本机完整路径，例如 D:\\Apps\\" + Title + "。");
            string tail = raw.Substring(3).TrimEnd('\\');
            if (tail.Length == 0) throw new InstallProblem(123, "请选择文件夹，不能直接安装到盘符根目录。");
            foreach (string part in tail.Split('\\'))
            {
                if (part.Length == 0 || part.EndsWith(" ", StringComparison.Ordinal)
                    || part.EndsWith(".", StringComparison.Ordinal) || DeviceName.IsMatch(part)
                    || part.IndexOfAny(Path.GetInvalidFileNameChars()) >= 0)
                    throw new InstallProblem(123, "路径包含无效的文件夹名。请检查路径或点“浏览”。");
            }
            string path = Path.GetFullPath(raw).TrimEnd('\\');
            if (path.Length + 1 + Product.Files.Max(f => f.Length) >= 248)
                throw new InstallProblem(206, "路径太长。请选择层级更少的目录。");
            if (!string.IsNullOrEmpty(Product.TestRoot)
                && !path.StartsWith(Product.TestRoot + "\\", StringComparison.OrdinalIgnoreCase))
                throw new InstallProblem(5, "测试安装仅限指定的临时目录。");
            var drive = new DriveInfo(Path.GetPathRoot(path));
            if (drive.DriveType != DriveType.Fixed && drive.DriveType != DriveType.Removable
                && drive.DriveType != DriveType.Ram)
                throw new InstallProblem(15, "请选择可用的本机磁盘。");
            if (!drive.IsReady) throw new InstallProblem(21, drive.Name + " 暂不可用。");
            return path;
        }

        private static DirectoryInfo FindParent(string path, bool rejectLinks)
        {
            var chain = new Stack<DirectoryInfo>();
            for (var dir = new DirectoryInfo(path); dir != null; dir = dir.Parent) chain.Push(dir);
            DirectoryInfo last = null;
            while (chain.Count > 0)
            {
                var item = chain.Pop();
                FileAttributes attrs;
                try { attrs = File.GetAttributes(item.FullName); }
                catch (FileNotFoundException) { break; }
                catch (DirectoryNotFoundException) { break; }
                if ((attrs & FileAttributes.Directory) == 0)
                    throw new InstallProblem(183, item.Name + " 是文件。请选择其他目录。");
                if (rejectLinks && (attrs & FileAttributes.ReparsePoint) != 0)
                    throw new InstallProblem(123, item.Name + " 是链接。请选择本地文件夹。");
                last = item;
            }
            if (last == null) throw new InstallProblem(3, "找不到目录：" + path);
            return last;
        }

        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
        internal static extern SafeFileHandle CreateFileW(string path, uint access, uint share,
            IntPtr security, uint creation, uint flags, IntPtr template);

        [DllImport("kernel32.dll", ExactSpelling = true, CharSet = CharSet.Unicode, SetLastError = true)]
        private static extern bool CreateDirectoryW(string path, IntPtr security);

        private static void WriteTestFile(string path)
        {
            const uint GenericWrite = 0x40000000;
            const uint CreateNew = 1;
            const uint Hidden = 2;
            const uint DeleteOnClose = 0x04000000;
            using (var handle = CreateFileW(path, GenericWrite, 0, IntPtr.Zero, CreateNew,
                Hidden | DeleteOnClose, IntPtr.Zero))
            {
                if (handle.IsInvalid) throw new Win32Exception(Marshal.GetLastWin32Error());
                using (var stream = new FileStream(handle, FileAccess.Write))
                    stream.WriteByte(0);
            }
        }

        private static void CanWrite(string folder, string label, bool rejectLinks,
            HashSet<string> testedParents = null, bool needsSubfolder = false)
        {
            try
            {
                var parent = FindParent(folder, rejectLinks);
                bool exists = Paths.Equals(folder.TrimEnd('\\'), parent.FullName.TrimEnd('\\'));
                // A directory can allow new files but deny new subdirectories.
                if (exists)
                {
                    WriteTestFile(Path.Combine(parent.FullName, ".vc-" + Guid.NewGuid().ToString("N").Substring(0, 12)));
                    if (!needsSubfolder) return;
                }

                // Several missing package folders may share the same existing parent.
                if (testedParents != null && !testedParents.Add(parent.FullName)) return;
                string scratch = Path.Combine(parent.FullName, ".vc-" + Guid.NewGuid().ToString("N").Substring(0, 12));
                if (!CreateDirectoryW(scratch, IntPtr.Zero)) throw new Win32Exception(Marshal.GetLastWin32Error());
                try
                {
                    WriteTestFile(Path.Combine(scratch, "write.tmp"));
                }
                finally
                {
                    Directory.Delete(scratch);
                }
            }
            catch (PathTooLongException) { throw; }
            catch (Exception ex) when (ex is UnauthorizedAccessException || ex is SecurityException
                || ex is IOException || ex is Win32Exception)
            {
                int code = ex is Win32Exception native ? native.NativeErrorCode : ex.HResult & 0xffff;
                if (code == 112 || code == 39) throw new InstallProblem(112, label + "所在磁盘空间不足。", folder);
                throw new InstallProblem(5, label + "不可写。请检查权限或更换目录。", folder);
            }
        }

        private static FileAttributes? Attributes(string path)
        {
            try { return File.GetAttributes(path); }
            catch (FileNotFoundException) { return null; }
            catch (DirectoryNotFoundException) { return null; }
        }

        private static void CheckFile(string path)
        {
            var attributes = Attributes(path);
            if (!attributes.HasValue) return;
            FileAttributes attr = attributes.Value;
            string name = Path.GetFileName(path);
            if ((attr & (FileAttributes.ReparsePoint | FileAttributes.Directory)) != 0)
                throw new InstallProblem(183, "安装文件与已有目录或链接重名：" + name, path);
            if ((attr & FileAttributes.ReadOnly) != 0)
                throw new InstallProblem(5, name + " 是只读文件。请检查文件属性。", path);
            try
            {
                using (File.Open(path, FileMode.Open, FileAccess.ReadWrite, FileShare.None)) { }
            }
            catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException)
            {
                if (ex is UnauthorizedAccessException && !name.EndsWith(".exe", StringComparison.OrdinalIgnoreCase))
                    throw new InstallProblem(5, name + " 不可写。请检查文件权限。", path);
                string hint = Paths.Equals(name, Product.Executable)
                    ? "请保存工程并退出 " + Title + "。"
                    : "请关闭使用该文件的程序。";
                throw new InstallProblem(32, name + " 正在使用中。" + hint, path);
            }
        }

        internal static long CheckSpace(string target, string temp, string system,
            long existing, Func<string, long> free, out long usable, Action<string> log,
            bool extracted = false)
        {
            // Aggregate by volume. The staging directory and the destination
            // can both be outside the Windows Installer cache volume.
            var needed = new Dictionary<string, long>(Paths);
            Action<string, long> add = (root, bytes) => {
                needed.TryGetValue(root, out long n);
                needed[root] = checked(n + bytes);
            };
            add(target, checked(Product.InstalledBytes + existing));
            add(temp, (extracted ? 0L : Product.PayloadBytes) + 16 * MiB);
            // Embedded CABs are part of the MSI. Allow for the new cache
            // entry and a second working copy during repair or upgrade.
            add(system, checked(2L * Product.PayloadBytes + 256 * MiB));
            usable = 0;
            foreach (var item in needed)
            {
                long bytes = free(item.Key);
                if (Paths.Equals(target, item.Key)) usable = bytes;
                string detail = item.Key + "  所需 " + Size(item.Value) + "，可用 " + Size(bytes);
                bool cacheOnly = Paths.Equals(item.Key, system) && !Paths.Equals(target, system);
                if (cacheOnly) detail += "（含 Windows 安装缓存）";
                log(detail);
                if (bytes < item.Value)
                {
                    string volume = (cacheOnly ? "系统盘 " : "") + item.Key.TrimEnd('\\');
                    throw new InstallProblem(112, volume + " 空间不足，还需 " + Size(item.Value - bytes) + "。", detail);
                }
            }
            return needed[target];
        }

        private static void CheckMenu(string start, Mode mode)
        {
            var attrs = Attributes(start);
            if (!attrs.HasValue) return;
            if ((attrs.Value & (FileAttributes.Directory | FileAttributes.ReparsePoint)) != FileAttributes.Directory)
                throw new InstallProblem(183, "开始菜单中已有同名文件或链接，请先改名。", start);
            if (mode == Mode.Install)
            {
                if (Directory.EnumerateFileSystemEntries(start).Any())
                    throw new InstallProblem(183, "开始菜单已有同名文件夹。请先改名。", start);
                return;
            }

            // Only inspect the shortcuts created by build.py, not other user entries.
            CheckFile(Path.Combine(start, Title + ".lnk"));
            CheckFile(Path.Combine(start, "使用指南.lnk"));
            foreach (string file in Product.Files)
            {
                if (file.StartsWith(@"Lessons\", StringComparison.OrdinalIgnoreCase)
                    && Paths.Equals(Path.GetExtension(file), ".voidshow"))
                    CheckFile(Path.Combine(start, Path.GetFileNameWithoutExtension(file) + ".lnk"));
            }
        }

        private static string CheckDesktop(bool desktop, bool previous)
        {
            if (!desktop && !previous) return null;
            string folder = Special(Environment.SpecialFolder.DesktopDirectory, "Desktop", !desktop);
            if (folder == null || (!desktop && !Directory.Exists(folder))) return null;
            string link = Path.Combine(folder, Title + ".lnk");
            if (previous) CheckFile(link);
            else if (Attributes(link).HasValue)
                throw new InstallProblem(183, "桌面已有同名文件或文件夹。请改名或取消勾选。", link);
            return folder;
        }

        private static string CheckStartup(bool startup, bool previous)
        {
            if (!startup && !previous) return null;
            string folder = Special(Environment.SpecialFolder.Startup, "Startup");
            string link = Path.Combine(folder, Title + ".lnk");
            if (previous) CheckFile(link);
            else if (Attributes(link).HasValue)
                throw new InstallProblem(183, "启动文件夹中已有同名文件。请改名或取消勾选开机自启动。", link);
            return folder;
        }

        // A preview must not see another check's temporary entries or exclusive handles.
        private static readonly object CheckLock = new object();

        internal static InstallPlan Check(string path, bool desktop, Mode mode, Action<string> log)
        {
            return Check(path, desktop, mode, log, true);
        }

        internal static InstallPlan Check(string path, bool desktop, Mode mode, Action<string> log,
            bool installing, bool startup = false)
        {
            lock (CheckLock) return Evaluate(path, desktop, mode, log, installing, startup);
        }

        private static InstallPlan Evaluate(string path, bool desktop, Mode mode, Action<string> log,
            bool installing, bool startup)
        {
            try
            {
                string dir = Normalize(path);
                bool previousDesktop = false;
                if (mode != Mode.Install && !Paths.Equals(dir, Normalize(InitialFolder(mode, out previousDesktop))))
                    throw new InstallProblem(1638, "安装位置已变化。请重新打开安装程序。");
                log("安装位置  " + dir);
                string temp = Path.GetTempPath();
                string start = Path.Combine(Special(Environment.SpecialFolder.Programs, "Menu"), Title);
                var parent = FindParent(dir, true);
                var files = DestinationFiles(mode);
                var subfolders = files.Select(Path.GetDirectoryName).Where(f => !string.IsNullOrEmpty(f))
                    .Distinct(Paths).Select(f => Path.Combine(dir, f)).ToArray();
                long existing = 0;
                if (mode == Mode.Install)
                {
                    if (Paths.Equals(dir, parent.FullName) && Directory.EnumerateFileSystemEntries(dir).Any())
                        throw new InstallProblem(183, "目录中已有文件。请选择空文件夹。", dir);
                }
                else
                {
                    foreach (string folder in subfolders) FindParent(folder, true);
                    foreach (string rel in files)
                    {
                        string file = Path.Combine(dir, rel);
                        CheckFile(file);
                        if (File.Exists(file)) existing += new FileInfo(file).Length;
                    }
                }
                CheckMenu(start, mode);
                string desk = CheckDesktop(desktop, previousDesktop);
                string login = CheckStartup(startup, StartupEnabled(mode));
                log("文件占用检查通过");
                long required = CheckSpace(Path.GetPathRoot(dir), Path.GetPathRoot(temp),
                    Path.GetPathRoot(Environment.SystemDirectory), existing,
                    root => new DriveInfo(root).AvailableFreeSpace, out long available, log);

                var testedParents = new HashSet<string>(Paths);
                CanWrite(dir, "安装目录", true, testedParents, mode == Mode.Install && subfolders.Length > 0);
                if (mode != Mode.Install)
                    foreach (string folder in subfolders) CanWrite(folder, "安装子目录", true, testedParents);
                if (installing)
                {
                    CanWrite(temp, "临时目录", false, needsSubfolder: true);
                    CanWrite(start, "开始菜单目录", false);
                    if (desktop) CanWrite(desk, "桌面目录", false);
                    if (login != null) CanWrite(login, "启动文件夹", false);
                }
                log(installing ? "目录写入检查通过" : "安装目录可写");
                return new InstallPlan(dir, mode, desktop, startup, required, available);
            }
            catch (InstallProblem) { throw; }
            catch (PathTooLongException) { throw new InstallProblem(206, "路径太长。请缩短安装路径。"); }
            catch (UnauthorizedAccessException) { throw new InstallProblem(5, "无法访问此目录。请检查权限。", path); }
            catch (Exception ex) when (ex is IOException || ex is ArgumentException || ex is NotSupportedException || ex is SecurityException)
            {
                throw new InstallProblem(ex.HResult & 0xffff, "无法访问此路径。请检查磁盘和目录。", path);
            }
        }
    }
}
