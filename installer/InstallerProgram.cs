using System;
using System.Diagnostics;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.IO;
using System.Reflection;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;
using Microsoft.Win32;

[assembly: AssemblyTitle("BrightnessSync 安装程序")]
[assembly: AssemblyDescription("BrightnessSync Windows 安装与卸载向导")]
[assembly: AssemblyProduct("BrightnessSync")]
[assembly: AssemblyVersion("1.0.0.0")]
[assembly: AssemblyFileVersion("1.0.0.0")]

namespace BrightnessSyncSetup
{
    internal static class InstallerProgram
    {
        private const string AppName = "BrightnessSync";
        private const string AppVersion = "1.0.0";
        private const string ExeName = "BrightnessSync.exe";
        private const string UninstallerName = "Uninstall.exe";
        private const string RunRegPath = @"Software\Microsoft\Windows\CurrentVersion\Run";
        private const string UninstallRegPath = @"Software\Microsoft\Windows\CurrentVersion\Uninstall\BrightnessSync";

        [STAThread]
        private static int Main(string[] args)
        {
            try { SetProcessDPIAware(); } catch { }
            Application.EnableVisualStyles();
            Application.SetCompatibleTextRenderingDefault(false);

            bool uninstall = false;
            bool silent = false;
            string customDir = null;

            if (args != null)
            {
                for (int i = 0; i < args.Length; i++)
                {
                    string a = args[i];
                    if (string.Equals(a, "--uninstall", StringComparison.OrdinalIgnoreCase))
                        uninstall = true;
                    else if (string.Equals(a, "--silent", StringComparison.OrdinalIgnoreCase))
                        silent = true;
                    else if (a.StartsWith("--dir=", StringComparison.OrdinalIgnoreCase))
                        customDir = a.Substring("--dir=".Length).Trim('"');
                }
            }

            if (uninstall)
            {
                return RunUninstall(silent);
            }

            if (silent)
            {
                string target = string.IsNullOrEmpty(customDir) ? GetDefaultInstallDir() : customDir;
                try
                {
                    PerformInstall(target, true, true, false, false);
                    return 0;
                }
                catch (Exception ex)
                {
                    Console.Error.WriteLine(ex.Message);
                    return 1;
                }
            }

            using (var form = new SetupForm())
            {
                Application.Run(form);
            }
            return 0;
        }

        internal static string GetDefaultInstallDir()
        {
            return Path.Combine(
                Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                "Programs",
                AppName);
        }

        internal static void PerformInstall(
            string installDir,
            bool createDesktopShortcut,
            bool createStartMenuShortcut,
            bool enableAutoStart,
            bool launchAfter)
        {
            if (string.IsNullOrWhiteSpace(installDir))
                throw new ArgumentException("安装路径不能为空。");

            StopRunningApp();

            Directory.CreateDirectory(installDir);

            string targetExe = Path.Combine(installDir, ExeName);
            using (var stream = Assembly.GetExecutingAssembly().GetManifestResourceStream(ExeName))
            {
                if (stream == null)
                    throw new InvalidOperationException("安装包内部缺少主程序资源：" + ExeName);

                using (var fs = new FileStream(targetExe, FileMode.Create, FileAccess.Write, FileShare.None))
                {
                    stream.CopyTo(fs);
                }
            }

            // 复制安装程序自身作为卸载入口
            string selfPath = Assembly.GetExecutingAssembly().Location;
            string uninstallerPath = Path.Combine(installDir, UninstallerName);
            if (!string.Equals(Path.GetFullPath(selfPath), Path.GetFullPath(uninstallerPath), StringComparison.OrdinalIgnoreCase))
            {
                File.Copy(selfPath, uninstallerPath, true);
            }

            if (createDesktopShortcut)
            {
                string desktopLnk = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory),
                    AppName + ".lnk");
                CreateShortcut(desktopLnk, targetExe, "", installDir, "外接显示器系统亮度同步工具");
            }

            if (createStartMenuShortcut)
            {
                string startMenuDir = Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.Programs),
                    AppName);
                Directory.CreateDirectory(startMenuDir);
                CreateShortcut(Path.Combine(startMenuDir, AppName + ".lnk"), targetExe, "", installDir, "外接显示器系统亮度同步工具");
                CreateShortcut(Path.Combine(startMenuDir, "卸载 " + AppName + ".lnk"), uninstallerPath, "--uninstall", installDir, "卸载 BrightnessSync");
            }

            SetAutoStart(enableAutoStart, targetExe);
            RegisterUninstallEntry(installDir, targetExe, uninstallerPath);

            if (launchAfter)
            {
                Process.Start(new ProcessStartInfo
                {
                    FileName = targetExe,
                    WorkingDirectory = installDir,
                    UseShellExecute = true
                });
            }
        }

        private static int RunUninstall(bool silent)
        {
            if (!silent)
            {
                var r = MessageBox.Show(
                    "确定要卸载 BrightnessSync 吗？\n（已保存的亮度映射配置文件将保留在 LocalAppData\\BrightnessSync 中）",
                    "卸载 BrightnessSync",
                    MessageBoxButtons.YesNo,
                    MessageBoxIcon.Question);
                if (r != DialogResult.Yes) return 0;
            }

            try
            {
                StopRunningApp();

                string installDir = null;
                using (var key = Registry.CurrentUser.OpenSubKey(UninstallRegPath, false))
                {
                    if (key != null)
                        installDir = key.GetValue("InstallLocation") as string;
                }
                if (string.IsNullOrEmpty(installDir))
                    installDir = Path.GetDirectoryName(Assembly.GetExecutingAssembly().Location);

                // 清理快捷方式
                TryDeleteFile(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.DesktopDirectory), AppName + ".lnk"));
                TryDeleteDir(Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.Programs), AppName));

                // 清理开机自启与卸载注册表
                SetAutoStart(false, null);
                try { Registry.CurrentUser.DeleteSubKeyTree(UninstallRegPath, false); } catch { }

                // 删除主程序；若是安装目录内的 Uninstall.exe 自身运行，则延迟删除目录
                if (!string.IsNullOrEmpty(installDir) && Directory.Exists(installDir))
                {
                    TryDeleteFile(Path.Combine(installDir, ExeName));
                    string selfPath = Path.GetFullPath(Assembly.GetExecutingAssembly().Location);
                    if (selfPath.StartsWith(Path.GetFullPath(installDir), StringComparison.OrdinalIgnoreCase))
                    {
                        Process.Start(new ProcessStartInfo
                        {
                            FileName = "cmd.exe",
                            Arguments = "/c ping 127.0.0.1 -n 2 > nul & rmdir /s /q \"" + installDir + "\"",
                            CreateNoWindow = true,
                            WindowStyle = ProcessWindowStyle.Hidden,
                            UseShellExecute = false
                        });
                    }
                    else
                    {
                        TryDeleteDir(installDir);
                    }
                }

                if (!silent)
                {
                    MessageBox.Show("BrightnessSync 已成功卸载。", "卸载完成", MessageBoxButtons.OK, MessageBoxIcon.Information);
                }
                return 0;
            }
            catch (Exception ex)
            {
                if (!silent)
                    MessageBox.Show("卸载过程中发生错误：" + ex.Message, "卸载失败", MessageBoxButtons.OK, MessageBoxIcon.Error);
                return 1;
            }
        }

        private static void StopRunningApp()
        {
            foreach (var proc in Process.GetProcessesByName(AppName))
            {
                try
                {
                    proc.Kill();
                    proc.WaitForExit(3000);
                }
                catch { }
            }
            Thread.Sleep(200);
        }

        private static void SetAutoStart(bool enabled, string exePath)
        {
            try
            {
                using (var key = Registry.CurrentUser.OpenSubKey(RunRegPath, true))
                {
                    if (key == null) return;
                    if (enabled && !string.IsNullOrEmpty(exePath))
                        key.SetValue(AppName, "\"" + exePath + "\" --minimized");
                    else
                        key.DeleteValue(AppName, false);
                }
            }
            catch { }
        }

        private static void RegisterUninstallEntry(string installDir, string exePath, string uninstallerPath)
        {
            using (var key = Registry.CurrentUser.CreateSubKey(UninstallRegPath))
            {
                if (key == null) return;
                key.SetValue("DisplayName", AppName);
                key.SetValue("DisplayVersion", AppVersion);
                key.SetValue("Publisher", "BrightnessSync");
                key.SetValue("InstallLocation", installDir);
                key.SetValue("DisplayIcon", exePath + ",0");
                key.SetValue("UninstallString", "\"" + uninstallerPath + "\" --uninstall");
                key.SetValue("QuietUninstallString", "\"" + uninstallerPath + "\" --uninstall --silent");
                key.SetValue("NoModify", 1, RegistryValueKind.DWord);
                key.SetValue("NoRepair", 1, RegistryValueKind.DWord);
                try
                {
                    var fi = new FileInfo(exePath);
                    key.SetValue("EstimatedSize", (int)Math.Max(1, fi.Length / 1024), RegistryValueKind.DWord);
                }
                catch { }
            }
        }

        private static void CreateShortcut(string lnkPath, string targetPath, string arguments, string workDir, string description)
        {
            Type shellType = Type.GetTypeFromProgID("WScript.Shell");
            if (shellType == null) return;
            object shell = Activator.CreateInstance(shellType);
            try
            {
                object shortcut = shellType.InvokeMember(
                    "CreateShortcut",
                    BindingFlags.InvokeMethod,
                    null,
                    shell,
                    new object[] { lnkPath });

                Type scType = shortcut.GetType();
                scType.InvokeMember("TargetPath", BindingFlags.SetProperty, null, shortcut, new object[] { targetPath });
                scType.InvokeMember("Arguments", BindingFlags.SetProperty, null, shortcut, new object[] { arguments ?? "" });
                scType.InvokeMember("WorkingDirectory", BindingFlags.SetProperty, null, shortcut, new object[] { workDir ?? "" });
                scType.InvokeMember("Description", BindingFlags.SetProperty, null, shortcut, new object[] { description ?? "" });
                scType.InvokeMember("IconLocation", BindingFlags.SetProperty, null, shortcut, new object[] { targetPath + ",0" });
                scType.InvokeMember("Save", BindingFlags.InvokeMethod, null, shortcut, null);
                Marshal.FinalReleaseComObject(shortcut);
            }
            finally
            {
                Marshal.FinalReleaseComObject(shell);
            }
        }

        private static void TryDeleteFile(string path)
        {
            try { if (File.Exists(path)) File.Delete(path); } catch { }
        }

        private static void TryDeleteDir(string path)
        {
            try { if (Directory.Exists(path)) Directory.Delete(path, true); } catch { }
        }

        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();
    }

    internal class SetupForm : Form
    {
        private readonly float _dpiScale;
        private TextBox _txtDir;
        private CheckBox _chkDesktop;
        private CheckBox _chkStartMenu;
        private CheckBox _chkAutoStart;
        private CheckBox _chkLaunch;
        private Button _btnInstall;
        private Button _btnCancel;
        private Label _lblStatus;

        private int S(int px) { return (int)Math.Round(px * _dpiScale); }
        private float SF(float px) { return px * _dpiScale; }
        private Point Pt(int x, int y) { return new Point(S(x), S(y)); }
        private Size Sz(int w, int h) { return new Size(S(w), S(h)); }

        public SetupForm()
        {
            using (var g = Graphics.FromHwnd(IntPtr.Zero))
                _dpiScale = Math.Max(1.0f, g.DpiX / 96f);

            AutoScaleMode = AutoScaleMode.None;
            Text = "BrightnessSync 安装向导";
            Font = new Font("Microsoft YaHei UI", 9f);
            FormBorderStyle = FormBorderStyle.FixedDialog;
            MaximizeBox = false;
            StartPosition = FormStartPosition.CenterScreen;
            ClientSize = Sz(510, 376);
            BackColor = Color.FromArgb(243, 245, 249);
            Icon = Icon.ExtractAssociatedIcon(Assembly.GetExecutingAssembly().Location);

            BuildUi();
        }

        private void BuildUi()
        {
            // Top banner
            var banner = new Panel
            {
                Dock = DockStyle.Top,
                Height = S(80),
                BackColor = Color.White
            };
            banner.Paint += (s, e) =>
            {
                e.Graphics.SmoothingMode = SmoothingMode.AntiAlias;
                using (var pen = new Pen(Color.FromArgb(228, 232, 238), 1f))
                    e.Graphics.DrawLine(pen, 0, banner.Height - 1, banner.Width, banner.Height - 1);

                // Sun emblem
                float cx = SF(38), cy = SF(40), r = SF(15);
                var gold = Color.FromArgb(245, 178, 32);
                using (var b = new SolidBrush(gold))
                using (var p = new Pen(gold, SF(2.2f)))
                {
                    p.StartCap = LineCap.Round;
                    p.EndCap = LineCap.Round;
                    e.Graphics.FillEllipse(b, cx - r * 0.45f, cy - r * 0.45f, r * 0.9f, r * 0.9f);
                    for (int i = 0; i < 8; i++)
                    {
                        double a = i * Math.PI / 4.0;
                        e.Graphics.DrawLine(p,
                            cx + (float)(Math.Cos(a) * (r * 0.72f)),
                            cy + (float)(Math.Sin(a) * (r * 0.72f)),
                            cx + (float)(Math.Cos(a) * r),
                            cy + (float)(Math.Sin(a) * r));
                    }
                }
            };
            Controls.Add(banner);

            banner.Controls.Add(new Label
            {
                Text = "安装 BrightnessSync",
                Font = new Font("Microsoft YaHei UI", 12.5f, FontStyle.Bold),
                ForeColor = Color.FromArgb(28, 32, 38),
                Location = Pt(68, 16),
                Size = Sz(340, 28),
                BackColor = Color.White
            });

            banner.Controls.Add(new Label
            {
                Text = "版本 1.0.0  ·  外接显示器系统亮度同步与比例映射工具",
                Font = new Font("Microsoft YaHei UI", 8.5f),
                ForeColor = Color.FromArgb(105, 114, 126),
                Location = Pt(68, 46),
                Size = Sz(420, 22),
                BackColor = Color.White
            });

            int pad = 22;
            int y = 98;

            Controls.Add(new Label
            {
                Text = "安装目录：",
                ForeColor = Color.FromArgb(28, 32, 38),
                Location = Pt(pad, y),
                Size = Sz(140, 22)
            });

            y += 26;
            _txtDir = new TextBox
            {
                Text = InstallerProgram.GetDefaultInstallDir(),
                Location = Pt(pad, y),
                Size = Sz(374, 28)
            };
            Controls.Add(_txtDir);

            var btnBrowse = new Button
            {
                Text = "浏览...",
                Location = Pt(pad + 382, y - 1),
                Size = Sz(84, 28),
                FlatStyle = FlatStyle.System
            };
            btnBrowse.Click += (s, e) =>
            {
                using (var dlg = new FolderBrowserDialog { SelectedPath = _txtDir.Text, Description = "选择 BrightnessSync 安装目录" })
                {
                    if (dlg.ShowDialog(this) == DialogResult.OK)
                        _txtDir.Text = Path.Combine(dlg.SelectedPath, "BrightnessSync");
                }
            };
            Controls.Add(btnBrowse);

            y += 44;
            _chkDesktop = new CheckBox
            {
                Text = "创建桌面快捷方式",
                Checked = true,
                Location = Pt(pad, y),
                Size = Sz(216, 26)
            };
            Controls.Add(_chkDesktop);

            _chkStartMenu = new CheckBox
            {
                Text = "添加到开始菜单",
                Checked = true,
                Location = Pt(pad + 230, y),
                Size = Sz(216, 26)
            };
            Controls.Add(_chkStartMenu);

            y += 32;
            _chkAutoStart = new CheckBox
            {
                Text = "开机自动启动（后台托盘）",
                Checked = true,
                Location = Pt(pad, y),
                Size = Sz(224, 26)
            };
            Controls.Add(_chkAutoStart);

            _chkLaunch = new CheckBox
            {
                Text = "安装完成后立即启动",
                Checked = true,
                Location = Pt(pad + 230, y),
                Size = Sz(216, 26)
            };
            Controls.Add(_chkLaunch);

            y += 44;
            _lblStatus = new Label
            {
                Text = "安装后可在 Windows「设置 → 应用」中随时卸载。",
                ForeColor = Color.FromArgb(105, 114, 126),
                Font = new Font("Microsoft YaHei UI", 8.5f),
                Location = Pt(pad, y),
                Size = Sz(466, 24)
            };
            Controls.Add(_lblStatus);

            y += 44;
            _btnInstall = new Button
            {
                Text = "立即安装",
                Location = Pt(510 - pad - 216, y),
                Size = Sz(110, 36),
                BackColor = Color.FromArgb(0, 103, 192),
                ForeColor = Color.White,
                FlatStyle = FlatStyle.Flat,
                Font = new Font("Microsoft YaHei UI", 9.2f, FontStyle.Bold),
                Cursor = Cursors.Hand
            };
            _btnInstall.FlatAppearance.BorderSize = 0;
            _btnInstall.Click += OnInstallClick;
            Controls.Add(_btnInstall);

            _btnCancel = new Button
            {
                Text = "取消",
                Location = Pt(510 - pad - 96, y),
                Size = Sz(96, 36),
                FlatStyle = FlatStyle.System
            };
            _btnCancel.Click += (s, e) => Close();
            Controls.Add(_btnCancel);
        }

        private void OnInstallClick(object sender, EventArgs e)
        {
            _btnInstall.Enabled = false;
            _lblStatus.Text = "正在安装文件并注册快捷方式...";
            Application.DoEvents();

            try
            {
                InstallerProgram.PerformInstall(
                    _txtDir.Text.Trim(),
                    _chkDesktop.Checked,
                    _chkStartMenu.Checked,
                    _chkAutoStart.Checked,
                    _chkLaunch.Checked);

                _lblStatus.Text = "安装完成！";
                _lblStatus.ForeColor = Color.FromArgb(20, 130, 60);
                MessageBox.Show(
                    "BrightnessSync 已成功安装到：\n" + _txtDir.Text.Trim(),
                    "安装完成",
                    MessageBoxButtons.OK,
                    MessageBoxIcon.Information);
                Close();
            }
            catch (Exception ex)
            {
                _btnInstall.Enabled = true;
                _lblStatus.Text = "安装失败：" + ex.Message;
                _lblStatus.ForeColor = Color.IndianRed;
                MessageBox.Show("安装失败：" + ex.Message, "错误", MessageBoxButtons.OK, MessageBoxIcon.Error);
            }
        }
    }
}
