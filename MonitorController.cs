using System;
using System.Collections.Concurrent;
using System.Collections.Generic;
using System.IO;
using System.Management;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;

namespace BrightnessSync
{
    public class MonitorInfoItem
    {
        public string DeviceKey { get; set; }
        public string FriendlyName { get; set; }
        public string DisplayName { get; set; }
        public uint HwMin { get; set; }
        public uint HwMax { get; set; }
        public int CurrentPercent { get; set; }
        public bool IsDdcSupported { get; set; }
        public bool IsPrimary { get; set; }
    }

    public class MonitorController : IDisposable
    {
        private const byte VCP_LUMINANCE = 0x10;

        private class PhysicalTarget
        {
            public string DeviceKey;
            public string FriendlyName;
            public string DisplayName;
            public IntPtr Handle;
            public uint HwMin;
            public uint HwMax;
            public int CurrentPercent;
            public bool IsDdcSupported;
            public bool UseLowLevelVcp;
            public bool IsPrimary;
            public PHYSICAL_MONITOR RawStruct;
        }

        private struct PendingTransition
        {
            public int StartPercent;
            public int TargetPercent;
            public DateTime StartUtc;
            public int DurationMs;
        }

        private readonly object _lock = new object();
        private readonly object _refreshLock = new object();
        private List<PhysicalTarget> _targets = new List<PhysicalTarget>();

        // Background smooth transition queue for DDC/CI writes
        private readonly ConcurrentDictionary<string, PendingTransition> _pendingWrites =
            new ConcurrentDictionary<string, PendingTransition>(StringComparer.OrdinalIgnoreCase);
        private readonly ConcurrentDictionary<string, bool> _preferLowLevelKeys =
            new ConcurrentDictionary<string, bool>(StringComparer.OrdinalIgnoreCase);
        private readonly AutoResetEvent _writeSignal = new AutoResetEvent(false);
        private readonly AutoResetEvent _refreshDone = new AutoResetEvent(false);
        private volatile bool _refreshRequested;
        private readonly Thread _workerThread;
        private volatile bool _disposed;

        public event Action<string, int> MonitorBrightnessApplied;

        public MonitorController()
        {
            _workerThread = new Thread(WorkerLoop)
            {
                IsBackground = true,
                Name = "DdcWriteWorker"
            };
            _workerThread.Start();
            RefreshMonitors();
        }

        public List<MonitorInfoItem> GetMonitors()
        {
            lock (_lock)
            {
                var list = new List<MonitorInfoItem>(_targets.Count);
                foreach (var t in _targets)
                {
                    list.Add(new MonitorInfoItem
                    {
                        DeviceKey = t.DeviceKey,
                        FriendlyName = t.FriendlyName,
                        DisplayName = t.DisplayName,
                        HwMin = t.HwMin,
                        HwMax = t.HwMax,
                        CurrentPercent = t.CurrentPercent,
                        IsDdcSupported = t.IsDdcSupported,
                        IsPrimary = t.IsPrimary
                    });
                }
                return list;
            }
        }

        public void RefreshMonitors()
        {
            if (_disposed) return;
            if (Thread.CurrentThread == _workerThread)
            {
                RefreshMonitorsOnWorker();
                return;
            }

            _refreshDone.Reset();
            _refreshRequested = true;
            _writeSignal.Set();
            _refreshDone.WaitOne(5000);
        }

        private void RefreshMonitorsOnWorker()
        {
            lock (_refreshLock)
            {
                var wmiNames = QueryWmiFriendlyNames();
                var newTargets = new List<PhysicalTarget>();

                EnumDisplayMonitors(IntPtr.Zero, IntPtr.Zero,
                    delegate(IntPtr hMonitor, IntPtr hdcMonitor, ref RECT lprcMonitor, IntPtr dwData)
                    {
                        var mi = new MONITORINFOEX();
                        mi.cbSize = Marshal.SizeOf(typeof(MONITORINFOEX));
                        if (!GetMonitorInfo(hMonitor, ref mi))
                            return true;

                        bool isPrimary = (mi.dwFlags & 1) != 0;
                        string gdiDevice = mi.szDevice;

                        string deviceId = null;
                        string deviceString = null;
                        var dd = new DISPLAY_DEVICE();
                        dd.cb = Marshal.SizeOf(typeof(DISPLAY_DEVICE));
                        if (EnumDisplayDevices(gdiDevice, 0, ref dd, 0x00000001)) // EDD_GET_DEVICE_INTERFACE_NAME
                        {
                            deviceId = dd.DeviceID;
                            deviceString = dd.DeviceString;
                        }
                        else
                        {
                            dd.cb = Marshal.SizeOf(typeof(DISPLAY_DEVICE));
                            if (EnumDisplayDevices(gdiDevice, 0, ref dd, 0))
                            {
                                deviceId = dd.DeviceID;
                                deviceString = dd.DeviceString;
                            }
                        }

                        string normKey = NormalizeDeviceKey(deviceId, gdiDevice);
                        string friendly = LookupWmiName(wmiNames, normKey);
                        if (string.IsNullOrEmpty(friendly))
                            friendly = !string.IsNullOrEmpty(deviceString) ? deviceString : gdiDevice;

                        uint count = 0;
                        if (GetNumberOfPhysicalMonitorsFromHMONITOR(hMonitor, out count) && count > 0)
                        {
                            var arr = new PHYSICAL_MONITOR[count];
                            if (GetPhysicalMonitorsFromHMONITOR(hMonitor, count, arr))
                            {
                                for (int i = 0; i < arr.Length; i++)
                                {
                                    var pm = arr[i];
                                    string key = count == 1 ? normKey : (normKey + "#" + i);

                                    uint min = 0, cur = 0, max = 100;
                                    bool useLowLevel = _preferLowLevelKeys.ContainsKey(key);
                                    bool ok = ProbeBrightnessWithRetry(pm.hPhysicalMonitor, ref useLowLevel, out min, out cur, out max);
                                    if (useLowLevel)
                                        _preferLowLevelKeys[key] = true;

                                    int pct = ok && max > min
                                        ? (int)Math.Round(((cur - min) / (double)(max - min)) * 100.0)
                                        : 0;

                                    if (!ok)
                                        LogDdc("Refresh probe failed for " + friendly + " (" + key + ") err=" + Marshal.GetLastWin32Error());

                                    newTargets.Add(new PhysicalTarget
                                    {
                                        DeviceKey = key,
                                        FriendlyName = friendly,
                                        DisplayName = gdiDevice,
                                        Handle = pm.hPhysicalMonitor,
                                        HwMin = min,
                                        HwMax = max,
                                        CurrentPercent = Math.Max(0, Math.Min(100, pct)),
                                        IsDdcSupported = ok && max > min,
                                        UseLowLevelVcp = useLowLevel,
                                        IsPrimary = isPrimary,
                                        RawStruct = pm
                                    });
                                }
                            }
                        }
                        return true;
                    }, IntPtr.Zero);

                lock (_lock)
                {
                    DisposeTargetsLocked();
                    _targets = newTargets;
                }
            }
        }

        private static bool ProbeBrightnessWithRetry(
            IntPtr hPhysicalMonitor,
            ref bool useLowLevel,
            out uint min,
            out uint cur,
            out uint max)
        {
            min = 0;
            cur = 0;
            max = 100;

            for (int attempt = 0; attempt < 3; attempt++)
            {
                if (!useLowLevel && GetMonitorBrightness(hPhysicalMonitor, out min, out cur, out max) && max > min)
                    return true;

                uint vType = 0, vCur = 0, vMax = 0;
                if (GetVCPFeatureAndVCPFeatureReply(hPhysicalMonitor, VCP_LUMINANCE, out vType, out vCur, out vMax) && vMax > 0)
                {
                    min = 0;
                    cur = vCur;
                    max = vMax;
                    useLowLevel = true;
                    return true;
                }

                if (!useLowLevel && GetMonitorBrightness(hPhysicalMonitor, out min, out cur, out max) && max > min)
                    return true;

                Thread.Sleep(35);
            }
            return false;
        }

        public void SetMonitorBrightnessAsync(string deviceKey, int targetPercent)
        {
            int clamped = Math.Max(0, Math.Min(100, targetPercent));
            int cur = GetTargetCurrentPercent(deviceKey);
            int durationMs = Math.Abs(clamped - cur) <= 1 ? 0 : 180;
            _pendingWrites[deviceKey] = new PendingTransition
            {
                StartPercent = cur,
                TargetPercent = clamped,
                StartUtc = DateTime.UtcNow,
                DurationMs = durationMs
            };
            _writeSignal.Set();
        }

        public void ApplyMasterBrightness(AppConfig config)
        {
            if (config == null) return;
            var snapshot = GetMonitors();
            foreach (var mon in snapshot)
            {
                if (!mon.IsDdcSupported) continue;
                var mapping = config.GetOrCreateMapping(mon.DeviceKey, mon.FriendlyName);
                if (!mapping.Enabled) continue;

                int mapped = mapping.MapBrightness(config.MasterBrightness);
                SetMonitorBrightnessAsync(mon.DeviceKey, mapped);
            }
        }

        private void WorkerLoop()
        {
            while (!_disposed)
            {
                if (_refreshRequested)
                {
                    _refreshRequested = false;
                    RefreshMonitorsOnWorker();
                    _refreshDone.Set();
                }

                if (_pendingWrites.IsEmpty)
                {
                    _writeSignal.WaitOne(250);
                    if (_disposed) break;

                    if (_refreshRequested)
                    {
                        _refreshRequested = false;
                        RefreshMonitorsOnWorker();
                        _refreshDone.Set();
                    }

                    if (!_pendingWrites.IsEmpty)
                        Thread.Sleep(15);
                }

                bool anyRemaining = false;
                var keys = new List<string>(_pendingWrites.Keys);
                for (int kIdx = 0; kIdx < keys.Count; kIdx++)
                {
                    string key = keys[kIdx];
                    PendingTransition trans;
                    if (!_pendingWrites.TryGetValue(key, out trans))
                        continue;

                    double progress = trans.DurationMs <= 0
                        ? 1.0
                        : Math.Min(1.0, (DateTime.UtcNow - trans.StartUtc).TotalMilliseconds / trans.DurationMs);
                    double eased = progress * progress * (3.0 - 2.0 * progress);
                    int nextPercent = progress >= 1.0
                        ? trans.TargetPercent
                        : (int)Math.Round(trans.StartPercent + (trans.TargetPercent - trans.StartPercent) * eased);

                    int currentPercent = GetTargetCurrentPercent(key);
                    if (nextPercent != currentPercent)
                    {
                        bool ok = TryWriteTarget(key, nextPercent, false);
                        if (!ok)
                        {
                            LogDdc("Write failed for " + key + " target=" + nextPercent + ", refreshing handles and retrying.");
                            RefreshMonitorsOnWorker();
                            Thread.Sleep(25);
                            ok = TryWriteTarget(key, nextPercent, true);
                            if (!ok)
                            {
                                LogDdc("Write retry STILL failed for " + key + " err=" + Marshal.GetLastWin32Error());
                                PendingTransition drop;
                                _pendingWrites.TryRemove(key, out drop);
                                continue;
                            }
                        }

                        if (ok && MonitorBrightnessApplied != null)
                            MonitorBrightnessApplied(key, nextPercent);
                    }

                    PendingTransition latest;
                    if (_pendingWrites.TryGetValue(key, out latest))
                    {
                        if (progress >= 1.0 && latest.StartUtc == trans.StartUtc && latest.TargetPercent == trans.TargetPercent)
                        {
                            ((ICollection<KeyValuePair<string, PendingTransition>>)_pendingWrites).Remove(
                                new KeyValuePair<string, PendingTransition>(key, latest));
                        }
                        else
                        {
                            anyRemaining = true;
                        }
                    }

                    if (kIdx + 1 < keys.Count)
                        Thread.Sleep(5);
                }

                if (anyRemaining && !_disposed && !_refreshRequested)
                    Thread.Sleep(15);
            }
        }

        private int GetTargetCurrentPercent(string key)
        {
            lock (_lock)
            {
                foreach (var t in _targets)
                {
                    if (string.Equals(t.DeviceKey, key, StringComparison.OrdinalIgnoreCase))
                        return t.CurrentPercent;
                }
            }
            return 0;
        }

        private bool TryWriteTarget(string key, int targetPercent, bool forceLowLevelFallback)
        {
            IntPtr handle = IntPtr.Zero;
            uint hwMin = 0, hwMax = 100;
            bool supported = false;
            bool useLowLevel = false;

            lock (_lock)
            {
                foreach (var t in _targets)
                {
                    if (string.Equals(t.DeviceKey, key, StringComparison.OrdinalIgnoreCase))
                    {
                        handle = t.Handle;
                        hwMin = t.HwMin;
                        hwMax = t.HwMax;
                        supported = t.IsDdcSupported;
                        useLowLevel = t.UseLowLevelVcp;
                        t.CurrentPercent = targetPercent;
                        break;
                    }
                }
            }

            if (!supported || handle == IntPtr.Zero) return false;

            uint rawVal = hwMin + (uint)Math.Round((targetPercent / 100.0) * (hwMax - hwMin));
            bool ok = false;

            if (useLowLevel || forceLowLevelFallback)
            {
                ok = SetVCPFeature(handle, VCP_LUMINANCE, rawVal);
                if (ok)
                    _preferLowLevelKeys[key] = true;
                else
                {
                    Thread.Sleep(35);
                    ok = SetVCPFeature(handle, VCP_LUMINANCE, rawVal) || SetMonitorBrightness(handle, rawVal);
                }
            }
            else
            {
                ok = SetMonitorBrightness(handle, rawVal);
                if (!ok)
                {
                    Thread.Sleep(35);
                    if (SetVCPFeature(handle, VCP_LUMINANCE, rawVal))
                    {
                        _preferLowLevelKeys[key] = true;
                        ok = true;
                    }
                    else
                    {
                        ok = SetMonitorBrightness(handle, rawVal);
                    }
                }
            }

            return ok;
        }

        private static void LogDdc(string message)
        {
            try
            {
                if (!Directory.Exists(ConfigManager.ConfigDir))
                    Directory.CreateDirectory(ConfigManager.ConfigDir);
                string path = Path.Combine(ConfigManager.ConfigDir, "ddc.log");
                File.AppendAllText(path, DateTime.Now.ToString("yyyy-MM-dd HH:mm:ss ") + message + Environment.NewLine);
            }
            catch { }
        }

        private static Dictionary<string, string> QueryWmiFriendlyNames()
        {
            var dict = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            try
            {
                using (var searcher = new ManagementObjectSearcher(@"root\wmi", "SELECT InstanceName, UserFriendlyName FROM WmiMonitorID"))
                {
                    foreach (ManagementObject obj in searcher.Get())
                    {
                        string inst = obj["InstanceName"] as string;
                        ushort[] raw = obj["UserFriendlyName"] as ushort[];
                        if (string.IsNullOrEmpty(inst) || raw == null) continue;

                        var sb = new StringBuilder();
                        foreach (ushort ch in raw)
                        {
                            if (ch == 0) break;
                            sb.Append((char)ch);
                        }
                        string name = sb.ToString().Trim();
                        if (!string.IsNullOrEmpty(name))
                        {
                            string key = NormalizeWmiInstance(inst);
                            dict[key] = name;
                        }
                    }
                }
            }
            catch
            {
                // WMI may fail on virtual/headless environments
            }
            return dict;
        }

        private static string NormalizeWmiInstance(string inst)
        {
            string s = inst.Trim();
            if (s.StartsWith("DISPLAY\\", StringComparison.OrdinalIgnoreCase))
                s = s.Substring("DISPLAY\\".Length);
            int underscore = s.LastIndexOf('_');
            if (underscore > 0)
                s = s.Substring(0, underscore);
            return s.ToUpperInvariant();
        }

        private static string NormalizeDeviceKey(string deviceId, string fallback)
        {
            if (string.IsNullOrEmpty(deviceId))
                return fallback ?? "UNKNOWN";

            string s = deviceId;
            if (s.StartsWith(@"\\?\DISPLAY#", StringComparison.OrdinalIgnoreCase))
                s = s.Substring(@"\\?\DISPLAY#".Length);
            else if (s.StartsWith(@"DISPLAY\", StringComparison.OrdinalIgnoreCase))
                s = s.Substring(@"DISPLAY\".Length);

            int guidIdx = s.IndexOf("#{", StringComparison.Ordinal);
            if (guidIdx > 0)
                s = s.Substring(0, guidIdx);

            return s.Replace('#', '\\').ToUpperInvariant();
        }

        private static string LookupWmiName(Dictionary<string, string> wmiNames, string normKey)
        {
            string val;
            if (wmiNames.TryGetValue(normKey, out val))
                return val;

            foreach (var kv in wmiNames)
            {
                if (normKey.StartsWith(kv.Key, StringComparison.OrdinalIgnoreCase) ||
                    kv.Key.StartsWith(normKey, StringComparison.OrdinalIgnoreCase))
                    return kv.Value;
            }
            return null;
        }

        private void DisposeTargetsLocked()
        {
            if (_targets != null && _targets.Count > 0)
            {
                var arr = new PHYSICAL_MONITOR[_targets.Count];
                for (int i = 0; i < _targets.Count; i++)
                    arr[i] = _targets[i].RawStruct;
                try
                {
                    DestroyPhysicalMonitors((uint)arr.Length, arr);
                }
                catch { }
                _targets.Clear();
            }
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;
            _writeSignal.Set();
            try { _workerThread.Join(500); } catch { }
            lock (_lock)
            {
                DisposeTargetsLocked();
            }
            _writeSignal.Dispose();
            _refreshDone.Dispose();
        }

        #region P/Invoke

        private delegate bool MonitorEnumProc(IntPtr hMonitor, IntPtr hdcMonitor, ref RECT lprcMonitor, IntPtr dwData);

        [StructLayout(LayoutKind.Sequential)]
        private struct RECT
        {
            public int left, top, right, bottom;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Auto)]
        private struct MONITORINFOEX
        {
            public int cbSize;
            public RECT rcMonitor;
            public RECT rcWork;
            public uint dwFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
            public string szDevice;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Auto)]
        private struct DISPLAY_DEVICE
        {
            public int cb;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 32)]
            public string DeviceName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceString;
            public uint StateFlags;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceID;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string DeviceKey;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Auto)]
        private struct PHYSICAL_MONITOR
        {
            public IntPtr hPhysicalMonitor;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 128)]
            public string szPhysicalMonitorDescription;
        }

        [DllImport("user32.dll")]
        private static extern bool EnumDisplayMonitors(IntPtr hdc, IntPtr lprcClip, MonitorEnumProc lpfnEnum, IntPtr dwData);

        [DllImport("user32.dll", CharSet = CharSet.Auto)]
        private static extern bool GetMonitorInfo(IntPtr hMonitor, ref MONITORINFOEX lpmi);

        [DllImport("user32.dll", CharSet = CharSet.Auto)]
        private static extern bool EnumDisplayDevices(string lpDevice, uint iDevNum, ref DISPLAY_DEVICE lpDisplayDevice, uint dwFlags);

        [DllImport("dxva2.dll", SetLastError = true)]
        private static extern bool GetNumberOfPhysicalMonitorsFromHMONITOR(IntPtr hMonitor, out uint pdwNumberOfPhysicalMonitors);

        [DllImport("dxva2.dll", SetLastError = true)]
        private static extern bool GetPhysicalMonitorsFromHMONITOR(IntPtr hMonitor, uint dwPhysicalMonitorArraySize, [Out] PHYSICAL_MONITOR[] pPhysicalMonitorArray);

        [DllImport("dxva2.dll", SetLastError = true)]
        private static extern bool DestroyPhysicalMonitors(uint dwPhysicalMonitorArraySize, PHYSICAL_MONITOR[] pPhysicalMonitorArray);

        [DllImport("dxva2.dll", SetLastError = true)]
        private static extern bool GetMonitorBrightness(IntPtr hMonitor, out uint pdwMinimumBrightness, out uint pdwCurrentBrightness, out uint pdwMaximumBrightness);

        [DllImport("dxva2.dll", SetLastError = true)]
        private static extern bool SetMonitorBrightness(IntPtr hMonitor, uint dwNewBrightness);

        [DllImport("dxva2.dll", SetLastError = true)]
        private static extern bool GetVCPFeatureAndVCPFeatureReply(IntPtr hMonitor, byte bVCPCode, out uint pvct, out uint pdwCurrentValue, out uint pdwMaximumValue);

        [DllImport("dxva2.dll", SetLastError = true)]
        private static extern bool SetVCPFeature(IntPtr hMonitor, byte bVCPCode, uint dwNewValue);

        #endregion
    }
}
