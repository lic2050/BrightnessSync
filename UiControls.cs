using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace BrightnessSync
{
    /// <summary>
    /// 统一的高 DPI 缩放工具，确保 100%~200%+ 缩放下控件与文字比例一致、不裁切。
    /// </summary>
    public static class DpiHelper
    {
        private static float _scale = -1f;

        public static float Scale
        {
            get
            {
                if (_scale < 0f)
                {
                    try
                    {
                        using (var g = Graphics.FromHwnd(IntPtr.Zero))
                            _scale = Math.Max(1.0f, g.DpiX / 96f);
                    }
                    catch
                    {
                        _scale = 1.0f;
                    }
                }
                return _scale;
            }
        }

        public static int S(int px)
        {
            return (int)Math.Round(px * Scale);
        }

        public static float SF(float px)
        {
            return px * Scale;
        }

        public static Point Pt(int x, int y)
        {
            return new Point(S(x), S(y));
        }

        public static Size Sz(int w, int h)
        {
            return new Size(S(w), S(h));
        }
    }

    /// <summary>
    /// 现代圆角卡片容器，用于替代传统 GroupBox。
    /// </summary>
    public class CardPanel : Panel
    {
        public int CornerRadius { get; set; }
        public Color BorderColor { get; set; }
        public Color FillColor { get; set; }

        public CardPanel()
        {
            CornerRadius = DpiHelper.S(10);
            BorderColor = Color.FromArgb(228, 232, 238);
            FillColor = Color.White;
            BackColor = Color.Transparent;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.UserPaint |
                     ControlStyles.SupportsTransparentBackColor, true);
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;

            var rect = new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f);
            using (var path = CreateRoundRect(rect, CornerRadius))
            using (var brush = new SolidBrush(FillColor))
            using (var pen = new Pen(BorderColor, 1f))
            {
                g.FillPath(brush, path);
                g.DrawPath(pen, path);
            }
        }

        public static GraphicsPath CreateRoundRect(RectangleF r, float radius)
        {
            var path = new GraphicsPath();
            float d = Math.Min(radius * 2f, Math.Min(r.Width, r.Height));
            if (d <= 0.1f)
            {
                path.AddRectangle(r);
                return path;
            }
            path.AddArc(r.X, r.Y, d, d, 180, 90);
            path.AddArc(r.Right - d, r.Y, d, d, 270, 90);
            path.AddArc(r.Right - d, r.Bottom - d, d, d, 0, 90);
            path.AddArc(r.X, r.Bottom - d, d, d, 90, 90);
            path.CloseAllFigures();
            return path;
        }
    }

    /// <summary>
    /// Windows 11 风格自绘滑块，支持点击跳转、拖拽和滚轮调节。
    /// </summary>
    public class ModernSlider : Control
    {
        private int _minimum;
        private int _maximum = 100;
        private int _value = 80;
        private bool _dragging;
        private bool _hovered;

        public event EventHandler ValueChanged;

        public int Minimum
        {
            get { return _minimum; }
            set { _minimum = value; Invalidate(); }
        }

        public int Maximum
        {
            get { return _maximum; }
            set { _maximum = Math.Max(_minimum + 1, value); Invalidate(); }
        }

        public int Value
        {
            get { return _value; }
            set
            {
                int clamped = Math.Max(_minimum, Math.Min(_maximum, value));
                if (clamped != _value)
                {
                    _value = clamped;
                    Invalidate();
                }
            }
        }

        public Color AccentColor { get; set; }
        public Color TrackColor { get; set; }

        public ModernSlider()
        {
            AccentColor = Color.FromArgb(0, 103, 192);
            TrackColor = Color.FromArgb(224, 229, 236);
            Height = DpiHelper.S(32);
            Cursor = Cursors.Hand;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.UserPaint |
                     ControlStyles.SupportsTransparentBackColor, true);
            BackColor = Color.Transparent;
        }

        protected override void OnMouseDown(MouseEventArgs e)
        {
            base.OnMouseDown(e);
            if (e.Button == MouseButtons.Left)
            {
                _dragging = true;
                UpdateValueFromX(e.X);
            }
        }

        protected override void OnMouseMove(MouseEventArgs e)
        {
            base.OnMouseMove(e);
            if (_dragging)
                UpdateValueFromX(e.X);
        }

        protected override void OnMouseUp(MouseEventArgs e)
        {
            base.OnMouseUp(e);
            _dragging = false;
            Invalidate();
        }

        protected override void OnMouseEnter(EventArgs e)
        {
            base.OnMouseEnter(e);
            _hovered = true;
            Invalidate();
        }

        protected override void OnMouseLeave(EventArgs e)
        {
            base.OnMouseLeave(e);
            _hovered = false;
            Invalidate();
        }

        protected override void OnMouseWheel(MouseEventArgs e)
        {
            base.OnMouseWheel(e);
            int delta = e.Delta > 0 ? 5 : -5;
            SetValueAndNotify(_value + delta);
        }

        private void UpdateValueFromX(int x)
        {
            int pad = DpiHelper.S(11);
            int trackW = Math.Max(1, Width - pad * 2);
            double ratio = Math.Max(0.0, Math.Min(1.0, (x - pad) / (double)trackW));
            int next = _minimum + (int)Math.Round(ratio * (_maximum - _minimum));
            SetValueAndNotify(next);
        }

        private void SetValueAndNotify(int next)
        {
            int clamped = Math.Max(_minimum, Math.Min(_maximum, next));
            if (clamped != _value)
            {
                _value = clamped;
                Invalidate();
                if (ValueChanged != null)
                    ValueChanged(this, EventArgs.Empty);
            }
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            base.OnPaint(e);
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;

            int pad = DpiHelper.S(11);
            float trackH = DpiHelper.SF(6f);
            float trackY = (Height - trackH) / 2f;
            float trackW = Math.Max(1f, Width - pad * 2);

            double ratio = (_value - _minimum) / (double)(_maximum - _minimum);
            float fillW = (float)(trackW * ratio);
            float trackRadius = trackH / 2f;

            using (var trackPath = CardPanel.CreateRoundRect(new RectangleF(pad, trackY, trackW, trackH), trackRadius))
            using (var trackBrush = new SolidBrush(TrackColor))
            {
                g.FillPath(trackBrush, trackPath);
            }

            if (fillW > 1f)
            {
                using (var fillPath = CardPanel.CreateRoundRect(new RectangleF(pad, trackY, Math.Max(trackH, fillW), trackH), trackRadius))
                using (var fillBrush = new SolidBrush(AccentColor))
                {
                    g.FillPath(fillBrush, fillPath);
                }
            }

            float thumbCx = pad + fillW;
            float thumbCy = Height / 2f;
            float outerR = DpiHelper.SF(_dragging ? 9.5f : (_hovered ? 9f : 8.5f));
            float innerR = DpiHelper.SF(_dragging ? 4.5f : (_hovered ? 5.5f : 5f));

            using (var shadowBrush = new SolidBrush(Color.FromArgb(30, 0, 0, 0)))
                g.FillEllipse(shadowBrush, thumbCx - outerR, thumbCy - outerR + DpiHelper.SF(1f), outerR * 2, outerR * 2);

            using (var outerBrush = new SolidBrush(Color.White))
            using (var borderPen = new Pen(Color.FromArgb(205, 212, 220), DpiHelper.SF(1f)))
            {
                g.FillEllipse(outerBrush, thumbCx - outerR, thumbCy - outerR, outerR * 2, outerR * 2);
                g.DrawEllipse(borderPen, thumbCx - outerR, thumbCy - outerR, outerR * 2, outerR * 2);
            }

            using (var innerBrush = new SolidBrush(AccentColor))
                g.FillEllipse(innerBrush, thumbCx - innerR, thumbCy - innerR, innerR * 2, innerR * 2);
        }
    }

    /// <summary>
    /// 现代圆角按钮，支持主按钮（蓝色强调）与次按钮（浅灰边框）两种风格。
    /// </summary>
    public class ModernButton : Button
    {
        private bool _hovered;
        private bool _pressed;

        public bool IsPrimary { get; set; }
        public int CornerRadius { get; set; }

        public ModernButton()
        {
            CornerRadius = DpiHelper.S(6);
            FlatStyle = FlatStyle.Flat;
            FlatAppearance.BorderSize = 0;
            Cursor = Cursors.Hand;
            SetStyle(ControlStyles.AllPaintingInWmPaint | ControlStyles.OptimizedDoubleBuffer |
                     ControlStyles.ResizeRedraw | ControlStyles.UserPaint, true);
        }

        protected override void OnMouseEnter(EventArgs e)
        {
            base.OnMouseEnter(e);
            _hovered = true;
            Invalidate();
        }

        protected override void OnMouseLeave(EventArgs e)
        {
            base.OnMouseLeave(e);
            _hovered = false;
            _pressed = false;
            Invalidate();
        }

        protected override void OnMouseDown(MouseEventArgs mevent)
        {
            base.OnMouseDown(mevent);
            if (mevent.Button == MouseButtons.Left)
            {
                _pressed = true;
                Invalidate();
            }
        }

        protected override void OnMouseUp(MouseEventArgs mevent)
        {
            base.OnMouseUp(mevent);
            _pressed = false;
            Invalidate();
        }

        protected override void OnPaint(PaintEventArgs e)
        {
            var g = e.Graphics;
            g.SmoothingMode = SmoothingMode.AntiAlias;
            g.TextRenderingHint = System.Drawing.Text.TextRenderingHint.ClearTypeGridFit;

            Color bg;
            Color border;
            Color fg;

            if (!Enabled)
            {
                bg = Color.FromArgb(240, 242, 245);
                border = Color.FromArgb(224, 228, 234);
                fg = Color.FromArgb(160, 166, 174);
            }
            else if (IsPrimary)
            {
                bg = _pressed ? Color.FromArgb(0, 82, 155)
                   : (_hovered ? Color.FromArgb(16, 118, 208) : Color.FromArgb(0, 103, 192));
                border = bg;
                fg = Color.White;
            }
            else
            {
                bg = _pressed ? Color.FromArgb(230, 235, 242)
                   : (_hovered ? Color.FromArgb(242, 245, 249) : Color.White);
                border = Color.FromArgb(212, 218, 226);
                fg = Color.FromArgb(32, 36, 42);
            }

            if (Parent != null)
            {
                Color pBg = Parent.BackColor == Color.Transparent ? Color.White : Parent.BackColor;
                var card = Parent as CardPanel;
                if (card != null) pBg = card.FillColor;
                using (var parentBrush = new SolidBrush(pBg))
                    g.FillRectangle(parentBrush, ClientRectangle);
            }

            var rect = new RectangleF(0.5f, 0.5f, Width - 1.5f, Height - 1.5f);
            using (var path = CardPanel.CreateRoundRect(rect, CornerRadius))
            using (var fill = new SolidBrush(bg))
            using (var pen = new Pen(border, 1f))
            {
                g.FillPath(fill, path);
                g.DrawPath(pen, path);
            }

            TextRenderer.DrawText(
                g,
                Text,
                Font,
                ClientRectangle,
                fg,
                TextFormatFlags.HorizontalCenter | TextFormatFlags.VerticalCenter | TextFormatFlags.SingleLine);
        }
    }
}
