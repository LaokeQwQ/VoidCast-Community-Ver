// VoidCast client installer. The Windows Installer service owns all installed
// files, shell links, rollback, upgrade and removal. No launcher is installed.
using System;
using Microsoft.Win32;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using System.Windows.Forms;

namespace VoidCast.Client
{
    internal static class Program
    {
        [STAThread]
        private static int Main()
        {
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);
            using (var gate = new Mutex(true, @"Local\VoidCast-" + Product.UpgradeCode, out bool own))
            {
                if (!own)
                {
                    MessageBox.Show("安装程序已打开。", Product.Name,
                        MessageBoxButtons.OK, MessageBoxIcon.Information);
                    return 1618;
                }
                try
                {
                    using (var form = new SetupWindow())
                    {
                        Application.Run(form);
                        return form.Result;
                    }
                }
                catch (Exception)
                {
                    MessageBox.Show("无法打开安装程序。请将安装包保存到本机后重试。", Product.Name,
                        MessageBoxButtons.OK, MessageBoxIcon.Error);
                    return 1603;
                }
            }
        }
    }

    internal sealed class InstallProblem : Exception
    {
        internal readonly int Code;
        internal readonly string Detail;
        internal readonly bool CloseOnly;
        internal InstallProblem(int code, string message, string detail = null, bool closeOnly = false) : base(message)
        {
            Code = code;
            Detail = detail;
            CloseOnly = closeOnly;
        }
    }

    internal enum Mode { Install, Update, Repair }

    internal sealed class Setup
    {
        [UnmanagedFunctionPointer(CallingConvention.Winapi)]
        private delegate int Handler(IntPtr context, uint type, uint record);

        [DllImport("msi.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern int MsiQueryProductStateW(string code);
        [DllImport("msi.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern uint MsiEnumRelatedProductsW(string upgrade, uint reserved, uint index, StringBuilder code);
        [DllImport("msi.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern uint MsiGetProductInfoW(string code, string property, StringBuilder value, ref uint length);
        [DllImport("msi.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern uint MsiInstallProductW(string msi, string options);
        [DllImport("msi.dll", ExactSpelling = true)]
        private static extern int MsiSetInternalUI(int level, IntPtr owner);
        [DllImport("msi.dll", ExactSpelling = true)]
        private static extern uint MsiSetExternalUIRecord(Handler callback, uint filter, IntPtr context, IntPtr previous);
        [DllImport("msi.dll", ExactSpelling = true)]
        private static extern int MsiRecordGetInteger(uint record, uint field);

        [DllImport("msi.dll", ExactSpelling = true, CharSet = CharSet.Unicode)]
        private static extern uint MsiRecordGetStringW(uint record, uint field, StringBuilder value, ref uint length);

        private const uint Progress = 0x0A000000, FilesInUse = 0x05000000, RmFilesInUse = 0x19000000;
        private const uint ActionStart = 0x08000000, ActionData = 0x09000000, Error = 0x01000000;
        private const uint Filter = (1u << 10) | (1u << 5) | (1u << 25) | (1u << 8) | (1u << 9) | (1u << 1);
        private readonly CancellationToken cancel;
        private readonly Action<string, int> update;
        private readonly Action<string> log;
        private bool stopping, blocked, executing, updating, removing, copying, outOfSpace;
        private long ticks, total;
        private int shown = -1;
        private string action = "", lastFile = "";

        internal Setup(CancellationToken cancel, Action<string, int> update, Action<string> log)
        {
            this.cancel = cancel;
            this.update = update;
            this.log = log;
        }

        internal static Mode Detect()
        {
            bool same = MsiQueryProductStateW(Product.Code) == 5;
            bool older = false;
            var result = new StringBuilder(39);
            for (uint i = 0; ; ++i)
            {
                uint rc = MsiEnumRelatedProductsW(Product.UpgradeCode, 0, i, result);
                if (rc == 259) break;
                if (rc != 0) throw MsiError(rc);
                string code = result.ToString();
                if (MsiQueryProductStateW(code) != 5) continue;
                var version = new StringBuilder(64);
                uint length = (uint)version.Capacity;
                rc = MsiGetProductInfoW(code, "VersionString", version, ref length);
                if (rc != 0) throw MsiError(rc);
                if (new Version(version.ToString()) > new Version(Product.Version))
                    throw new InstallProblem(1638, "已安装更高版本",
                        "本机版本  " + version, closeOnly: true);
                older = true;
            }
            if (same)
            {
                // A matching ProductCode only establishes the version. Do not pass
                // another build to Windows Installer as the original repair source.
                var installed = new StringBuilder(64);
                uint length = (uint)installed.Capacity;
                uint rc = MsiGetProductInfoW(Product.Code, "PackageCode", installed, ref length);
                if (rc != 0) throw MsiError(rc);
                if (!String.Equals(installed.ToString(), Product.PackageCode, StringComparison.OrdinalIgnoreCase))
                    throw new InstallProblem(1638, "这份安装包不能修复当前版本",
                        "请用原安装包修复，或安装更高版本。", closeOnly: true);
            }
            if (same || older)
            {
                using (var key = Registry.CurrentUser.OpenSubKey(Product.InstallKey))
                    if (string.IsNullOrWhiteSpace(key?.GetValue("Location") as string))
                        throw new InstallProblem(3, "找不到原安装位置。请先在 Windows 设置中卸载旧版。");
            }
            return same ? Mode.Repair : older ? Mode.Update : Mode.Install;
        }

        private static InstallProblem MsiError(uint value)
        {
            string message;
            switch (value)
            {
                case 32: message = "文件正在使用中。请保存工程并退出 VoidCast。"; break;
                case 112: case 1307: message = "磁盘空间不足。请检查系统盘和安装盘后重试。"; break;
                case 1601: case 1719: message = "Windows 安装服务暂不可用。请重新启动电脑后再试。"; break;
                case 1602: message = "安装已取消。"; break;
                case 1618: message = "其他软件正在安装。请在安装结束后重试。"; break;
                case 1619: case 1620: message = "无法读取安装包。请重新获取完整的安装程序后重试。"; break;
                case 1625: message = "这台电脑限制了软件安装，请联系管理员。"; break;
                case 1638: message = "已安装更高版本。"; break;
                default: message = "请关闭 VoidCast，检查磁盘空间和安装权限后再试。"; break;
            }
            return new InstallProblem((int)value, message);
        }

        private void Report(string message, int done)
        {
            if (done <= shown) return;
            shown = done;
            update(message, done);
        }

        private static string Field(uint record, uint index)
        {
            var text = new StringBuilder(512);
            uint length = (uint)text.Capacity;
            return MsiRecordGetStringW(record, index, text, ref length) == 0 ? text.ToString() : "";
        }

        private void ShowAction(uint record)
        {
            action = Field(record, 1);
            // MSI first schedules the actions, then repeats them with filenames.
            if (stopping || blocked) return;
            if (action == "RemoveExistingProducts" && updating && !removing)
            {
                removing = true;
                log("卸载上一版本");
                Report("移除旧版本", 17);
            }
            // On upgrade MSI also reports the nested uninstall session. A
            // scheduled InstallFiles is not evidence that a file was copied.
            if (action == "InstallInitialize") { executing = false; return; }
            if (action == "InstallFinalize") { executing = true; return; }
            if (!executing || !copying) return;
            switch (action)
            {
                case "CreateShortcuts": log("创建快捷方式"); break;
                case "WriteRegistryValues": log("保存安装位置和快捷方式设置"); break;
                case "RegisterProduct": log("注册卸载信息"); break;
            }
        }

        private int OnRecord(IntPtr context, uint type, uint record)
        {
            // Never allow a managed exception to unwind through Windows Installer.
            try
            {
                uint kind = type & 0xFF000000;
                if (kind == FilesInUse || kind == RmFilesInUse)
                {
                    blocked = true;
                    return 2; // IDCANCEL: do not force an application to close
                }
                if (kind == Error)
                {
                    int error = MsiRecordGetInteger(record, 1);
                    if (error == 1307 || error == 112) outOfSpace = true;
                    if (error > 0) log("Windows Installer 错误 " + error);
                }
                if (kind == ActionStart) ShowAction(record);
                if (kind == ActionData && executing && !stopping && !blocked && action == "InstallFiles")
                {
                    string name = Path.GetFileName(Field(record, 1));
                    if (!string.IsNullOrWhiteSpace(name) && lastFile != name && !name.Contains("[1]"))
                    {
                        if (!copying) { copying = true; log("复制程序文件"); }
                        log("复制  " + name);
                        lastFile = name;
                    }
                }
                if (kind != Progress) return 0;
                if (cancel.IsCancellationRequested && !stopping)
                {
                    stopping = true;
                    return 2;
                }
                if (stopping || blocked) return 0;
                int code = MsiRecordGetInteger(record, 1);
                int amount = MsiRecordGetInteger(record, 2);
                if (amount < 0) return 0;
                switch (code)
                {
                    case 0:
                        // Ignore cost estimation and backward rollback ticks.
                        total = MsiRecordGetInteger(record, 3) == 0 &&
                                MsiRecordGetInteger(record, 4) == 0 ? amount : 0;
                        ticks = 0;
                        break;
                    case 2: ticks += amount; break;
                    case 3: total += amount; break;
                }
                if (total > 0 && ticks > 0)
                {
                    int pct = (int)Math.Min(83L, 17L + 66L * ticks / total);
                    if (!updating || copying)
                        Report(pct < 80 ? "安装程序文件" : "写入安装信息", pct);
                }
            }
            catch (Exception) { return 0; }
            return 0;
        }

        internal static string Hex(byte[] bytes) => BitConverter.ToString(bytes).Replace("-", "").ToLowerInvariant();

        private void Extract(string file)
        {
            using (var embedded = Assembly.GetExecutingAssembly().GetManifestResourceStream("VoidCast.Payload"))
            using (var hash = SHA256.Create())
            using (var stream = new FileStream(file, FileMode.CreateNew, FileAccess.Write, FileShare.None))
            {
                if (embedded == null || embedded.Length == 0) throw MsiError(1620);
                byte[] buffer = new byte[1024 * 256];
                for (;;)
                {
                    cancel.ThrowIfCancellationRequested();
                    int count = embedded.Read(buffer, 0, buffer.Length);
                    if (count == 0) break;
                    stream.Write(buffer, 0, count);
                    hash.TransformBlock(buffer, 0, count, buffer, 0);
                    Report("校验安装包", (int)(15L * stream.Position / embedded.Length));
                }
                hash.TransformFinalBlock(new byte[0], 0, 0);
                stream.Flush(true);
                if (Hex(hash.Hash) != Product.MsiHash) throw MsiError(1620);
            }
        }

        private uint Install(string file, InstallPlan plan)
        {
            updating = plan.Operation == Mode.Update;
            int previous = MsiSetInternalUI(2, IntPtr.Zero); // INSTALLUILEVEL_NONE
            Handler handler = OnRecord;
            try
            {
                uint rc = MsiSetExternalUIRecord(handler, Filter, IntPtr.Zero, IntPtr.Zero);
                if (rc != 0) throw MsiError(rc);
                string options = "REBOOT=ReallySuppress MSIRESTARTMANAGERCONTROL=Disable";
                // The MSI API takes a property list, not a shell command. Normalize
                // rejects quotes and strips trailing backslashes before this boundary.
                options += " INSTALLDIR=\"" + plan.DirectoryName + "\" VCDESKTOP=" + (plan.Desktop ? "1" : "0");
                options += " VCSTARTUP=" + (plan.Startup ? "1" : "0");
                if (plan.Operation == Mode.Repair)
                    options += " REINSTALL=ALL REINSTALLMODE=vaus";
                return MsiInstallProductW(file, options);
            }
            finally
            {
                MsiSetExternalUIRecord(null, 0, IntPtr.Zero, IntPtr.Zero);
                MsiSetInternalUI(previous, IntPtr.Zero);
                GC.KeepAlive(handler);
            }
        }

        private void Verify(InstallPlan plan)
        {
            long bytes = 0;
            Report("校验已安装文件", 84);
            for (int i = 0; i < Product.Files.Length; i++)
            {
                string rel = Product.Files[i];
                string path = Path.Combine(plan.DirectoryName, rel);
                try
                {
                    using (var file = File.OpenRead(path))
                    using (var hash = SHA256.Create())
                    {
                        if (Hex(hash.ComputeHash(file)) != Product.Digests[i])
                            throw new InstallProblem(13, Path.GetFileName(path) + " 校验失败。请修复安装。", path);
                        bytes += file.Length;
                    }
                }
                catch (IOException ex)
                {
                    throw new InstallProblem(ex.HResult & 0xffff, "无法读取 " + Path.GetFileName(path) + "。请修复安装。", path);
                }
                log("校验通过  " + rel);
                Report("校验已安装文件", (int)(84L + 15L * bytes / Product.InstalledBytes));
            }
        }

        internal int Run(InstallPlan plan)
        {
            cancel.ThrowIfCancellationRequested();
            if (Detect() != plan.Operation)
                throw new InstallProblem(1638, "安装状态已变化。请重新打开安装程序。");
            InstallPlan.Check(plan.DirectoryName, plan.Desktop, plan.Operation, log, true, plan.Startup);
            string scratch = Path.Combine(Path.GetTempPath(), "VoidCast-" + Guid.NewGuid().ToString("N"));
            string file = Path.Combine(scratch, "VoidCast-" + Product.Edition + ".msi");
            Directory.CreateDirectory(scratch);
            try
            {
                log("解包  " + Path.GetFileName(file));
                Extract(file);
                cancel.ThrowIfCancellationRequested();
                log("安装包校验通过");
                Report("准备安装", 16);
                // The extraction may take seconds on a removable drive. Recheck
                // the selected destination before committing any files.
                if (Detect() != plan.Operation)
                    throw new InstallProblem(1638, "安装状态已变化。请重新打开安装程序。");
                InstallPlan.RecheckDestination(plan, log);
                cancel.ThrowIfCancellationRequested();
                uint code = Install(file, plan);
                log("Windows Installer 返回 " + code);
                if (blocked) throw MsiError(32);
                if (code != 0 && code != 3010)
                    throw MsiError(outOfSpace ? 112u : code);
                if (code == 0) Verify(plan);
                Report("完成", 100);
                return (int)code;
            }
            finally
            {
                try { File.Delete(file); Directory.Delete(scratch); }
                catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException)
                {
                    log("临时目录未清理  " + scratch);
                }
            }
        }

        internal static void Open(InstallPlan plan)
        {
            using (Process process = Process.Start(new ProcessStartInfo {
                FileName = plan.Studio,
                WorkingDirectory = plan.DirectoryName,
                UseShellExecute = false
            }))
            {
                if (process == null) throw new InvalidOperationException();
            }
        }
    }
}
