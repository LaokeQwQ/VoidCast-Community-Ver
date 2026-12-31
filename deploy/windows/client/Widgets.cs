using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace VoidCast.Client
{
    internal static class Palette
    {
        internal static readonly Color Base = Color.FromArgb(16, 18, 26);
        internal static readonly Color Ink = Color.FromArgb(240, 243, 251);
        internal static readonly Color Soft = Color.FromArgb(164, 175, 198);
        internal static readonly Color Hint = Color.FromArgb(138, 152, 177);
        internal static readonly Color Line = Color.FromArgb(50, 56, 73);
        internal static readonly Color Field = Color.FromArgb(25, 29, 41);
        internal static readonly Color Hover = Color.FromArgb(42, 48, 65);
        internal static readonly Color Cyan = Color.FromArgb(104, 231, 233);
        internal static readonly Color Warn = Color.FromArgb(255, 166, 127);
        internal static readonly Color Shade = Color.FromArgb(11, 13, 20);
        internal static readonly Color DarkInk = Color.FromArgb(10, 21, 41);

        internal static GraphicsPath Curve(float x, float y, float w, float h, float radius)
        {
            var path = new GraphicsPath();
            float d = Math.Min(2 * radius, Math.Min(w, h));
            path.AddArc(x, y, d, d, 180, 90);
            path.AddArc(x + w - d, y, d, d, 270, 90);
            path.AddArc(x + w - d, y + h - d, d, d, 0, 90);
            path.AddArc(x, y + h - d, d, d, 90, 90);
            path.CloseFigure();
            return path;
        }

        internal const TextFormatFlags LineText = TextFormatFlags.SingleLine | TextFormatFlags.VerticalCenter
            | TextFormatFlags.NoPadding | TextFormatFlags.NoPrefix | TextFormatFlags.EndEllipsis;

        internal static void Tick(Graphics g, float x, float y, float size, Color color)
        {
            using (var p = new Pen(color, size * .105f))
            {
                p.StartCap = p.EndCap = LineCap.Round;
                p.LineJoin = LineJoin.Round;
                g.DrawLines(p, new[] {
                    new PointF(x + size * .23f, y + size * .50f), new PointF(x + size * .43f, y + size * .7f),
                    new PointF(x + size * .78f, y + size * .31f) });
            }
        }
    }

    internal enum Face { Primary, Soft, Browse, Journal, Copy, Close, Minimize }

    internal sealed class FlatAction : Button
    {
        private readonly Face style;
        private readonly float unit;
        private bool hover, pressed;
        internal bool Expanded;

        internal FlatAction(Face style, float scale)
        {
            this.style = style;
            unit = scale;
            FlatStyle = FlatStyle.Flat;
            FlatAppearance.BorderSize = 0;
            UseMnemonic = false;
            Cursor = Cursors.Hand;
            DoubleBuffered = true;
            BackColor = Palette.Base;
            bool strong = style == Face.Primary || style == Face.Soft;
            Font = new Font("Microsoft YaHei UI", unit * (strong ? 15 : 13),
                strong ? FontStyle.Bold : FontStyle.Regular, GraphicsUnit.Pixel);
        }

        protected override void OnMouseEnter(EventArgs e) { hover = true; Invalidate(); base.OnMouseEnter(e); }
        protected override void OnMouseLeave(EventArgs e) { hover = pressed = false; Invalidate(); base.OnMouseLeave(e); }
        protected override void OnMouseDown(MouseEventArgs e) { pressed = true; Invalidate(); base.OnMouseDown(e); }
        protected override void OnMouseUp(MouseEventArgs e) { pressed = false; Invalidate(); base.OnMouseUp(e); }
        protected override void OnEnabledChanged(EventArgs e) { pressed = false; base.OnEnabledChanged(e); Invalidate(); }
        protected override void OnVisibleChanged(EventArgs e) { pressed = hover = false; base.OnVisibleChanged(e); }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            g.Clear(BackColor);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            bool hot = Enabled && hover;
            bool icon = style == Face.Minimize || style == Face.Close;
            bool textOnly = style == Face.Copy || style == Face.Journal;
            var text = !Enabled ? Palette.Hint :
                style == Face.Primary ? Palette.DarkInk :
                hot ? Palette.Ink : style == Face.Copy ? Palette.Cyan :
                textOnly || icon ? Palette.Soft : Palette.Ink;
            using (var shape = Palette.Curve(1, 1, Width - 2, Height - 2, unit * (icon ? 6 : 10)))
            {
                if (style == Face.Primary && Enabled)
                {
                    var c1 = pressed ? Color.FromArgb(80, 190, 209) :
                        hot ? Color.FromArgb(151, 246, 244) : Palette.Cyan;
                    var c2 = pressed ? Color.FromArgb(134, 139, 223) :
                        hot ? Color.FromArgb(189, 188, 255) : Color.FromArgb(161, 183, 255);
                    using (var brush = new LinearGradientBrush(ClientRectangle, c1, c2, 8f))
                        g.FillPath(brush, shape);
                }
                else if (!textOnly && (!icon || hot))
                {
                    Color face = hot && style == Face.Close ? Color.FromArgb(184, 58, 75)
                        : hot ? Palette.Hover : Palette.Field;
                    using (var brush = new SolidBrush(face)) g.FillPath(brush, shape);
                    if (!icon)
                        using (var pen = new Pen(Palette.Line, unit)) g.DrawPath(pen, shape);
                }
                if (Focused && ShowFocusCues)
                    using (var pen = new Pen(Palette.Ink, unit * 1.5f)) g.DrawPath(pen, shape);
            }

            float cx = Width / 2f, cy = Height / 2f;
            if (icon)
            {
                using (var pen = new Pen(text, Math.Max(1, 1.35f * unit)))
                {
                    pen.StartCap = pen.EndCap = LineCap.Round;
                    float a = 5 * unit;
                    if (style == Face.Close)
                    {
                        g.DrawLine(pen, cx - a, cy - a, cx + a, cy + a);
                        g.DrawLine(pen, cx - a, cy + a, cx + a, cy - a);
                    }
                    else g.DrawLine(pen, cx - a, cy, cx + a, cy);
                }
                return;
            }
            var rect = ClientRectangle;
            var flags = Palette.LineText | TextFormatFlags.HorizontalCenter;
            if (style == Face.Journal)
            {
                float sign = Expanded ? -1 : 1;
                using (var pen = new Pen(text, 1.45f * unit))
                {
                    pen.LineJoin = LineJoin.Round;
                    pen.StartCap = pen.EndCap = LineCap.Round;
                    g.DrawLines(pen, new[] { new PointF(3 * unit, cy - 2 * sign * unit),
                        new PointF(7 * unit, cy + 2 * sign * unit), new PointF(11 * unit, cy - 2 * sign * unit) });
                }
                flags = Palette.LineText | TextFormatFlags.Left;
                rect.X = (int)Math.Round(21 * unit);
                rect.Width -= rect.X;
            }
            TextRenderer.DrawText(g, Text, Font, rect, text, flags);
        }
    }

    internal sealed class SetupChoice : CheckBox
    {
        private readonly float unit;

        internal SetupChoice(float scale, string label)
        {
            unit = scale;
            DoubleBuffered = true;
            Appearance = Appearance.Button;
            BackColor = Palette.Base;
            FlatStyle = FlatStyle.Flat;
            FlatAppearance.BorderSize = 0;
            Text = label;
            AccessibleRole = AccessibleRole.CheckButton;
            AccessibleName = label;
            Cursor = Cursors.Hand;
            Font = new Font("Microsoft YaHei UI", 15 * unit, GraphicsUnit.Pixel);
        }

        // The native button does not track state for an owner-drawn checkbox.
        // Let standard window clients read the same check state as WinForms.
        protected override void WndProc(ref Message m)
        {
            const int BM_GETCHECK = 0x00F0;
            if (m.Msg == BM_GETCHECK)
            {
                m.Result = (IntPtr)(int)CheckState;
                return;
            }
            base.WndProc(ref m);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            g.Clear(BackColor);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            float side = 18 * unit, y = (Height - side) / 2;
            using (var shape = Palette.Curve(unit, y, side, side, 4 * unit))
            {
                using (var brush = new SolidBrush(Checked ? Palette.Cyan : Palette.Field)) g.FillPath(brush, shape);
                if (!Checked)
                    using (var pen = new Pen(Palette.Hint, unit)) g.DrawPath(pen, shape);
                if (Checked) Palette.Tick(g, unit, y, side, Palette.DarkInk);
            }
            int left = (int)Math.Round(28 * unit);
            var area = new Rectangle(left, 0, Width - left, Height);
            TextRenderer.DrawText(g, Text, Font, area, Palette.Ink, Palette.LineText);
            if (Focused && ShowFocusCues) ControlPaint.DrawFocusRectangle(g, area, Palette.Ink, BackColor);
        }
    }

    internal sealed class PathBox : Panel
    {
        internal readonly TextBox Input;
        internal readonly Label Caption;
        private readonly float unit;
        internal bool Problem;

        internal PathBox(float scale)
        {
            unit = scale;
            DoubleBuffered = true;
            BackColor = Palette.Base;
            Input = new TextBox {
                BorderStyle = BorderStyle.None, BackColor = Palette.Field, ForeColor = Palette.Ink,
                Font = new Font("Segoe UI", 14 * scale, GraphicsUnit.Pixel),
                AccessibleName = "安装位置", MaxLength = 247, WordWrap = false,
                AutoCompleteMode = AutoCompleteMode.None, TabIndex = 0
            };
            Caption = new Label {
                AutoSize = false, BackColor = Palette.Field, ForeColor = Palette.Ink, UseMnemonic = false,
                TextAlign = ContentAlignment.MiddleLeft, Font = Input.Font, TabStop = false,
                AccessibleRole = AccessibleRole.None
            };
            Controls.Add(Input);
            Controls.Add(Caption);
            Caption.BringToFront();
            Input.TextChanged += (s, e) => RefreshCaption();
            Input.GotFocus += (s, e) => { Caption.Hide(); Invalidate(); };
            Input.LostFocus += (s, e) => { RefreshCaption(); Caption.Show(); Invalidate(); };
            Cursor = Caption.Cursor = Cursors.IBeam;
            MouseDown += (s, e) => Input.Focus();
            Caption.MouseDown += (s, e) => {
                if (e.Button != MouseButtons.Left || !Input.Focus()) return;
                if (Input.Text != Caption.Text) Input.SelectAll();
                else Input.Select(Input.GetCharIndexFromPosition(e.Location), 0);
            };
        }

        internal static string Compact(string value, int width, Font font)
        {
            if (string.IsNullOrEmpty(value) || width <= 0) return value;
            bool Fits(string text) => TextRenderer.MeasureText(text, font).Width <= width;
            if (Fits(value)) return value;
            // Keep the drive and the last folders visible. The edit control
            // always holds the unmodified path, including during validation.
            string[] parts = value.Replace('/', '\\').Split('\\');
            if (parts.Length < 3) return value;
            string tail = parts[parts.Length - 1];
            string prefix = parts[0] + "\\…\\";
            for (int i = parts.Length - 2; i > 1; --i)
            {
                string longer = parts[i] + "\\" + tail;
                if (!Fits(prefix + longer)) break;
                tail = longer;
            }
            if (Fits(prefix + tail)) return prefix + tail;
            while (tail.Length > 1 && !Fits(prefix + tail))
                tail = tail.Substring(char.IsSurrogatePair(tail, 0) ? 2 : 1);
            return prefix + tail;
        }

        private void RefreshCaption()
        {
            Caption.Text = Compact(Input.Text, Caption.Width, Input.Font);
        }

        protected override void OnResize(EventArgs e)
        {
            base.OnResize(e);
            if (Input == null || Caption == null) return;
            int x = (int)Math.Round(14 * unit);
            int w = Math.Max(1, Width - 2 * x);
            Input.SetBounds(x, (Height - Input.PreferredHeight) / 2, w, Input.PreferredHeight);
            Caption.SetBounds(x - (int)Math.Round(3 * unit), 2, w + (int)Math.Round(6 * unit), Height - 4);
            RefreshCaption();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            g.Clear(BackColor);
            g.SmoothingMode = SmoothingMode.AntiAlias;
            Color color = Problem ? Palette.Warn : Input.Focused ? Palette.Cyan : Palette.Line;
            using (var shape = Palette.Curve(1, 1, Width - 2, Height - 2, 9 * unit))
            using (var fill = new SolidBrush(Palette.Field))
            using (var pen = new Pen(color, unit))
            {
                g.FillPath(fill, shape);
                g.DrawPath(pen, shape);
            }
        }
    }

    // Completed bands lock to the same height. Only the unfinished bands dance.
    // The animation clock never changes the progress reported by the installer.
    internal sealed class Meter : Control
    {
        private const int Bands = 12;
        private static readonly Color Played = Color.FromArgb(56, 213, 123);
        private static readonly Color Pending = Color.FromArgb(116, 126, 145);
        private readonly Timer timer = new Timer { Interval = 32 };
        private readonly System.Diagnostics.Stopwatch clock = new System.Diagnostics.Stopwatch();
        private readonly float unit;
        private float display;
        private int value;
        private bool running;

        internal int Value
        {
            get { return value; }
            set
            {
                this.value = Math.Max(0, Math.Min(100, value));
                if (this.value == 0 || this.value == 100)
                    display = this.value;
                else display = Math.Max(display, this.value - 1.75f);
                AccessibleDescription = this.value + "%";
                running = this.value < 100;
                Animate();
                Invalidate();
            }
        }

        internal Meter(float scale)
        {
            unit = scale;
            DoubleBuffered = true;
            SetStyle(ControlStyles.Selectable, false);
            TabStop = false;
            BackColor = Palette.Base;
            AccessibleRole = AccessibleRole.ProgressBar;
            AccessibleName = "安装进度";
            timer.Tick += (s, e) => {
                display += (value - display) * .46f;
                if (Math.Abs(display - value) < .04f) display = value;
                if (!Visible || !running) Animate();
                Invalidate();
            };
        }

        private void Animate()
        {
            if (running && Visible)
            {
                clock.Start();
                timer.Start();
            }
            else
            {
                display = value;
                clock.Stop();
                timer.Stop();
            }
        }

        protected override void OnVisibleChanged(EventArgs e)
        {
            base.OnVisibleChanged(e);
            Animate();
        }

        private static int Blend(int a, int b, float f) => (int)Math.Round(a + (b - a) * f);
        private static float Level(int band, double t)
        {
            double phase = band * 2.39996;
            double wave = Math.Sin(t * 6.5 + phase) + .65 * Math.Sin(t * (10.2 + .12 * band) - 2 * phase)
                + .4 * Math.Cos(4 * t + .6 * phase);
            double v = Math.Max(0, Math.Min(1, .50 + wave * .275));
            return (float)(.44 + 1.52 * v * v);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            g.Clear(BackColor);
            float step = Width / (Bands - .53f);
            float width = step * .47f;
            float rest = Math.Min(width * 1.15f, Height * .455f);
            double t = clock.Elapsed.TotalSeconds;
            float bottom = Height - 3 * unit;
            float filled = Bands * display / 100f;
            for (int i = 0; i < Bands; ++i)
            {
                float mix = Math.Max(0, Math.Min(1, filled - i));
                float height = rest * (mix + (1 - mix) * Level(i, t));
                var color = Color.FromArgb(Blend(Pending.R, Played.R, mix),
                    Blend(Pending.G, Played.G, mix), Blend(Pending.B, Played.B, mix));
                int x = (int)Math.Round(step * i);
                int top = (int)Math.Round(bottom - height);
                using (var brush = new SolidBrush(color))
                    g.FillRectangle(brush, x, top, (int)Math.Round(width), (int)Math.Round(bottom) - top);
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing) timer.Dispose();
            base.Dispose(disposing);
        }
    }

    // Scrollback stays where the operator left it while files keep arriving.
    internal sealed class Journal : Control
    {
        private readonly List<string> lines = new List<string>();
        private readonly float unit;
        private readonly Font clock;
        private int first, drag = -1;
        private int Pad => (int)Math.Round(12 * unit);
        private int Row => (int)Math.Round(24 * unit);
        private int Rows => Math.Max(1, (Height - 2 * Pad) / Row);
        private int Limit => Math.Max(0, lines.Count - Rows);
        internal string Report => string.Join(Environment.NewLine, lines);

        internal Journal(float scale)
        {
            unit = scale;
            DoubleBuffered = true;
            BackColor = Palette.Shade;
            Font = new Font("Microsoft YaHei UI", 13 * unit, GraphicsUnit.Pixel);
            clock = new Font("Consolas", 13 * unit, GraphicsUnit.Pixel);
            AccessibleRole = AccessibleRole.Text;
            AccessibleName = "安装日志";
            SetStyle(ControlStyles.Selectable, true);
            TabStop = true;
        }

        internal void Add(string text)
        {
            bool follow = first >= Limit;
            lines.Add(DateTime.Now.ToString("HH:mm:ss") + "  " + text.Replace('\r', ' ').Replace('\n', ' '));
            if (follow) first = Limit;
            Invalidate();
        }

        private void ScrollTo(int value)
        {
            first = Math.Max(0, Math.Min(Limit, value));
            Invalidate();
        }

        protected override void OnResize(EventArgs e)
        {
            base.OnResize(e);
            if (unit > 0) ScrollTo(Limit);
        }
        protected override void OnMouseWheel(MouseEventArgs e)
        {
            ScrollTo(first - Math.Sign(e.Delta) * 3);
            base.OnMouseWheel(e);
        }
        protected override bool IsInputKey(Keys key)
        {
            return key == Keys.Down || key == Keys.Up || key == Keys.Home || key == Keys.End
                || key == Keys.PageUp || key == Keys.PageDown || base.IsInputKey(key);
        }
        protected override void OnKeyDown(KeyEventArgs e)
        {
            switch (e.KeyCode)
            {
                case Keys.Down: ScrollTo(first + 1); break;
                case Keys.Up: ScrollTo(first - 1); break;
                case Keys.PageDown: ScrollTo(first + Rows); break;
                case Keys.PageUp: ScrollTo(first - Rows); break;
                case Keys.Home: ScrollTo(0); break;
                case Keys.End: ScrollTo(Limit); break;
                default: base.OnKeyDown(e); return;
            }
            e.Handled = true;
        }
        private Rectangle Thumb()
        {
            int track = Height - Pad;
            int h = Math.Max(2 * Pad, track * Rows / Math.Max(1, lines.Count));
            return new Rectangle(Width - Pad, Pad / 2 + (track - h) * first / Math.Max(1, Limit), Pad / 2, h);
        }
        protected override void OnMouseDown(MouseEventArgs e)
        {
            Focus();
            if (Limit > 0 && e.X > Width - 2 * Pad)
            {
                var box = Thumb();
                if (e.Y >= box.Top && e.Y <= box.Bottom) { drag = e.Y - box.Top; Capture = true; }
                else ScrollTo(first + (e.Y < box.Top ? -Rows : Rows));
            }
            base.OnMouseDown(e);
        }
        protected override void OnMouseMove(MouseEventArgs e)
        {
            if (Capture && drag >= 0)
                ScrollTo((e.Y - drag - Pad / 2) * Limit / Math.Max(1, Height - Pad - Thumb().Height));
            base.OnMouseMove(e);
        }
        protected override void OnMouseUp(MouseEventArgs e)
        {
            drag = -1;
            Capture = false;
            base.OnMouseUp(e);
        }
        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            g.Clear(BackColor);
            int left = (int)Math.Round(110 * unit);
            for (int row = 0; row < Rows && first + row < lines.Count; ++row)
            {
                string line = lines[first + row];
                int y = Pad + row * Row;
                TextRenderer.DrawText(g, line.Substring(0, 8), clock,
                    new Rectangle(2 * Pad, y, left - 2 * Pad, Row), Palette.Hint, Palette.LineText);
                Color ink = line.Contains("错误") || line.Contains("失败") ? Palette.Warn : Palette.Ink;
                TextRenderer.DrawText(g, line.Substring(10), Font,
                    new Rectangle(left, y, Width - left - 2 * Pad, Row), ink,
                    Palette.LineText | TextFormatFlags.PathEllipsis);
            }
            if (Limit > 0)
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                var r = Thumb();
                using (var curve = Palette.Curve(r.X, r.Y, r.Width, r.Height, r.Width / 2f))
                using (var brush = new SolidBrush(Palette.Hint)) g.FillPath(brush, curve);
            }
            if (Focused && ShowFocusCues)
                ControlPaint.DrawFocusRectangle(g, ClientRectangle, Palette.Soft, BackColor);
        }
        protected override void Dispose(bool disposing)
        {
            if (disposing) clock.Dispose();
            base.Dispose(disposing);
        }
    }
}
