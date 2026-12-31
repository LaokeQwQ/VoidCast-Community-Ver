using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using System.Threading.Tasks;
using System.Windows.Forms;
using Timer = System.Windows.Forms.Timer;

namespace VoidCast.Client
{
    internal sealed class SetupWindow : Form
    {
        private const int W = 846, H = 462, PanelX = 360, PanelWidth = 446;
        private readonly float scale;
        private readonly Image artwork, mark;
        private readonly Label heading, version, fieldTitle, info, task, percent, detail;
        private readonly PathBox path;
        private readonly SetupChoice desktop, startup;
#if NDI_RUNTIME
        private readonly SetupChoice ndi;
        private readonly Label ndiHint;
        private bool ndiRequested = true;
        private const int OptionsShift = 26;
#else
        private const int OptionsShift = 0;
#endif
        private readonly FlatAction browse, primary, secondary, toggle, copy, close, minimize;
        private readonly Meter meter;
        private readonly Journal journal;
        private readonly Timer debounce = new Timer { Interval = 360 };
        private readonly Timer clipboardNotice = new Timer { Interval = 2200 };
        private readonly ToolTip tip = new ToolTip { InitialDelay = 450, ReshowDelay = 120 };
        private InstallPlan plan;
        private Mode mode;
        private CancellationTokenSource cancel;
        private int revision, restoreTop;
        private Point expandedAt;
        private bool busy, finished, restart, expanded, initializing, checking, error, closeOnly;
        private string verb = "安装";
        internal int Result { get; private set; } = 1602;

        [DllImport("dwmapi.dll")]
        private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int value, int size);
        [DllImport("user32.dll")]
        private static extern bool ReleaseCapture();
        [DllImport("user32.dll")]
        private static extern IntPtr SendMessage(IntPtr hwnd, int message, IntPtr wp, IntPtr lp);

        internal SetupWindow()
        {
            Text = Product.Name + " 安装程序";
            FormBorderStyle = FormBorderStyle.None;
            MaximizeBox = false;
            StartPosition = FormStartPosition.Manual;
            AutoScaleMode = AutoScaleMode.None;
            BackColor = Palette.Base;
            DoubleBuffered = true;
            Icon = Icon.ExtractAssociatedIcon(Application.ExecutablePath);
            var area = Screen.FromPoint(Cursor.Position).WorkingArea;
            using (var g = CreateGraphics())
                scale = Math.Max(.65f, Math.Min(g.DpiX / 96f, Math.Min((area.Width - 24) / (float)W, (area.Height - 32) / (H + 105f))));
            ClientSize = new Size(P(W), P(H));
            Location = new Point(area.Left + (area.Width - Width) / 2, area.Top + (area.Height - Height) / 2);
            artwork = ResourceImage("VoidCast.Pulse");
            mark = ResourceImage("VoidCast.Mark");

            heading = Words(PanelX - 3, 43 - OptionsShift / 2, PanelWidth + 2, 56, "Segoe UI Semibold", 37, Palette.Ink);
            heading.Text = InstallPlan.Title;
            version = Words(PanelX, 101 - OptionsShift / 2, PanelWidth, 22, "Segoe UI", 14, Palette.Soft);
            version.Text = "v" + Product.Version + "     /     Windows x64";
            fieldTitle = Words(PanelX, 151 - OptionsShift, PanelWidth, 24, "Microsoft YaHei UI", 14, Palette.Ink, true);
            fieldTitle.Text = "安装位置";
            info = Words(PanelX, 234 - OptionsShift, PanelWidth, 43, "Microsoft YaHei UI", 13, Palette.Soft);
            info.TextAlign = ContentAlignment.TopLeft;
            task = Words(PanelX, 150, PanelWidth, 34, "Microsoft YaHei UI", 17, Palette.Ink, true);
            percent = Words(720, 187, 89, 44, "Consolas", 28, Palette.Ink, true);
            percent.TextAlign = ContentAlignment.MiddleRight;
            detail = Words(PanelX, 249, PanelWidth, 66, "Microsoft YaHei UI", 14, Palette.Soft);
            detail.TextAlign = ContentAlignment.TopLeft;
            path = new PathBox(scale) { Bounds = Box(PanelX, 181 - OptionsShift, 357, 43), TabIndex = 1 };
            desktop = new SetupChoice(scale, "创建桌面快捷方式") { Bounds = Box(PanelX, 277 - OptionsShift, 206, 32), TabIndex = 3 };
            startup = new SetupChoice(scale, "开机自启动") { Bounds = Box(PanelX + 230, 277 - OptionsShift, 184, 32), TabIndex = 4 };
            tip.SetToolTip(startup, "登录当前 Windows 账户时打开 " + InstallPlan.Title + "。");
            Controls.Add(path);
            Controls.Add(desktop);
            Controls.Add(startup);
#if NDI_RUNTIME
            ndi = new SetupChoice(scale, "安装 NDI® 运行库") { Bounds = Box(PanelX, 284, 206, 32), TabIndex = 5, Checked = true };
            tip.SetToolTip(ndi, "用于 NDI 视频输入和输出。许可条款由原厂向导单独确认。");
            Controls.Add(ndi);
            ndiHint = Words(PanelX + 230, 284, PanelWidth - 230, 32, "Microsoft YaHei UI", 13, Palette.Soft);
            ndi.CheckedChanged += (s, e) => {
                if (ndi.Enabled) ndiRequested = ndi.Checked;
                RenderNdiChoice();
            };
            RenderNdiChoice();
            ShowNdiCredit();
#endif
            meter = new Meter(scale) { Bounds = Box(PanelX + 3, 185, 338, 36) };
            meter.MouseDown += Drag;
            Controls.Add(meter);
            journal = new Journal(scale) { Visible = false, TabIndex = 10 };
            Controls.Add(journal);
            primary = ButtonAt(Face.Primary, "", PanelX, 332, PanelWidth, 51, 0);
            secondary = ButtonAt(Face.Soft, "", PanelX, 332, 150, 51, 5);
            toggle = ButtonAt(Face.Journal, "安装日志", PanelX, 400, 120, 35, 6);
            copy = ButtonAt(Face.Copy, "复制日志", 720, 400, 86, 35, 7);
#if NDI_RUNTIME
            toggle.Top = copy.Top = P(388);
#endif
            copy.Visible = false;
            browse = ButtonAt(Face.Browse, "浏览…", 725, 181 - OptionsShift, 81, 43, 2);
            minimize = ButtonAt(Face.Minimize, "最小化", W - 86, 8, 36, 32, 8);
            close = ButtonAt(Face.Close, "关闭", W - 46, 8, 36, 32, 9);
            tip.SetToolTip(minimize, "最小化");
            tip.SetToolTip(close, "关闭");
            tip.SetToolTip(browse, "选择安装位置");
            minimize.Click += (s, e) => WindowState = FormWindowState.Minimized;
            close.Click += (s, e) => Close();
            toggle.Click += (s, e) => Expand(!expanded);
            copy.Click += (s, e) => CopyReport();
            clipboardNotice.Tick += (s, e) => { clipboardNotice.Stop(); copy.Text = "复制日志"; };
            primary.Click += PrimaryClick;
            secondary.Click += SecondaryClick;
            browse.Click += BrowseClick;
            debounce.Tick += (s, e) => { debounce.Stop(); Evaluate(false); };
            path.Input.TextChanged += (s, e) => QueueCheck();
            desktop.CheckedChanged += (s, e) => QueueCheck();
            startup.CheckedChanged += (s, e) => QueueCheck();
            journal.Add(InstallPlan.Title + "  " + Product.Version + "  x64");
            InitializePlan();
            ActiveControl = toggle;
        }

        private int P(float n) => (int)Math.Round(n * scale);
        private Rectangle Box(int x, int y, int w, int h) => new Rectangle(P(x), P(y), P(w), P(h));
        private static Image ResourceImage(string key)
        {
            using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream(key))
            using (var raw = Image.FromStream(stream))
                return new Bitmap(raw);
        }

        private Label Words(int x, int y, int w, int h, string family, float size, Color color, bool bold = false)
        {
            var label = new Label {
                Bounds = Box(x, y, w, h), AutoSize = false,
                Font = new Font(family, size * scale, bold ? FontStyle.Bold : FontStyle.Regular, GraphicsUnit.Pixel),
                UseMnemonic = false, TextAlign = ContentAlignment.MiddleLeft, ForeColor = color,
                BackColor = Palette.Base, AutoEllipsis = true, Padding = Padding.Empty
            };
            label.MouseDown += Drag;
            Controls.Add(label);
            return label;
        }

        private FlatAction ButtonAt(Face face, string text, int x, int y, int w, int h, int index)
        {
            var btn = new FlatAction(face, scale) { Text = text, Bounds = Box(x, y, w, h), TabIndex = index };
            Controls.Add(btn);
            return btn;
        }

        private const int WmNcHitTest = 0x84, WmNcLeftDown = 0xA1, HtClient = 1, HtCaption = 2;

        protected override void WndProc(ref Message m)
        {
            base.WndProc(ref m);
            if (m.Msg != WmNcHitTest || m.Result != (IntPtr)HtClient) return;
            var point = PointToClient(new Point(unchecked((int)m.LParam.ToInt64())));
            var child = GetChildAtPoint(point, GetChildAtPointSkip.Invisible);
            if (child == null || child is Label || child == meter)
                m.Result = (IntPtr)HtCaption;
        }

        // Static labels keep their tooltips. Only they and the meter forward a press.
        private void Drag(object sender, MouseEventArgs e)
        {
            if (e.Button != MouseButtons.Left) return;
            var p = ((Control)sender).PointToScreen(e.Location);
            ReleaseCapture();
            SendMessage(Handle, WmNcLeftDown, (IntPtr)HtCaption, (IntPtr)((p.Y << 16) | (p.X & 0xffff)));
        }

        private void Expand(bool open)
        {
            if (open == expanded) return;
            var area = Screen.FromControl(this).WorkingArea;
            expanded = open;
            SuspendLayout();
            if (open)
            {
                restoreTop = Top;
                int extra = Math.Max(P(92), Math.Min(P(215), area.Height - P(H) - P(20)));
                int y = Math.Max(area.Top, Math.Min(Top, area.Bottom - P(H) - extra - P(8)));
                SetBounds(Left, y, Width, P(H) + extra);
                expandedAt = Location;
                journal.Bounds = new Rectangle(1, P(H), Width - 2, extra - 1);
            }
            else
            {
                int preferred = Location == expandedAt ? restoreTop : Top;
                int y = Math.Max(area.Top, Math.Min(preferred, area.Bottom - P(H)));
                SetBounds(Left, y, Width, P(H));
            }
            journal.Visible = copy.Visible = open;
            toggle.Expanded = open;
            toggle.AccessibleDescription = open ? "收起安装日志" : "展开安装日志";
            ResumeLayout(true);
            Invalidate(true);
        }

        private void CopyReport()
        {
            try { Clipboard.SetText(journal.Report); copy.Text = "已复制"; }
            catch (ExternalException) { copy.Text = "复制失败"; }
            clipboardNotice.Stop();
            clipboardNotice.Start();
        }

        private void Options(bool show)
        {
            fieldTitle.Visible = path.Visible = desktop.Visible = startup.Visible = info.Visible = show;
            browse.Visible = show && mode == Mode.Install;
#if NDI_RUNTIME
            ndi.Visible = ndiHint.Visible = show;
#endif
            path.Input.ReadOnly = mode != Mode.Install;
            path.Input.BackColor = Palette.Field;
            path.Bounds = Box(PanelX, 181 - OptionsShift, mode == Mode.Install ? 357 : PanelWidth, 43);
            task.Visible = percent.Visible = meter.Visible = detail.Visible = !show;
        }

        private void InitializePlan()
        {
            initializing = true;
            try
            {
                mode = Setup.Detect();
                verb = mode == Mode.Repair ? "修复" : mode == Mode.Update ? "更新" : "安装";
                path.Input.Text = InstallPlan.InitialFolder(mode, out bool shortcut);
                desktop.Checked = shortcut;
                startup.Checked = InstallPlan.StartupEnabled(mode);
                journal.Add("操作  " + verb);
                ShowOptions();
            }
            catch (Exception ex) { ShowProblem(Problem(ex)); }
            finally { initializing = false; }
        }

        private void ShowOptions()
        {
            closeOnly = error = finished = busy = false;
            plan = null;
            Options(true);
            primary.Bounds = Box(PanelX, 332, PanelWidth, 51);
            primary.Text = mode == Mode.Repair ? "修复安装" : mode == Mode.Update ? "更新" : "开始安装";
            secondary.Visible = false;
            primary.Visible = true;
            AcceptButton = primary;
            QueueCheck(true);
        }

        private void QueueCheck(bool force = false)
        {
            if ((initializing && !force) || busy || error || finished) return;
            revision++;
            plan = null;
            checking = true;
            debounce.Stop();
            primary.Enabled = false;
            primary.Text = mode == Mode.Repair ? "修复安装" : mode == Mode.Update ? "更新" : "开始安装";
            info.Text = "正在检查安装位置…";
            info.ForeColor = Palette.Soft;
            path.Problem = false;
            path.Invalidate();
            tip.SetToolTip(path.Input, path.Input.Text);
            tip.SetToolTip(path.Caption, path.Input.Text);
            debounce.Start();
        }

        private async void Evaluate(bool explicitCheck)
        {
            int key = ++revision;
            debounce.Stop();
            checking = true;
            primary.Enabled = false;
            bool link = desktop.Checked, login = startup.Checked;
            string dest = path.Input.Text;
            Mode operation = mode;
            var entries = new List<string>();
            try
            {
#if NDI_RUNTIME
                bool installed = false;
                var result = await Task.Run(() => {
                    var candidate = InstallPlan.Check(dest, link, operation, entries.Add, false, login);
                    installed = NdiRuntime.Installed(candidate.DirectoryName);
                    return candidate;
                });
#else
                var result = await Task.Run(() => InstallPlan.Check(dest, link, operation, entries.Add, false, login));
#endif
                if (IsDisposed || key != revision || busy) return;
                plan = result;
#if NDI_RUNTIME
                ndi.Enabled = !installed;
                ndi.Checked = !installed && ndiRequested;
                RenderNdiChoice();
#endif
                foreach (string line in entries) journal.Add(line);
                info.Text = "需要 " + InstallPlan.Size(plan.Required) + "     ·     " +
                    Path.GetPathRoot(plan.DirectoryName).TrimEnd('\\') + " 可用 " + InstallPlan.Size(plan.Available);
                info.ForeColor = Palette.Soft;
                primary.Text = mode == Mode.Repair ? "修复安装" : mode == Mode.Update ? "更新" : "开始安装";
                path.Problem = false;
            }
            catch (Exception ex)
            {
                if (IsDisposed || key != revision || busy) return;
                plan = null;
                var problem = Problem(ex);
                info.Text = problem.Message;
                info.ForeColor = Palette.Warn;
                path.Problem = true;
                primary.Text = "重新检查";
                foreach (string line in entries) journal.Add(line);
                LogError(problem);
                if (explicitCheck) Expand(true);
            }
            finally
            {
                if (!IsDisposed && key == revision && !busy)
                {
                    path.Invalidate();
                    checking = false;
                    primary.Enabled = true;
                    if (ActiveControl == toggle && !expanded && !ShowFocusCues && !explicitCheck)
                        primary.Focus();
                }
            }
        }

        private void BrowseClick(object sender, EventArgs e)
        {
            if (busy || mode != Mode.Install) return;
            try
            {
                string choice = FolderPicker.Choose(this, path.Input.Text);
                if (choice == null) return;
                path.Input.Text = InstallPlan.FromPicker(choice);
                path.Input.Select(0, 0);
                if (path.Input.Focused) path.Input.ScrollToCaret();
                QueueCheck();
            }
            catch (Exception ex)
            {
                info.Text = "无法打开此文件夹。请直接输入安装路径。";
                info.ForeColor = Palette.Warn;
                journal.Add("选择目录失败  " + ex.Message);
            }
        }

        private void LogError(InstallProblem issue)
        {
            journal.Add("错误 " + issue.Code + "  " + issue.Message);
            if (!string.IsNullOrEmpty(issue.Detail)) journal.Add(issue.Detail);
        }

        private static InstallProblem Problem(Exception ex)
        {
            if (ex is InstallProblem issue) return issue;
            if (ex is OperationCanceledException) return new InstallProblem(1602, "已取消安装。");
            if (ex is IOException && (ex.HResult & 0xffff) == 112)
                return new InstallProblem(112, "磁盘空间不足。请检查系统盘和安装盘后重试。", ex.Message);
            if (ex is UnauthorizedAccessException)
                return new InstallProblem(5, "无法写入安装目录。请检查权限。", ex.Message);
            return new InstallProblem(ex.HResult & 0xffff, "无法完成安装。请查看安装日志。", ex.Message);
        }

        private void ShowProblem(InstallProblem issue)
        {
            busy = checking = finished = false;
            error = true;
            Result = issue.Code;
            debounce.Stop();
            revision++;
            Options(false);
            percent.Visible = meter.Visible = false;
            closeOnly = issue.CloseOnly;
            if (closeOnly)
            {
                task.Text = issue.Message;
                task.ForeColor = Palette.Ink;
                detail.Text = issue.Detail;
                tip.SetToolTip(detail, null);
                journal.Add(task.Text + "  " + issue.Detail);
                secondary.Visible = false;
                primary.Bounds = Box(PanelX, 332, PanelWidth, 51);
                primary.Text = "关闭";
                primary.Enabled = primary.Visible = true;
                AcceptButton = primary;
                return;
            }
            bool stopped = issue.Code == 1602;
            task.Text = stopped ? verb + "已取消" : verb + "失败";
            task.ForeColor = stopped ? Palette.Ink : Palette.Warn;
            detail.Text = stopped ? "" : issue.Message;
            tip.SetToolTip(detail, stopped ? null : issue.Detail);
            if (stopped) journal.Add("已取消" + verb);
            else { LogError(issue); Expand(true); }
            secondary.Bounds = Box(PanelX, 332, 154, 51);
            secondary.Text = "关闭";
            primary.Bounds = Box(526, 332, 280, 51);
            primary.Text = stopped ? "返回" : "返回检查";
            secondary.Enabled = primary.Enabled = primary.Visible = secondary.Visible = true;
            AcceptButton = primary;
            Invalidate();
        }

#if NDI_RUNTIME
        private const string NdiWebsite = "https://ndi.video/";
        private void OpenNdiWebsite() => Help.ShowHelp(this, NdiWebsite);

        private void ShowNdiCredit()
        {
            var site = ButtonAt(Face.Copy, "NDI®", PanelX - 5, 423, 68, 30, 12);
            site.Font = new Font("Segoe UI", 17 * scale, FontStyle.Bold, GraphicsUnit.Pixel);
            site.AccessibleName = "打开 NDI 官网";
            tip.SetToolTip(site, site.AccessibleName);
            site.Click += (s, e) => {
                try { OpenNdiWebsite(); }
                catch (Exception ex)
                {
                    journal.Add("无法打开 NDI 官网  " + ex.Message);
                    Expand(true);
                }
            };
            var credit = Words(PanelX + 70, 425, PanelWidth - 70, 26, "Segoe UI", 12, Palette.Soft);
            credit.Text = "NDI® is a registered trademark of Vizrt NDI AB.";
        }

        private void RenderNdiChoice()
        {
            ndiHint.Text = !ndi.Enabled ? NdiRuntime.Detected : ndi.Checked ?
                "安装后打开原厂向导" : NdiRuntime.Deferred;
        }

        private async Task FinishNdi(int code)
        {
            bool selected = ndi.Checked;
            string destination = plan.DirectoryName;
            detail.Height = P(25);
            ndiHint.Bounds = Box(PanelX, 280, PanelWidth, 36);
            ndiHint.Visible = true;
            ndiHint.Text = selected && code == 0 ? "请在 NDI® 原厂向导中确认安装。" : "正在检查 NDI® 运行库…";
            primary.Enabled = false;
            AcceptButton = secondary.Visible ? secondary : null;
            if (secondary.Visible) secondary.Focus();
            var lines = new List<string>();
            string note = await Task.Run(() => NdiRuntime.Complete(destination, selected, code, lines.Add));
            if (IsDisposed) return;
            ndiHint.Text = "NDI®  " + note;
            foreach (string line in lines) journal.Add(line);
            journal.Add(ndiHint.Text);
            primary.Enabled = true;
            if (!secondary.Visible) AcceptButton = primary;
        }
#endif

        private void ShowSuccess(int code)
        {
            busy = error = checking = false;
            finished = true;
            restart = code == 3010;
            Result = code;
            task.Text = verb + "完成";
            task.ForeColor = Palette.Ink;
            meter.Value = 100;
            percent.Text = "100%";
            detail.Text = restart ? "请重启电脑后打开 " + InstallPlan.Title + "。" :
                PathBox.Compact(plan.DirectoryName, detail.Width - P(8), detail.Font);
            tip.SetToolTip(detail, plan.DirectoryName);
            journal.Add(task.Text);
            secondary.Bounds = Box(PanelX, 332, 154, 51);
            secondary.Text = "完成";
            secondary.Visible = !restart;
            primary.Bounds = restart ? Box(PanelX, 332, PanelWidth, 51) : Box(526, 332, 280, 51);
            primary.Text = restart ? "完成" : "打开 " + InstallPlan.Title;
            primary.Enabled = primary.Visible = secondary.Enabled = true;
            AcceptButton = primary;
            Invalidate();
        }

        private void UpdateStatus(string text, int done)
        {
            if (!busy || cancel == null || (cancel.IsCancellationRequested && done < 84)) return;
            meter.Value = done;
            percent.Text = done + "%";
            task.Text = text;
            if (done >= 84)
            {
                secondary.Enabled = false;
                secondary.Visible = false;
            }
        }

        private async void PrimaryClick(object sender, EventArgs args)
        {
            if (busy || checking) return;
            if (closeOnly) { Close(); return; }
            if (finished)
            {
                try { if (!restart) Setup.Open(plan); Close(); }
                catch (Exception ex)
                {
                    detail.Text = "无法启动 " + InstallPlan.Title + "。请重新打开安装程序修复。";
                    journal.Add(detail.Text);
                    journal.Add("启动失败  " + ex.Message);
                    Expand(true);
                }
                return;
            }
            if (error)
            {
                string previous = path.Input.Text;
                bool link = desktop.Checked, login = startup.Checked;
                Mode operation = mode;
                InitializePlan();
                if (mode == operation && !error)
                {
                    if (mode == Mode.Install && !string.IsNullOrWhiteSpace(previous)) path.Input.Text = previous;
                    desktop.Checked = link;
                    startup.Checked = login;
                }
                return;
            }
            if (plan == null) { Evaluate(true); return; }

            busy = true;
            Result = 1602;
            revision++;
            debounce.Stop();
            Options(false);
            cancel = new CancellationTokenSource();
            AcceptButton = null;
            primary.Visible = false;
            secondary.Bounds = Box(PanelX, 332, PanelWidth, 51);
            secondary.Text = "取消" + verb;
            secondary.Enabled = secondary.Visible = true;
            task.ForeColor = Palette.Ink;
            detail.Text = PathBox.Compact(plan.DirectoryName, detail.Width - P(8), detail.Font);
            tip.SetToolTip(detail, plan.DirectoryName);
            journal.Add("开始" + verb);
            journal.Add(plan.Desktop ? "桌面快捷方式  创建" : "桌面快捷方式  不创建");
            journal.Add(plan.Startup ? "开机自启动  开启" : "开机自启动  关闭");
#if NDI_RUNTIME
            journal.Add(ndi.Checked ? "NDI® 运行库  打开原厂向导" : "NDI® 运行库  跳过向导");
#endif
            UpdateStatus("检查安装位置", 0);
            var ui = SynchronizationContext.Current;
            int run = revision;
            var runner = new Setup(cancel.Token,
                (status, n) => ui.Post(_ => { if (!IsDisposed && revision == run) UpdateStatus(status, n); }, null),
                line => ui.Post(_ => {
                    if (IsDisposed || revision != run) return;
                    journal.Add(line);
                    int cut = line.IndexOf("  ", StringComparison.Ordinal);
                    if (busy && cut > 0 && (line.StartsWith("复制  ", StringComparison.Ordinal)
                        || line.StartsWith("校验通过  ", StringComparison.Ordinal)))
                        detail.Text = line.Substring(cut + 2);
                }, null));
            try
            {
                int code = await Task.Run(() => runner.Run(plan));
                ShowSuccess(code);
#if NDI_RUNTIME
                await FinishNdi(code);
#endif
            }
            catch (Exception ex) { ShowProblem(Problem(ex)); }
            finally
            {
                cancel.Dispose();
                cancel = null;
                if (!IsDisposed && AcceptButton == primary) primary.Focus();
            }
        }

        private void SecondaryClick(object sender, EventArgs args)
        {
            if (busy) RequestStop();
            else Close();
        }

        private void RequestStop()
        {
            if (!busy || cancel == null || cancel.IsCancellationRequested || !secondary.Enabled) return;
            cancel.Cancel();
            secondary.Enabled = false;
            secondary.Text = "正在取消…";
            journal.Add("请求取消" + verb);
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (busy && e.CloseReason == CloseReason.UserClosing)
            {
                e.Cancel = true;
                RequestStop();
            }
            if (!e.Cancel) ++revision;
            base.OnFormClosing(e);
        }

        protected override bool ProcessCmdKey(ref Message msg, Keys key)
        {
            if (key == Keys.Escape)
            {
                if (expanded) Expand(false);
                else if (busy) RequestStop();
                else Close();
                return true;
            }
            return base.ProcessCmdKey(ref msg, key);
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            int round = 2;
            DwmSetWindowAttribute(Handle, 33, ref round, sizeof(int));
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            if (artwork == null || mark == null) return;
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.DrawImage(artwork, Box(0, 0, 317, H));
            g.DrawImage(mark, Box(105, 182, 108, 108));
            using (var edge = new Pen(Palette.Line))
            {
                g.DrawRectangle(edge, 0, 0, Width - 1, Height - 1);
                if (expanded) g.DrawLine(edge, 0, P(H) - 1, Width, P(H) - 1);
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                artwork?.Dispose();
                mark?.Dispose();
                debounce.Dispose();
                clipboardNotice.Dispose();
                tip.Dispose();
            }
            base.Dispose(disposing);
        }
    }
}
