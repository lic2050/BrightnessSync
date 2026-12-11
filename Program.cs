using System;
using System.Runtime.InteropServices;
using System.Threading;
using System.Windows.Forms;

namespace BrightnessSync
{
    internal static class Program
    {
        private const string MutexName = @"Local\BrightnessSync_SingleInstance_Mutex";
        private const int WM_APP_SHOW_SETTINGS = 0x8001;

        [STAThread]
        private static int Main(string[] args)
        {
            bool startMinimized = false;
            bool testProbe = false;

            if (args != null)
            {
                foreach (var a in args)
                {
                    if (string.Equals(a, "--minimized", StringComparison.OrdinalIgnoreCase))
                        startMinimized = true;
                    else if (string.Equals(a, "--probe", StringComparison.OrdinalIgnoreCase))
                        testProbe = true;
                }
            }

            if (testProbe)
            {
                return RunProbe();
            }

            bool createdNew;
            using (var mutex = new Mutex(true, MutexName, out createdNew))
            {
                if (!createdNew)
                {
                    IntPtr existing = FindWindow(null, "BrightnessSyncHiddenBridge");
                    if (existing != IntPtr.Zero)
                        PostMessage(existing, WM_APP_SHOW_SETTINGS, IntPtr.Zero, IntPtr.Zero);
                    return 0;
                }

                try { SetProcessDPIAware(); } catch { }
                Application.EnableVisualStyles();
                Application.SetCompatibleTextRenderingDefault(false);
                Application.ThreadException += (s, e) => LogException(e.Exception);
                AppDomain.CurrentDomain.UnhandledException += (s, e) => LogException(e.ExceptionObject as Exception);

                using (var form = new MainForm(startMinimized))
                {
                    Application.Run(form);
                }
            }
            return 0;
        }

        private static int RunProbe()
        {
            var cfg = ConfigManager.Load();
            using (var mc = new MonitorController())
            using (var bridge = new SystemBrightnessBridge(cfg))
            {
                Console.WriteLine("RawInputRegistered=" + bridge.RawInputRegistered);
                Console.WriteLine("HotkeyUpRegistered=" + bridge.HotkeyUpRegistered);
                Console.WriteLine("HotkeyDownRegistered=" + bridge.HotkeyDownRegistered);
                var pwr = bridge.ReadSystemPowerBrightness();
                Console.WriteLine("SystemPowerBrightness=" + (pwr.HasValue ? pwr.Value.ToString() : "N/A"));

                var mons = mc.GetMonitors();
                Console.WriteLine("MonitorCount=" + mons.Count);
                foreach (var m in mons)
                {
                    var map = cfg.GetOrCreateMapping(m.DeviceKey, m.FriendlyName);
                    Console.WriteLine(string.Format(
                        "Monitor: {0} | Key={1} | Primary={2} | DDC={3} | Range={4}..{5} | Current={6}% | Mapped({7}%)={8}%",
                        m.FriendlyName,
                        m.DeviceKey,
                        m.IsPrimary,
                        m.IsDdcSupported,
                        m.HwMin,
                        m.HwMax,
                        m.CurrentPercent,
                        cfg.MasterBrightness,
                        map.MapBrightness(cfg.MasterBrightness)));
                }
            }
            return 0;
        }

        private static void LogException(Exception ex)
        {
            if (ex == null) return;
            try
            {
                if (!System.IO.Directory.Exists(ConfigManager.ConfigDir))
                    System.IO.Directory.CreateDirectory(ConfigManager.ConfigDir);
                string path = System.IO.Path.Combine(ConfigManager.ConfigDir, "error.log");
                System.IO.File.AppendAllText(
                    path,
                    DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss ") + ex + Environment.NewLine);
            }
            catch { }
        }

        [DllImport("user32.dll")]
        private static extern bool SetProcessDPIAware();

        [DllImport("user32.dll", CharSet = CharSet.Auto)]
        private static extern IntPtr FindWindow(string lpClassName, string lpWindowName);

        [DllImport("user32.dll")]
        private static extern bool PostMessage(IntPtr hWnd, int Msg, IntPtr wParam, IntPtr lParam);
    }
}
