// Compile this file with the generated Product.cs and the real installer
// sources, selecting VoidCast.Client.SpaceTests as the test entry point.
// Volumes are synthetic. No MSI calls, real capacity changes or filesystem writes.
using System;
using System.Collections.Generic;

namespace VoidCast.Client
{
    internal static class SpaceTests
    {
        private const long MiB = 1024L * 1024L;
        private static int checks;

        private static void Expect(bool ok, string name)
        {
            if (!ok) throw new Exception(name);
            checks++;
        }

        private static void Main()
        {
            long app = Product.InstalledBytes;
            long payload = Product.PayloadBytes;
            long cache = 2L * payload + 256 * MiB;
            long temp = payload + 16 * MiB;
            string c = @"C:\", d = @"D:\", e = @"E:\";
            var logs = new List<string>();
            long usable;
            var space = new Dictionary<string, long>(StringComparer.OrdinalIgnoreCase) {
                [c] = cache, [d] = temp, [e] = app
            };
            Func<string, long> free = root => space[root];
            long need = InstallPlan.CheckSpace(e, d, c, 0, free, out usable, logs.Add);
            Expect(need == app && usable == app && logs.Count == 3, "three separate volumes");

            // The old check accepted even a nearly full system volume if the
            // user put both the application and staging folder on another disk.
            foreach (string volume in new [] { c, d, e })
            {
                space[volume]--;
                bool rejected = false;
                try { InstallPlan.CheckSpace(e, d, c, 0, free, out usable, logs.Add); }
                catch (InstallProblem p)
                {
                    rejected = p.Code == 112 && p.Message.Contains(volume.Substring(0, 2));
                    if (volume == c) Expect(p.Message.Contains("系统盘"), "identify cache volume");
                }
                Expect(rejected, "insufficient capacity: " + volume);
                space[volume]++;
            }

            space[c] = cache + temp + 2L * app;
            logs.Clear();
            need = InstallPlan.CheckSpace(c, @"c:\", c, app, free, out usable, logs.Add);
            Expect(need == space[c] && usable == need && logs.Count == 1, "same-volume repair");
            space[c] -= payload;
            need = InstallPlan.CheckSpace(c, c, c, app, free, out usable, logs.Add, true);
            Expect(need == space[c], "do not count extracted package twice");
            space[c]--;
            bool shortAfterExtract = false;
            try { InstallPlan.CheckSpace(c, c, c, app, free, out usable, logs.Add, true); }
            catch (InstallProblem p) { shortAfterExtract = p.Code == 112; }
            Expect(shortAfterExtract, "late failure before file commit");

            space[e] = 2L * app + temp;
            space[c] = 400 * MiB;
            bool regression = false;
            if (cache > space[c])
            {
                try { InstallPlan.CheckSpace(e, e, c, app, free, out usable, logs.Add); }
                catch (InstallProblem p) { regression = p.Code == 112 && p.Message.Contains("系统盘 C:"); }
                Expect(regression, "MSI 1307 repair regression");
            }
            Console.WriteLine("{0} space checks passed; Windows cache budget: {1} bytes", checks, cache);
        }
    }
}
