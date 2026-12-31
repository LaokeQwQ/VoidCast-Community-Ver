using System;
using System.IO;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

namespace VoidCast.Client
{
    internal static class FolderPicker
    {
        private const uint FOS_NOCHANGEDIR = 0x8;
        private const uint FOS_PICKFOLDERS = 0x20;
        private const uint FOS_FORCEFILESYSTEM = 0x40;
        private const uint FOS_PATHMUSTEXIST = 0x800;
        private const uint FOS_DONTADDTORECENT = 0x02000000;
        private const uint SIGDN_FILESYSPATH = 0x80058000;
        private const int Cancelled = unchecked((int)0x800704C7);

        internal static string Choose(IWin32Window owner, string initialPath)
        {
            if (Thread.CurrentThread.GetApartmentState() != ApartmentState.STA)
                throw new InvalidOperationException("无法在后台打开文件夹选择窗口。请手动输入安装位置。");

            IFileOpenDialog dialog = null;
            IShellItem initial = null;
            IShellItem selected = null;
            try
            {
                dialog = (IFileOpenDialog)new FileOpenDialog();
                dialog.GetOptions(out uint options);
                dialog.SetOptions(options | FOS_NOCHANGEDIR | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST | FOS_DONTADDTORECENT);
                dialog.SetTitle("选择安装位置");
                dialog.SetOkButtonLabel("选择文件夹");

                string start = LocalFolder(initialPath, true)
                    ?? LocalFolder(Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData), false);
                if (start != null)
                {
                    Guid iid = typeof(IShellItem).GUID;
                    Marshal.ThrowExceptionForHR(SHCreateItemFromParsingName(start, IntPtr.Zero, ref iid, out initial));
                    dialog.SetFolder(initial);
                }

                int status = dialog.Show(owner == null ? IntPtr.Zero : owner.Handle);
                if (status == Cancelled) return null;
                Marshal.ThrowExceptionForHR(status);

                dialog.GetResult(out selected);
                selected.GetDisplayName(SIGDN_FILESYSPATH, out string path);
                return LocalFolder(path, false)
                    ?? throw new IOException("请选择本机磁盘上已有的文件夹。");
            }
            catch (COMException ex)
            {
                throw new InvalidOperationException("无法打开文件夹选择窗口：" + ex.Message, ex);
            }
            finally
            {
                if (selected != null) Marshal.ReleaseComObject(selected);
                if (initial != null) Marshal.ReleaseComObject(initial);
                if (dialog != null) Marshal.ReleaseComObject(dialog);
            }
        }

        private static string LocalFolder(string path, bool allowParent)
        {
            if (string.IsNullOrEmpty(path)) return null;
            path = path.Replace('/', '\\');
            if (path.Length < 3 || path[1] != ':' || path[2] != '\\') return null;
            try
            {
                DriveType drive = new DriveInfo(path.Substring(0, 3)).DriveType;
                if (drive != DriveType.Fixed && drive != DriveType.Removable && drive != DriveType.Ram)
                    return null;

                string full = Path.GetFullPath(path);
                // The default install folder may not exist until the first install.
                while (!string.IsNullOrEmpty(full))
                {
                    if (Directory.Exists(full)) return full;
                    if (!allowParent) break;
                    full = Path.GetDirectoryName(full);
                }
                return null;
            }
            catch (Exception ex) when (ex is ArgumentException || ex is NotSupportedException || ex is IOException)
            {
                return null;
            }
        }

        [DllImport("shell32.dll", CharSet = CharSet.Unicode, ExactSpelling = true)]
        private static extern int SHCreateItemFromParsingName(string path, IntPtr context,
            ref Guid iid, out IShellItem item);

        [ComImport, Guid("DC1C5A9C-E88A-4DDE-A5A1-60F82A20AEF7")]
        private class FileOpenDialog { }

        // Keep the inherited IModalWindow and IFileDialog slots in native order.
        [ComImport, Guid("D57C7288-D4AD-4768-BE02-9D969532D960")]
        [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IFileOpenDialog
        {
            [PreserveSig] int Show(IntPtr owner);
            void SetFileTypes(uint count, IntPtr filters);
            void SetFileTypeIndex(uint index);
            void GetFileTypeIndex(out uint index);
            void Advise(IntPtr events, out uint cookie);
            void Unadvise(uint cookie);
            void SetOptions(uint options);
            void GetOptions(out uint options);
            void SetDefaultFolder(IShellItem item);
            void SetFolder(IShellItem item);
            void GetFolder(out IShellItem item);
            void GetCurrentSelection(out IShellItem item);
            void SetFileName([MarshalAs(UnmanagedType.LPWStr)] string name);
            void GetFileName([MarshalAs(UnmanagedType.LPWStr)] out string name);
            void SetTitle([MarshalAs(UnmanagedType.LPWStr)] string title);
            void SetOkButtonLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
            void SetFileNameLabel([MarshalAs(UnmanagedType.LPWStr)] string label);
            void GetResult(out IShellItem item);
        }

        [ComImport, Guid("43826D1E-E718-42EE-BC55-A1E261C37BFE")]
        [InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
        private interface IShellItem
        {
            void BindToHandler(IntPtr context, ref Guid handler, ref Guid iid, out IntPtr result);
            void GetParent(out IShellItem item);
            void GetDisplayName(uint type, [MarshalAs(UnmanagedType.LPWStr)] out string name);
        }
    }
}
