using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Windows.Forms;

namespace BrightnessSync
{
    public class MainForm : Form
    {
        private readonly AppConfig _config;
        private readonly MonitorController _monitors;
        private readonly SystemBrightnessBridge _bridge;
        private readonly OsdForm _osd;

        private NotifyIcon _trayIcon;
        private ToolStripMenuItem _startupMenuItem;
        private Icon _appIcon;

        private Label _headerBadge;
        private ModernSlider _masterSlider;
        private Label _masterValueLabel;
        private NumericUpDown _stepInput;

        private Panel _monitorsPanel;
        private readonly List<MonitorRowControls> _monitorRows = new List<MonitorRowControls>();

        private CheckBox _chkConsumerKeys;
        private CheckBox _chkCustomHotkeys;
        private TextBox _txtHotkeyUp;
        private TextBox _txtHotkeyDown;
        private Label _lblHotkeyStatus;

        private Label _lblLastHid;
        private ModernButton _btnBindHidUp;
        private ModernButton _btnBindHidDown;
        private ushort _lastDetectedHidUsage;

        private CheckBox _chkListenPower;
        private CheckBox _chkWritePower;
        private CheckBox _chkShowOsd;
        private CheckBox _chkAutoStart;

        private bool _updatingUi;
        private bool _allowClose;

        private static readonly Color BgCanvas = Color.FromArgb(243, 245, 249);
        private static readonly Color TextPrimary = Color.FromArgb(28, 32, 38);
        private static readonly Color TextSecondary = Color.FromArgb(105, 114, 126);
        private static readonly Color AccentBlue = Color.FromArgb(0, 103, 192);

        private class MonitorRowControls
        {
            public MonitorInfoItem Info;
            public MonitorMapping Mapping;
            public CheckBox EnabledBox;
            public NumericUpDown MinBox;
            public NumericUpDown MaxBox;
            public Label PreviewLabel;
        }

        private static int S(int px) { return DpiHelper.S(px); }
        private static Point Pt(int x, int y) { return DpiHelper.Pt(x, y); }
        private static Size Sz(int w, int h) { return DpiHelper.Sz(w, h); }

        public MainForm(bool startMinimized)
        {
            _config = ConfigManager.Load();
            _monitors = new MonitorController();
            _osd = new OsdForm();
            _bridge = new SystemBrightnessBridge(_config);

            AutoScaleMode = AutoScaleMode.None;
            _appIcon = CreateSunIcon(S(32));
            Icon = _appIcon;
            Text = "BrightnessSync - 显示器系统亮度同步";
            Font = new Font("Microsoft YaHei UI", 9f);
            FormBorderStyle = FormBorderStyle.FixedSingle;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            ClientSize = Sz(676, 672);
            BackColor = BgCanvas;
            DoubleBuffered = true;

            InitializeUi();
            InitializeTray();
            WireEvents();
            SyncInitialMasterFromHardwareIfFirstRun();
            RebuildMonitorRows();
            LoadConfigToUi();

            if (startMinimized)
            {
                WindowState = FormWindowState.Minimized;
                ShowInTaskbar = false;
                Hide();
            }
        }

        private void SyncInitialMasterFromHardwareIfFirstRun()
        {
            if (_config.Monitors == null || _config.Monitors.Count == 0)
            {
                var list = _monitors.GetMonitors();
                int maxCur = 0;
                int count = 0;
                foreach (var m in list)
                {
                    if (!m.IsDdcSupported) continue;
                    count++;
                    if (m.CurrentPercent > maxCur) maxCur = m.CurrentPercent;
                }
                if (count > 0 && maxCur > 0)
                {
                    _config.MasterBrightness = maxCur;
                    foreach (var m in list)
                    {
                        if (!m.IsDdcSupported) continue;
                        var map = _config.GetOrCreateMapping(m.DeviceKey, m.FriendlyName);
                        map.MinBrightness = 0;
                        map.MaxBrightness = Math.Max(10, (int)Math.Round((m.CurrentPercent * 100.0) / maxCur));
                    }
                    ConfigManager.Save(_config);
                }
            }
        }

        private void InitializeUi()
        {
            int pad = 18;
            int cardW = 676 - pad * 2; // 640 逻辑像素
            int y = 14;

            // Header
            var headerPanel = new Panel
            {
                Location = Pt(pad, y),
                Size = Sz(cardW, 48),
                BackColor = BgCanvas
            };
            headerPanel.Paint += (s, e) =>
            {
                e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
                DrawSunGraphic(e.Graphics, DpiHelper.SF(18), DpiHelper.SF(24), DpiHelper.SF(13), Color.FromArgb(245, 178, 32));
            };
            Controls.Add(headerPanel);

            headerPanel.Controls.Add(new Label
            {
                Text = "BrightnessSync",
                Font = new Font("Microsoft YaHei UI", 12.5f, FontStyle.Bold),
                ForeColor = TextPrimary,
                Location = Pt(42, 2),
                Size = Sz(260, 26),
                BackColor = Color.Transparent
            });

            headerPanel.Controls.Add(new Label
            {
                Text = "外接显示器系统亮度同步与比例映射",
                Font = new Font("Microsoft YaHei UI", 8.5f),
                ForeColor = TextSecondary,
                Location = Pt(42, 27),
                Size = Sz(340, 20),
                BackColor = Color.Transparent
            });

            _headerBadge = new Label
            {
                Text = "检测显示器中...",
                Font = new Font("Microsoft YaHei UI", 8.5f, FontStyle.Bold),
                ForeColor = AccentBlue,
                BackColor = Color.FromArgb(228, 240, 252),
                Location = Pt(cardW - 156, 11),
                Size = Sz(156, 26),
                TextAlign = ContentAlignment.MiddleCenter
            };
            headerPanel.Controls.Add(_headerBadge);

            y += 48 + 10;

            // Card 1: Master brightness
            var cardMaster = new CardPanel
            {
                Location = Pt(pad, y),
                Size = Sz(cardW, 96)
            };
            Controls.Add(cardMaster);

            cardMaster.Controls.Add(new Label
            {
                Text = "系统主亮度",
                Font = new Font("Microsoft YaHei UI", 9.5f, FontStyle.Bold),
                ForeColor = TextPrimary,
                Location = Pt(16, 13),
                Size = Sz(160, 24),
                BackColor = Color.White
            });

            _masterValueLabel = new Label
            {
                Text = "80%",
                Font = new Font("Microsoft YaHei UI", 15f, FontStyle.Bold),
                ForeColor = AccentBlue,
                Location = Pt(cardW - 238, 8),
                Size = Sz(92, 32),
                TextAlign = ContentAlignment.MiddleRight,
                BackColor = Color.White
            };
            cardMaster.Controls.Add(_masterValueLabel);

            cardMaster.Controls.Add(new Label
            {
                Text = "步长%",
                ForeColor = TextSecondary,
                Location = Pt(cardW - 134, 15),
                Size = Sz(54, 22),
                TextAlign = ContentAlignment.MiddleRight,
                BackColor = Color.White
            });

            _stepInput = new NumericUpDown
            {
                Minimum = 1,
                Maximum = 25,
                Value = 5,
                Location = Pt(cardW - 76, 13),
                Size = Sz(60, 26)
            };
            cardMaster.Controls.Add(_stepInput);

            _masterSlider = new ModernSlider
            {
                Minimum = 0,
                Maximum = 100,
                Value = 80,
                Location = Pt(16, 48),
                Size = Sz(cardW - 32, 34)
            };
            cardMaster.Controls.Add(_masterSlider);

            y += 96 + 12;

            // Card 2: Per-monitor proportional mapping
            var cardMonitors = new CardPanel
            {
                Location = Pt(pad, y),
                Size = Sz(cardW, 206)
            };
            Controls.Add(cardMonitors);

            cardMonitors.Controls.Add(new Label
            {
                Text = "显示器比例映射",
                Font = new Font("Microsoft YaHei UI", 9.5f, FontStyle.Bold),
                ForeColor = TextPrimary,
                Location = Pt(16, 13),
                Size = Sz(160, 24),
                BackColor = Color.White
            });

            cardMonitors.Controls.Add(new Label
            {
                Text = "输出 = 最低 + (主亮度/100) × (最高 - 最低)",
                ForeColor = TextSecondary,
                Font = new Font("Microsoft YaHei UI", 8.2f),
                Location = Pt(cardW - 300, 15),
                Size = Sz(284, 20),
                TextAlign = ContentAlignment.MiddleRight,
                BackColor = Color.White
            });

            _monitorsPanel = new Panel
            {
                Location = Pt(14, 40),
                Size = Sz(cardW - 28, 114),
                AutoScroll = true,
                BackColor = Color.White
            };
            cardMonitors.Controls.Add(_monitorsPanel);

            var btnCalibrate = new ModernButton
            {
                Text = "以当前亮度比例校准上限",
                Location = Pt(16, 162),
                Size = Sz(196, 30)
            };
            btnCalibrate.Click += (s, e) => CalibrateFromCurrentHardware();
            cardMonitors.Controls.Add(btnCalibrate);

            var btnRefreshMonitors = new ModernButton
            {
                Text = "刷新显示器",
                Location = Pt(222, 162),
                Size = Sz(112, 30)
            };
            btnRefreshMonitors.Click += (s, e) =>
            {
                _monitors.RefreshMonitors();
                RebuildMonitorRows();
                UpdatePreviews();
            };
            cardMonitors.Controls.Add(btnRefreshMonitors);

            y += 206 + 12;

            // Card 3: Triggers & System Sync
            var cardSync = new CardPanel
            {
                Location = Pt(pad, y),
                Size = Sz(cardW, 224)
            };
            Controls.Add(cardSync);

            cardSync.Controls.Add(new Label
            {
                Text = "触发方式与偏好设置",
                Font = new Font("Microsoft YaHei UI", 9.5f, FontStyle.Bold),
                ForeColor = TextPrimary,
                Location = Pt(16, 13),
                Size = Sz(200, 24),
                BackColor = Color.White
            });

            _chkConsumerKeys = new CheckBox
            {
                Text = "监听键盘硬件亮度键 (HID Consumer 0x006F / 0x0070)",
                ForeColor = TextPrimary,
                Location = Pt(16, 40),
                Size = Sz(cardW - 32, 24),
                BackColor = Color.White
            };
            cardSync.Controls.Add(_chkConsumerKeys);

            _chkCustomHotkeys = new CheckBox
            {
                Text = "启用全局快捷键",
                ForeColor = TextPrimary,
                Location = Pt(16, 69),
                Size = Sz(134, 24),
                BackColor = Color.White
            };
            cardSync.Controls.Add(_chkCustomHotkeys);

            cardSync.Controls.Add(new Label
            {
                Text = "亮度+",
                ForeColor = TextSecondary,
                Location = Pt(154, 71),
                Size = Sz(46, 22),
                TextAlign = ContentAlignment.MiddleRight,
                BackColor = Color.White
            });

            _txtHotkeyUp = new TextBox
            {
                Location = Pt(204, 68),
                Size = Sz(132, 26),
                ReadOnly = true,
                BackColor = Color.FromArgb(245, 247, 250),
                TextAlign = HorizontalAlignment.Center
            };
            AttachHotkeyCapture(_txtHotkeyUp, true);
            cardSync.Controls.Add(_txtHotkeyUp);

            cardSync.Controls.Add(new Label
            {
                Text = "亮度-",
                ForeColor = TextSecondary,
                Location = Pt(344, 71),
                Size = Sz(46, 22),
                TextAlign = ContentAlignment.MiddleRight,
                BackColor = Color.White
            });

            _txtHotkeyDown = new TextBox
            {
                Location = Pt(394, 68),
                Size = Sz(132, 26),
                ReadOnly = true,
                BackColor = Color.FromArgb(245, 247, 250),
                TextAlign = HorizontalAlignment.Center
            };
            AttachHotkeyCapture(_txtHotkeyDown, false);
            cardSync.Controls.Add(_txtHotkeyDown);

            _lblHotkeyStatus = new Label
            {
                Text = "全局快捷键默认关闭",
                ForeColor = TextSecondary,
                Location = Pt(34, 97),
                Size = Sz(cardW - 50, 20),
                Font = new Font("Microsoft YaHei UI", 8.2f),
                BackColor = Color.White
            };
            cardSync.Controls.Add(_lblHotkeyStatus);

            // HID probe capsule bar
            var hidBar = new CardPanel
            {
                Location = Pt(16, 120),
                Size = Sz(cardW - 32, 36),
                CornerRadius = S(7),
                FillColor = Color.FromArgb(245, 248, 252),
                BorderColor = Color.FromArgb(224, 232, 242)
            };
            cardSync.Controls.Add(hidBar);

            int hidBarLogicW = cardW - 32;
            _lblLastHid = new Label
            {
                Text = "HID 探测: 按下键盘亮度键可实时捕获设备码",
                ForeColor = Color.FromArgb(42, 86, 138),
                Font = new Font("Microsoft YaHei UI", 8.3f),
                Location = Pt(10, 8),
                Size = Sz(hidBarLogicW - 210, 20),
                BackColor = Color.FromArgb(245, 248, 252)
            };
            hidBar.Controls.Add(_lblLastHid);

            _btnBindHidUp = new ModernButton
            {
                Text = "设为亮度+",
                Location = Pt(hidBarLogicW - 194, 4),
                Size = Sz(90, 28),
                Enabled = false,
                Font = new Font("Microsoft YaHei UI", 8.2f)
            };
            _btnBindHidUp.Click += (s, e) =>
            {
                if (_lastDetectedHidUsage != 0)
                {
                    _config.ConsumerUpUsage = _lastDetectedHidUsage;
                    SaveAndApplySettings();
                    LoadConfigToUi();
                }
            };
            hidBar.Controls.Add(_btnBindHidUp);

            _btnBindHidDown = new ModernButton
            {
                Text = "设为亮度-",
                Location = Pt(hidBarLogicW - 96, 4),
                Size = Sz(90, 28),
                Enabled = false,
                Font = new Font("Microsoft YaHei UI", 8.2f)
            };
            _btnBindHidDown.Click += (s, e) =>
            {
                if (_lastDetectedHidUsage != 0)
                {
                    _config.ConsumerDownUsage = _lastDetectedHidUsage;
                    SaveAndApplySettings();
                    LoadConfigToUi();
                }
            };
            hidBar.Controls.Add(_btnBindHidDown);

            // 2x2 Preferences grid
            _chkListenPower = new CheckBox
            {
                Text = "监听 Windows 电源亮度变化",
                ForeColor = TextPrimary,
                Location = Pt(16, 165),
                Size = Sz(290, 24),
                BackColor = Color.White
            };
            cardSync.Controls.Add(_chkListenPower);

            _chkWritePower = new CheckBox
            {
                Text = "同步写回 Windows 电源亮度",
                ForeColor = TextPrimary,
                Location = Pt(322, 165),
                Size = Sz(296, 24),
                BackColor = Color.White
            };
            cardSync.Controls.Add(_chkWritePower);

            _chkShowOsd = new CheckBox
            {
                Text = "调节时显示顶部浮窗 (OSD)",
                ForeColor = TextPrimary,
                Location = Pt(16, 192),
                Size = Sz(290, 24),
                BackColor = Color.White
            };
            cardSync.Controls.Add(_chkShowOsd);

            _chkAutoStart = new CheckBox
            {
                Text = "开机自动启动（最小化到托盘）",
                ForeColor = TextPrimary,
                Location = Pt(322, 192),
                Size = Sz(296, 24),
                BackColor = Color.White
            };
            cardSync.Controls.Add(_chkAutoStart);

            y += 224 + 12;

            // Bottom bar
            var lnkConfig = new LinkLabel
            {
                Text = "打开配置目录",
                LinkColor = AccentBlue,
                ActiveLinkColor = Color.FromArgb(0, 82, 155),
                LinkBehavior = LinkBehavior.HoverUnderline,
                Font = new Font("Microsoft YaHei UI", 8.8f),
                Location = Pt(pad, y + 6),
                Size = Sz(140, 22),
                BackColor = BgCanvas
            };
            lnkConfig.LinkClicked += (s, e) =>
            {
                try
                {
                    if (!System.IO.Directory.Exists(ConfigManager.ConfigDir))
                        System.IO.Directory.CreateDirectory(ConfigManager.ConfigDir);
                    Process.Start("explorer.exe", ConfigManager.ConfigDir);
                }
                catch { }
            };
            Controls.Add(lnkConfig);

            var btnHide = new ModernButton
            {
                Text = "最小化到托盘",
                IsPrimary = true,
                Location = Pt(676 - pad - 138, y),
                Size = Sz(138, 34),
                Font = new Font("Microsoft YaHei UI", 9f, FontStyle.Bold)
            };
            btnHide.Click += (s, e) => HideToTray();
            Controls.Add(btnHide);
        }

        private void InitializeTray()
        {
            var menu = new ContextMenuStrip();
            var itemOpen = new ToolStripMenuItem("打开设置面板");
            itemOpen.Font = new Font(itemOpen.Font, FontStyle.Bold);
            itemOpen.Click += (s, e) => RestoreFromTray();
            menu.Items.Add(itemOpen);

            menu.Items.Add(new ToolStripSeparator());

            var itemUp = new ToolStripMenuItem("亮度增加 (+)");
            itemUp.Click += (s, e) => StepMasterBrightness(1);
            menu.Items.Add(itemUp);

            var itemDown = new ToolStripMenuItem("亮度降低 (-)");
            itemDown.Click += (s, e) => StepMasterBrightness(-1);
            menu.Items.Add(itemDown);

            var itemRefresh = new ToolStripMenuItem("刷新显示器");
            itemRefresh.Click += (s, e) =>
            {
                _monitors.RefreshMonitors();
                RebuildMonitorRows();
                UpdatePreviews();
            };
            menu.Items.Add(itemRefresh);

            _startupMenuItem = new ToolStripMenuItem("开机自动启动")
            {
                CheckOnClick = true,
                Checked = ConfigManager.IsAutoStartEnabled()
            };
            _startupMenuItem.Click += (s, e) =>
            {
                ConfigManager.SetAutoStart(_startupMenuItem.Checked, Application.ExecutablePath);
                _updatingUi = true;
                _chkAutoStart.Checked = _startupMenuItem.Checked;
                _updatingUi = false;
            };
            menu.Items.Add(_startupMenuItem);

            menu.Items.Add(new ToolStripSeparator());

            var itemExit = new ToolStripMenuItem("退出");
            itemExit.Click += (s, e) =>
            {
                _allowClose = true;
                Close();
            };
            menu.Items.Add(itemExit);

            _trayIcon = new NotifyIcon
            {
                Icon = _appIcon,
                Text = "BrightnessSync - 系统亮度同步",
                ContextMenuStrip = menu,
                Visible = true
            };
            _trayIcon.MouseClick += (s, e) =>
            {
                if (e.Button == MouseButtons.Left)
                    RestoreFromTray();
            };
        }

        private void WireEvents()
        {
            _masterSlider.ValueChanged += (s, e) =>
            {
                if (_updatingUi) return;
                SetMasterBrightness(_masterSlider.Value, false);
            };

            _stepInput.ValueChanged += (s, e) =>
            {
                if (_updatingUi) return;
                _config.StepPercent = (int)_stepInput.Value;
                ConfigManager.Save(_config);
            };

            EventHandler settingChanged = (s, e) =>
            {
                if (_updatingUi) return;
                SaveAndApplySettings();
            };

            _chkConsumerKeys.CheckedChanged += settingChanged;
            _chkCustomHotkeys.CheckedChanged += settingChanged;
            _chkListenPower.CheckedChanged += settingChanged;
            _chkWritePower.CheckedChanged += settingChanged;
            _chkShowOsd.CheckedChanged += settingChanged;

            _chkAutoStart.CheckedChanged += (s, e) =>
            {
                if (_updatingUi) return;
                ConfigManager.SetAutoStart(_chkAutoStart.Checked, Application.ExecutablePath);
                if (_startupMenuItem != null)
                    _startupMenuItem.Checked = _chkAutoStart.Checked;
            };

            _bridge.BrightnessStepRequested += dir => BeginInvoke((Action)(() => StepMasterBrightness(dir)));

            _bridge.SystemPowerBrightnessChanged += pct => BeginInvoke((Action)(() =>
            {
                SetMasterBrightness(pct, _config.ShowOsd, false);
            }));

            _bridge.DisplayConfigurationChanged += () => BeginInvoke((Action)(() =>
            {
                _monitors.RefreshMonitors();
                RebuildMonitorRows();
                UpdatePreviews();
            }));

            _bridge.HidConsumerKeyDetected += (usagePage, usage) => BeginInvoke((Action)(() =>
            {
                _lastDetectedHidUsage = usage;
                _lblLastHid.Text = string.Format("HID 探测: 捕获 0x{0:X4} (Page 0x{1:X2})", usage, usagePage);
                _btnBindHidUp.Enabled = true;
                _btnBindHidDown.Enabled = true;
            }));

            _bridge.ShowSettingsRequested += () => BeginInvoke((Action)(() => RestoreFromTray()));
        }

        private void RebuildMonitorRows()
        {
            _monitorsPanel.Controls.Clear();
            _monitorRows.Clear();

            var list = _monitors.GetMonitors();
            int supportedCount = 0;
            foreach (var m in list)
                if (m.IsDdcSupported) supportedCount++;

            if (_headerBadge != null)
                _headerBadge.Text = string.Format("已就绪 · {0} 台显示器", supportedCount);

            int y = 2;
            if (list.Count == 0)
            {
                _monitorsPanel.Controls.Add(new Label
                {
                    Text = "未检测到外接显示器。",
                    ForeColor = TextSecondary,
                    Location = Pt(8, 12),
                    Size = Sz(320, 24)
                });
                return;
            }

            int rowLogicW = (676 - 36 - 28) - (list.Count > 2 ? 22 : 4);
            foreach (var mon in list)
            {
                var mapping = _config.GetOrCreateMapping(mon.DeviceKey, mon.FriendlyName);

                var rowPanel = new CardPanel
                {
                    Location = Pt(2, y),
                    Size = Sz(rowLogicW, 50),
                    CornerRadius = S(8),
                    FillColor = Color.FromArgb(247, 249, 252),
                    BorderColor = Color.FromArgb(228, 233, 240)
                };

                var chk = new CheckBox
                {
                    Checked = mapping.Enabled,
                    Enabled = mon.IsDdcSupported,
                    Text = mon.FriendlyName,
                    ForeColor = TextPrimary,
                    BackColor = Color.FromArgb(247, 249, 252),
                    Location = Pt(10, 12),
                    Size = Sz(mon.IsPrimary ? 116 : 158, 26),
                    Font = new Font("Microsoft YaHei UI", 9f, FontStyle.Bold)
                };
                rowPanel.Controls.Add(chk);

                if (mon.IsPrimary)
                {
                    var tagPrimary = new Label
                    {
                        Text = "主屏",
                        Font = new Font("Microsoft YaHei UI", 7.8f, FontStyle.Bold),
                        ForeColor = AccentBlue,
                        BackColor = Color.FromArgb(224, 238, 252),
                        Location = Pt(128, 15),
                        Size = Sz(38, 20),
                        TextAlign = ContentAlignment.MiddleCenter
                    };
                    rowPanel.Controls.Add(tagPrimary);
                }

                var lblMin = new Label
                {
                    Text = "最低%",
                    ForeColor = TextSecondary,
                    BackColor = Color.FromArgb(247, 249, 252),
                    Location = Pt(174, 15),
                    Size = Sz(46, 22),
                    TextAlign = ContentAlignment.MiddleRight
                };
                var numMin = new NumericUpDown
                {
                    Minimum = 0,
                    Maximum = 100,
                    Value = Math.Max(0, Math.Min(100, mapping.MinBrightness)),
                    Location = Pt(222, 13),
                    Size = Sz(60, 26),
                    Enabled = mon.IsDdcSupported
                };

                var lblMax = new Label
                {
                    Text = "最高%",
                    ForeColor = TextSecondary,
                    BackColor = Color.FromArgb(247, 249, 252),
                    Location = Pt(288, 15),
                    Size = Sz(46, 22),
                    TextAlign = ContentAlignment.MiddleRight
                };
                var numMax = new NumericUpDown
                {
                    Minimum = 0,
                    Maximum = 100,
                    Value = Math.Max(0, Math.Min(100, mapping.MaxBrightness)),
                    Location = Pt(336, 13),
                    Size = Sz(60, 26),
                    Enabled = mon.IsDdcSupported
                };

                var lblPreview = new Label
                {
                    Location = Pt(404, 14),
                    Size = Sz(rowLogicW - 416, 22),
                    TextAlign = ContentAlignment.MiddleRight,
                    BackColor = Color.FromArgb(247, 249, 252),
                    ForeColor = mon.IsDdcSupported ? AccentBlue : Color.IndianRed,
                    Font = new Font("Microsoft YaHei UI", 8.5f, FontStyle.Bold)
                };

                var row = new MonitorRowControls
                {
                    Info = mon,
                    Mapping = mapping,
                    EnabledBox = chk,
                    MinBox = numMin,
                    MaxBox = numMax,
                    PreviewLabel = lblPreview
                };

                chk.CheckedChanged += (s, e) =>
                {
                    if (_updatingUi) return;
                    row.Mapping.Enabled = chk.Checked;
                    ConfigManager.Save(_config);
                    ApplyAndRefreshPreviews();
                };
                numMin.ValueChanged += (s, e) =>
                {
                    if (_updatingUi) return;
                    row.Mapping.MinBrightness = (int)numMin.Value;
                    ConfigManager.Save(_config);
                    ApplyAndRefreshPreviews();
                };
                numMax.ValueChanged += (s, e) =>
                {
                    if (_updatingUi) return;
                    row.Mapping.MaxBrightness = (int)numMax.Value;
                    ConfigManager.Save(_config);
                    ApplyAndRefreshPreviews();
                };

                rowPanel.Controls.Add(lblMin);
                rowPanel.Controls.Add(numMin);
                rowPanel.Controls.Add(lblMax);
                rowPanel.Controls.Add(numMax);
                rowPanel.Controls.Add(lblPreview);
                _monitorsPanel.Controls.Add(rowPanel);
                _monitorRows.Add(row);

                y += 56;
            }
        }

        private void CalibrateFromCurrentHardware()
        {
            _monitors.RefreshMonitors();
            var list = _monitors.GetMonitors();
            int maxCur = 0;
            foreach (var mon in list)
            {
                if (!mon.IsDdcSupported) continue;
                var map = _config.GetOrCreateMapping(mon.DeviceKey, mon.FriendlyName);
                if (map.Enabled && mon.CurrentPercent > maxCur)
                    maxCur = mon.CurrentPercent;
            }

            if (maxCur <= 0)
            {
                MessageBox.Show("无法从已启用的显示器读取有效亮度。", "校准失败", MessageBoxButtons.OK, MessageBoxIcon.Warning);
                return;
            }

            _config.MasterBrightness = maxCur;
            foreach (var mon in list)
            {
                if (!mon.IsDdcSupported) continue;
                var map = _config.GetOrCreateMapping(mon.DeviceKey, mon.FriendlyName);
                if (!map.Enabled) continue;
                map.MinBrightness = 0;
                map.MaxBrightness = Math.Max(1, Math.Min(100, (int)Math.Round((mon.CurrentPercent * 100.0) / maxCur)));
            }

            ConfigManager.Save(_config);
            RebuildMonitorRows();
            LoadConfigToUi();
            UpdatePreviews();
        }

        private void LoadConfigToUi()
        {
            _updatingUi = true;
            try
            {
                _masterSlider.Value = Math.Max(0, Math.Min(100, _config.MasterBrightness));
                _masterValueLabel.Text = _config.MasterBrightness + "%";
                _stepInput.Value = Math.Max(1, Math.Min(25, _config.StepPercent));

                _chkConsumerKeys.Text = string.Format(
                    "监听键盘硬件亮度键 (HID Consumer 0x{0:X4} / 0x{1:X4})",
                    _config.ConsumerUpUsage,
                    _config.ConsumerDownUsage);
                _chkConsumerKeys.Checked = _config.EnableConsumerKeys;
                _chkCustomHotkeys.Checked = _config.EnableCustomHotkeys;
                _txtHotkeyUp.Text = FormatHotkey(_config.HotkeyUpModifiers, _config.HotkeyUpVk);
                _txtHotkeyDown.Text = FormatHotkey(_config.HotkeyDownModifiers, _config.HotkeyDownVk);
                _txtHotkeyUp.Enabled = _config.EnableCustomHotkeys;
                _txtHotkeyDown.Enabled = _config.EnableCustomHotkeys;

                _chkListenPower.Checked = _config.ListenPowerBrightness;
                _chkWritePower.Checked = _config.WritePowerBrightness;
                _chkShowOsd.Checked = _config.ShowOsd;
                _chkAutoStart.Checked = ConfigManager.IsAutoStartEnabled();

                UpdateHotkeyStatusLabel();
                UpdatePreviews();
            }
            finally
            {
                _updatingUi = false;
            }
        }

        private void SaveAndApplySettings()
        {
            _config.EnableConsumerKeys = _chkConsumerKeys.Checked;
            _config.EnableCustomHotkeys = _chkCustomHotkeys.Checked;
            _config.ListenPowerBrightness = _chkListenPower.Checked;
            _config.WritePowerBrightness = _chkWritePower.Checked;
            _config.ShowOsd = _chkShowOsd.Checked;
            _txtHotkeyUp.Enabled = _config.EnableCustomHotkeys;
            _txtHotkeyDown.Enabled = _config.EnableCustomHotkeys;
            ConfigManager.Save(_config);

            _bridge.ReloadBindings(_config);
            UpdateHotkeyStatusLabel();
        }

        private void UpdateHotkeyStatusLabel()
        {
            if (!_config.EnableCustomHotkeys)
            {
                _lblHotkeyStatus.Text = "全局快捷键已禁用（勾选上方复选框可启用）";
                _lblHotkeyStatus.ForeColor = TextSecondary;
                return;
            }

            if (_bridge.HotkeyUpRegistered && _bridge.HotkeyDownRegistered)
            {
                _lblHotkeyStatus.Text = "快捷键已生效（点击输入框并按下新组合键可修改）";
                _lblHotkeyStatus.ForeColor = Color.FromArgb(20, 130, 60);
            }
            else
            {
                _lblHotkeyStatus.Text = "部分快捷键可能被其他程序占用，请点击输入框更换组合键";
                _lblHotkeyStatus.ForeColor = Color.DarkOrange;
            }
        }

        private void StepMasterBrightness(int direction)
        {
            int next = _config.MasterBrightness + direction * _config.StepPercent;
            SetMasterBrightness(next, _config.ShowOsd, true);
        }

        private void SetMasterBrightness(int newMaster, bool showOsd, bool writePower = true)
        {
            int clamped = Math.Max(0, Math.Min(100, newMaster));
            _config.MasterBrightness = clamped;
            ConfigManager.Save(_config);

            _monitors.ApplyMasterBrightness(_config);
            if (writePower)
                _bridge.WriteSystemPowerBrightness(clamped);

            _updatingUi = true;
            _masterSlider.Value = clamped;
            _masterValueLabel.Text = clamped + "%";
            _updatingUi = false;

            UpdatePreviews();

            if (_trayIcon != null)
                _trayIcon.Text = "BrightnessSync - 系统亮度 " + clamped + "%";

            if (showOsd)
            {
                var summaries = new List<string>();
                foreach (var r in _monitorRows)
                {
                    if (!r.Info.IsDdcSupported || !r.Mapping.Enabled) continue;
                    int mapped = r.Mapping.MapBrightness(clamped);
                    summaries.Add(r.Info.FriendlyName + ": " + mapped + "%");
                }
                _osd.ShowBrightness(clamped, summaries);
            }
        }

        private void ApplyAndRefreshPreviews()
        {
            _monitors.ApplyMasterBrightness(_config);
            UpdatePreviews();
        }

        private void UpdatePreviews()
        {
            foreach (var r in _monitorRows)
            {
                if (!r.Info.IsDdcSupported)
                {
                    r.PreviewLabel.Text = "不支持 DDC/CI";
                    continue;
                }
                if (!r.Mapping.Enabled)
                {
                    r.PreviewLabel.Text = "已暂停 (" + r.Info.CurrentPercent + "%)";
                    r.PreviewLabel.ForeColor = TextSecondary;
                    continue;
                }
                r.PreviewLabel.ForeColor = AccentBlue;
                int mapped = r.Mapping.MapBrightness(_config.MasterBrightness);
                r.PreviewLabel.Text = string.Format("当前 {0}%  →  目标 {1}%", r.Info.CurrentPercent, mapped);
            }
        }

        private void AttachHotkeyCapture(TextBox tb, bool isUp)
        {
            tb.KeyDown += (s, e) =>
            {
                e.SuppressKeyPress = true;
                e.Handled = true;

                if (e.KeyCode == Keys.ControlKey || e.KeyCode == Keys.ShiftKey ||
                    e.KeyCode == Keys.Menu || e.KeyCode == Keys.LWin || e.KeyCode == Keys.RWin)
                    return;

                uint mods = 0;
                if (e.Control) mods |= 0x0002;
                if (e.Alt) mods |= 0x0001;
                if (e.Shift) mods |= 0x0004;

                uint vk = (uint)e.KeyCode;
                if (isUp)
                {
                    _config.HotkeyUpModifiers = mods;
                    _config.HotkeyUpVk = vk;
                }
                else
                {
                    _config.HotkeyDownModifiers = mods;
                    _config.HotkeyDownVk = vk;
                }

                tb.Text = FormatHotkey(mods, vk);
                SaveAndApplySettings();
            };
        }

        private static string FormatHotkey(uint mods, uint vk)
        {
            if (vk == 0) return "未设置";
            var parts = new List<string>();
            if ((mods & 0x0002) != 0) parts.Add("Ctrl");
            if ((mods & 0x0001) != 0) parts.Add("Alt");
            if ((mods & 0x0004) != 0) parts.Add("Shift");
            if ((mods & 0x0008) != 0) parts.Add("Win");
            parts.Add(((Keys)vk).ToString());
            return string.Join(" + ", parts);
        }

        private void HideToTray()
        {
            ShowInTaskbar = false;
            Hide();
        }

        private void RestoreFromTray()
        {
            Show();
            ShowInTaskbar = true;
            WindowState = FormWindowState.Normal;
            Activate();
        }

        protected override void OnFormClosing(FormClosingEventArgs e)
        {
            if (!_allowClose && e.CloseReason == CloseReason.UserClosing)
            {
                e.Cancel = true;
                HideToTray();
                return;
            }
            base.OnFormClosing(e);
        }

        protected override void Dispose(bool disposing)
        {
            if (disposing)
            {
                if (_trayIcon != null)
                {
                    _trayIcon.Visible = false;
                    _trayIcon.Dispose();
                }
                _bridge.Dispose();
                _monitors.Dispose();
                _osd.Dispose();
                if (_appIcon != null) _appIcon.Dispose();
            }
            base.Dispose(disposing);
        }

        private static void DrawSunGraphic(Graphics g, float cx, float cy, float r, Color color)
        {
            using (var brush = new SolidBrush(color))
            using (var pen = new Pen(color, Math.Max(1.6f, r / 6.5f)))
            {
                pen.StartCap = LineCap.Round;
                pen.EndCap = LineCap.Round;
                g.FillEllipse(brush, cx - r * 0.45f, cy - r * 0.45f, r * 0.9f, r * 0.9f);
                for (int i = 0; i < 8; i++)
                {
                    double a = i * Math.PI / 4.0;
                    g.DrawLine(
                        pen,
                        cx + (float)(Math.Cos(a) * (r * 0.72f)),
                        cy + (float)(Math.Sin(a) * (r * 0.72f)),
                        cx + (float)(Math.Cos(a) * r),
                        cy + (float)(Math.Sin(a) * r));
                }
            }
        }

        private static Icon CreateSunIcon(int size)
        {
            int sz = Math.Max(16, size);
            using (var bmp = new Bitmap(sz, sz))
            using (var g = Graphics.FromImage(bmp))
            {
                g.SmoothingMode = SmoothingMode.AntiAlias;
                g.Clear(Color.Transparent);
                DrawSunGraphic(g, sz / 2f, sz / 2f, sz * 0.42f, Color.FromArgb(255, 200, 50));
                IntPtr hIcon = bmp.GetHicon();
                try
                {
                    using (Icon tmp = Icon.FromHandle(hIcon))
                        return (Icon)tmp.Clone();
                }
                finally
                {
                    DestroyIcon(hIcon);
                }
            }
        }

        [System.Runtime.InteropServices.DllImport("user32.dll")]
        private static extern bool DestroyIcon(IntPtr hIcon);
    }
}
