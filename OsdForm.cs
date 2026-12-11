using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace BrightnessSync
{
    public class OsdForm : Form
    {
        private const int DWMWA_WINDOW_CORNER_PREFERENCE = 33;
        private const int DWMWCP_ROUND = 2;

        private readonly Timer _hideTimer;
        private readonly Timer _animTimer;
        private int _targetMaster;
        private double _displayMaster;
        private double _targetOpacity = 0.95;
        private bool _fadingOut;
        private bool _hasShownBefore;
        private string _detailText = string.Empty;
        private bool _dwmRounded;

        protected override bool ShowWithoutActivation
        {
            get { return true; }
        }

        protected override CreateParams CreateParams
        {
            get
            {
                var cp = base.CreateParams;
                cp.ExStyle |= 0x08000000; // WS_EX_NOACTIVATE
                cp.ExStyle |= 0x00000080; // WS_EX_TOOLWINDOW
                cp.ExStyle |= 0x00000008; // WS_EX_TOPMOST
                cp.ExStyle |= 0x00000020; // WS_EX_TRANSPARENT
                return cp;
            }
        }

        public OsdForm()
        {
            AutoScaleMode = AutoScaleMode.None;
            FormBorderStyle = FormBorderStyle.None;
            StartPosition = FormStartPosition.Manual;
            ShowInTaskbar = false;
            TopMost = true;
            DoubleBuffered = true;
            BackColor = Color.FromArgb(30, 32, 38);
            Size = DpiHelper.Sz(372, 90);
            Opacity = 0.0;

            _hideTimer = new Timer { Interval = 1500 };
            _hideTimer.Tick += (s, e) =>
            {
                _hideTimer.Stop();
                _fadingOut = true;
                _animTimer.Start();
            };

            _animTimer = new Timer { Interval = 16 };
            _animTimer.Tick += OnAnimTick;
        }

        protected override void OnHandleCreated(EventArgs e)
        {
            base.OnHandleCreated(e);
            int pref = DWMWCP_ROUND;
            try
            {
                _dwmRounded = DwmSetWindowAttribute(Handle, DWMWA_WINDOW_CORNER_PREFERENCE, ref pref, sizeof(int)) == 0;
            }
            catch
            {
                _dwmRounded = false;
            }
            if (!_dwmRounded)
                ApplyRoundedRegion();
        }

        private void OnAnimTick(object sender, EventArgs e)
        {
            bool changed = false;

            double diff = _targetMaster - _displayMaster;
            if (Math.Abs(diff) > 0.12)
            {
                _displayMaster += diff * 0.28;
                changed = true;
            }
            else if (_displayMaster != _targetMaster)
            {
                _displayMaster = _targetMaster;
                changed = true;
            }

            if (_fadingOut)
            {
                if (Opacity > 0.06)
                {
                    Opacity = Math.Max(0.0, Opacity - 0.07);
                }
                else
                {
                    _fadingOut = false;
                    Opacity = 0.0;
                    _animTimer.Stop();
                    Hide();
                    return;
                }
            }
            else
            {
                if (Opacity < _targetOpacity - 0.02)
                {
                    Opacity = Math.Min(_targetOpacity, Opacity + 0.14);
                }
                else if (Opacity != _targetOpacity)
                {
                    Opacity = _targetOpacity;
                }
            }

            if (changed)
                Invalidate();

            if (!_fadingOut && _displayMaster == _targetMaster && Opacity == _targetOpacity)
                _animTimer.Stop();
        }

        private void ApplyRoundedRegion()
        {
            using (var path = CardPanel.CreateRoundRect(new RectangleF(0, 0, Width, Height), DpiHelper.SF(14f)))
                Region = new Region(path);
        }

        public void ShowBrightness(int masterPercent, List<string> monitorSummaries)
        {
            int clamped = Math.Max(0, Math.Min(100, masterPercent));
            if (!_hasShownBefore)
            {
                _displayMaster = clamped;
                _hasShownBefore = true;
            }
            _targetMaster = clamped;
            _detailText = (monitorSummaries != null && monitorSummaries.Count > 0)
                ? string.Join("   ·   ", monitorSummaries)
                : "未检测到支持 DDC/CI 的显示器";

            var area = Screen.PrimaryScreen.WorkingArea;
            Location = new Point(
                area.Left + (area.Width - Width) / 2,
                area.Top + DpiHelper.S(36));

            _fadingOut = false;
            _hideTimer.Stop();
            if (!Visible)
            {
                Opacity = 0.15;
                Show();
            }
            Invalidate();
            _animTimer.Start();
            _hideTimer.Start();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;

            if (!_dwmRounded)
            {
                using (var borderPen = new Pen(Color.FromArgb(65, 255, 255, 255), 1f))
                    g.DrawRectangle(borderPen, 0, 0, Width - 1, Height - 1);
            }
            else
            {
                using (var borderPen = new Pen(Color.FromArgb(45, 255, 255, 255), 1f))
                using (var path = CardPanel.CreateRoundRect(new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f), DpiHelper.SF(8f)))
                    g.DrawPath(borderPen, path);
            }

            DrawSunIcon(g, DpiHelper.SF(28), DpiHelper.SF(28), DpiHelper.SF(9.5f), Color.FromArgb(255, 210, 76));

            int shownPct = Math.Max(0, Math.Min(100, (int)Math.Round(_displayMaster)));
            using (var titleFont = new Font("Microsoft YaHei UI", 10f, FontStyle.Bold))
            using (var pctFont = new Font("Microsoft YaHei UI", 10.5f, FontStyle.Bold))
            using (var subFont = new Font("Microsoft YaHei UI", 8.2f, FontStyle.Regular))
            using (var textBrush = new SolidBrush(Color.FromArgb(245, 247, 250)))
            using (var subBrush = new SolidBrush(Color.FromArgb(172, 178, 188)))
            {
                g.DrawString("系统亮度", titleFont, textBrush, DpiHelper.SF(48), DpiHelper.SF(15));
                string pctStr = shownPct + "%";
                var pctSize = g.MeasureString(pctStr, pctFont);
                g.DrawString(pctStr, pctFont, textBrush, Width - pctSize.Width - DpiHelper.SF(18), DpiHelper.SF(14));

                float barX = DpiHelper.SF(48);
                float barY = DpiHelper.SF(44);
                float barW = Width - barX - DpiHelper.SF(20);
                float barH = DpiHelper.SF(6);
                float barR = barH / 2f;

                using (var trackPath = CardPanel.CreateRoundRect(new RectangleF(barX, barY, barW, barH), barR))
                using (var trackBrush = new SolidBrush(Color.FromArgb(62, 66, 76)))
                    g.FillPath(trackBrush, trackPath);

                float fillW = (float)(barW * (_displayMaster / 100.0));
                if (fillW > 0.5f)
                {
                    var fillRect = new RectangleF(barX, barY, Math.Max(barH, fillW), barH);
                    using (var fillPath = CardPanel.CreateRoundRect(fillRect, barR))
                    using (var fillBrush = new LinearGradientBrush(
                        new RectangleF(barX, barY, Math.Max(8f, barW), barH),
                        Color.FromArgb(72, 168, 255),
                        Color.FromArgb(128, 208, 255),
                        LinearGradientMode.Horizontal))
                    {
                        g.FillPath(fillBrush, fillPath);
                    }
                }

                var rect = new RectangleF(DpiHelper.SF(20), DpiHelper.SF(60), Width - DpiHelper.SF(40), DpiHelper.SF(22));
                var sf = new StringFormat
                {
                    Trimming = StringTrimming.EllipsisCharacter,
                    FormatFlags = StringFormatFlags.NoWrap
                };
                g.DrawString(_detailText, subFont, subBrush, rect, sf);
            }
        }

        private static void DrawSunIcon(Graphics g, float cx, float cy, float r, Color color)
        {
            using (var brush = new SolidBrush(color))
            using (var pen = new Pen(color, DpiHelper.SF(1.8f)))
            {
                pen.StartCap = LineCap.Round;
                pen.EndCap = LineCap.Round;
                g.FillEllipse(brush, cx - r * 0.48f, cy - r * 0.48f, r * 0.96f, r * 0.96f);
                for (int i = 0; i < 8; i++)
                {
                    double angle = i * Math.PI / 4.0;
                    float x1 = cx + (float)(Math.Cos(angle) * (r * 0.72f));
                    float y1 = cy + (float)(Math.Sin(angle) * (r * 0.72f));
                    float x2 = cx + (float)(Math.Cos(angle) * r);
                    float y2 = cy + (float)(Math.Sin(angle) * r);
                    g.DrawLine(pen, x1, y1, x2, y2);
                }
            }
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                _hideTimer.Dispose();
                _animTimer.Dispose();
            }
            base.Dispose(disposing);
        }

        [DllImport("dwmapi.dll")]
        private static extern int DwmSetWindowAttribute(IntPtr hwnd, int attr, ref int attrValue, int attrSize);
    }
}
