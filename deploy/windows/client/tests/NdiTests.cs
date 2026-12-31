#if !TEST_BUILD || !NDI_RUNTIME
#error Test the bundled setup with the vendor launcher compiled out.
#endif
using System;
using System.IO;

namespace VoidCast.Client
{
    internal static class NdiTests
    {
        private static int checks;
        private static void Expect(bool ok, string message)
        {
            if (!ok) throw new Exception(message);
            ++checks;
        }

        private static bool Refused(Action operation)
        {
            try { operation(); return false; }
            catch (Exception ex) when (ex is IOException || ex is InvalidDataException ||
                ex is System.ComponentModel.Win32Exception || ex is UnauthorizedAccessException) { return true; }
        }

        private static bool Blocked(string root) => Refused(() => {
            using (var installer = new NdiRuntime.VerifiedInstaller(root)) { }
        });

        private static void Main(string[] args)
        {
            string root = args[0];
            string app = Path.Combine(root, "Client");
            string runtime = Path.Combine(app, "Runtime");
            string file = Path.Combine(runtime, "NDI 6 Runtime.exe");
            Expect(typeof(NdiRuntime).GetMethod("RunWizard",
                System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Static) == null,
                "no vendor launcher in test binaries");
            Expect(NdiRuntime.Complete(app, true, 3010, _ => {}).Contains("重启"), "defer when MSI needs reboot");
            Expect(NdiRuntime.Outcome(0, true) == NdiRuntime.Detected, "success requires post-install detection");
            Expect(NdiRuntime.Outcome(0, false) != NdiRuntime.Detected, "zero exit alone is not success");
            Expect(NdiRuntime.Outcome(2, true) != NdiRuntime.Detected, "cancellation is not success");
            Expect(NdiRuntime.Outcome(3010, true).Contains("重启"), "vendor reboot required");

            // This is a private copy of the signed file. Neither it nor the
            // caller's original is ever executed or subjected to a real install.
            Expect(Blocked(app), "reject a hard-linked vendor file");
            File.Delete(Path.Combine(root, "alias.exe"));
            Expect(Blocked(Path.Combine(root, "Junction")), "reject a parent junction");
            using (var installer = new NdiRuntime.VerifiedInstaller(app))
            {
                Expect(installer.FileName == file, "verify the packaged file and canonical path");
                Expect(Refused(() => File.Move(file, file + ".moved")), "deny replacement");
                Expect(Refused(() => Directory.Move(runtime, runtime + ".moved")), "deny folder move");
                Expect(Refused(() => { using (File.OpenWrite(file)) { } }), "deny overwrite");
            }
            using (var writer = File.Open(file, FileMode.Open, FileAccess.Write, FileShare.ReadWrite))
            {
                Expect(Blocked(app), "reject concurrent writer");
                writer.Position = writer.Length - 1;
                using (var reader = File.Open(file, FileMode.Open, FileAccess.Read, FileShare.ReadWrite))
                {
                    reader.Position = writer.Position;
                    writer.WriteByte((byte)(reader.ReadByte() ^ 1));
                }
            }
            Expect(Blocked(app), "reject same-length tampering");
            File.WriteAllBytes(file, new byte[] { 77, 90 });
            Expect(Blocked(app), "reject truncation");

            var fake = new byte[512];
            string lib = Path.Combine(runtime, "Processing.NDI.Lib.x64.dll");
            File.WriteAllBytes(lib, fake);
            Expect(!NdiRuntime.HasLibrary(runtime), "reject empty header");
            fake[0] = 77; fake[1] = 90; fake[60] = 128;
            fake[128] = 80; fake[129] = 69; fake[132] = 0x4c; fake[133] = 1;
            fake[151] = 0x20; fake[152] = 0x0b; fake[153] = 2;
            File.WriteAllBytes(lib, fake);
            Expect(!NdiRuntime.HasLibrary(runtime), "reject 32-bit DLL");
            fake[132] = 0x64; fake[133] = 0x86;
            File.WriteAllBytes(lib, fake);
            Expect(NdiRuntime.HasLibrary(runtime), "detect prior x64 runtime");
            File.Move(lib, Path.Combine(runtime, "Processing.NDI.Lib.v6.x64.dll"));
            Expect(NdiRuntime.HasLibrary(runtime), "detect v6 filename");
            Environment.SetEnvironmentVariable("NDI_RUNTIME_DIR_V6", runtime);
            Expect(NdiRuntime.Complete(app, true, 0, _ => {}) == NdiRuntime.Detected, "recheck before launch");
            Console.WriteLine("{0} NDI checks passed; no vendor launcher compiled.", checks);
        }
    }
}
