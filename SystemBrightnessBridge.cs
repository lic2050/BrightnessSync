using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Windows.Forms;

namespace BrightnessSync
{
    public class SystemBrightnessBridge : NativeWindow, IDisposable
    {
        private const int WM_INPUT = 0x00FF;
        private const int WM_DISPLAYCHANGE = 0x007E;
        private const int WM_POWERBROADCAST = 0x0218;
        private const int WM_HOTKEY = 0x0312;
        private const int WM_APP_SHOW_SETTINGS = 0x8001;
        private const int PBT_APMRESUMESUSPEND = 0x0007;
        private const int PBT_APMRESUMEAUTOMATIC = 0x0012;
        private const int PBT_POWERSETTINGCHANGE = 0x8013;

        private const uint RIDEV_INPUTSINK = 0x00000100;
        private const uint RID_INPUT = 0x10000003;
        private const uint RIM_TYPEHID = 2;
        private const uint RIDI_PREPARSEDDATA = 0x20000005;

        private const int HIDP_STATUS_SUCCESS = 0x00110000;
        private const int HidP_Input = 0;

        private const int HOTKEY_ID_UP = 1001;
        private const int HOTKEY_ID_DOWN = 1002;

        // GUID_DEVICE_POWER_POLICY_VIDEO_BRIGHTNESS (VIDEONORMALLEVEL)
        private static readonly Guid GUID_VIDEO_BRIGHTNESS =
            new Guid("aded5e82-b909-4619-9949-f5d71dac0bcb");
        private static readonly Guid GUID_SUB_VIDEO =
            new Guid("7516b95f-f776-4464-8c53-06167f40cc99");

        private AppConfig _config;
        private IntPtr _powerNotifyHandle = IntPtr.Zero;
        private bool _ignoreInitialPowerNotify = true;
        private DateTime _suppressPowerNotifyUntilUtc = DateTime.MinValue;
        private int _lastWrittenPowerValue = -1;

        // Track currently held consumer usages per device handle to handle press vs hold
        private readonly Dictionary<IntPtr, HashSet<ushort>> _activeUsagesByDevice =
            new Dictionary<IntPtr, HashSet<ushort>>();
        private readonly Dictionary<IntPtr, byte[]> _preparsedCache =
            new Dictionary<IntPtr, byte[]>();

        private readonly Timer _repeatTimer;
        private int _heldDirection; // +1 up, -1 down, 0 none
        private DateTime _holdStartUtc;

        private bool _disposed;

        public bool HotkeyUpRegistered { get; private set; }
        public bool HotkeyDownRegistered { get; private set; }
        public bool RawInputRegistered { get; private set; }

        public event Action<int> BrightnessStepRequested; // +1 or -1
        public event Action<int> SystemPowerBrightnessChanged;
        public event Action DisplayConfigurationChanged;
        public event Action<ushort, ushort> HidConsumerKeyDetected; // usagePage, usage
        public event Action ShowSettingsRequested;

        public SystemBrightnessBridge(AppConfig config)
        {
            _config = config ?? new AppConfig();

            var cp = new CreateParams
            {
                Caption = "BrightnessSyncHiddenBridge",
                X = 0,
                Y = 0,
                Width = 0,
                Height = 0,
                Parent = IntPtr.Zero
            };
            CreateHandle(cp);

            _repeatTimer = new Timer { Interval = 75 };
            _repeatTimer.Tick += OnRepeatTick;

            RegisterRawConsumerInput();
            RegisterPowerNotification();
            ReloadBindings(_config);
        }

        public void ReloadBindings(AppConfig config)
        {
            _config = config ?? _config;

            UnregisterHotKey(Handle, HOTKEY_ID_UP);
            UnregisterHotKey(Handle, HOTKEY_ID_DOWN);
            HotkeyUpRegistered = false;
            HotkeyDownRegistered = false;

            if (_config.EnableCustomHotkeys)
            {
                if (_config.HotkeyUpVk != 0)
                {
                    HotkeyUpRegistered = RegisterHotKey(
                        Handle, HOTKEY_ID_UP, _config.HotkeyUpModifiers | 0x4000 /* MOD_NOREPEAT */, _config.HotkeyUpVk);
                }
                if (_config.HotkeyDownVk != 0)
                {
                    HotkeyDownRegistered = RegisterHotKey(
                        Handle, HOTKEY_ID_DOWN, _config.HotkeyDownModifiers | 0x4000 /* MOD_NOREPEAT */, _config.HotkeyDownVk);
                }
            }
        }

        public void WriteSystemPowerBrightness(int percent)
        {
            if (!_config.WritePowerBrightness) return;
            int clamped = Math.Max(0, Math.Min(100, percent));

            IntPtr pScheme = IntPtr.Zero;
            try
            {
                if (PowerGetActiveScheme(IntPtr.Zero, out pScheme) != 0 || pScheme == IntPtr.Zero)
                    return;

                Guid scheme = (Guid)Marshal.PtrToStructure(pScheme, typeof(Guid));
                Guid sub = GUID_SUB_VIDEO;
                Guid setting = GUID_VIDEO_BRIGHTNESS;

                _lastWrittenPowerValue = clamped;
                _suppressPowerNotifyUntilUtc = DateTime.UtcNow.AddMilliseconds(800);

                PowerWriteACValueIndex(IntPtr.Zero, ref scheme, ref sub, ref setting, (uint)clamped);
                PowerWriteDCValueIndex(IntPtr.Zero, ref scheme, ref sub, ref setting, (uint)clamped);
                PowerSetActiveScheme(IntPtr.Zero, ref scheme);
            }
            catch
            {
                // Ignore if power policy API denies access
            }
            finally
            {
                if (pScheme != IntPtr.Zero)
                    LocalFree(pScheme);
            }
        }

        public int? ReadSystemPowerBrightness()
        {
            IntPtr pScheme = IntPtr.Zero;
            try
            {
                if (PowerGetActiveScheme(IntPtr.Zero, out pScheme) != 0 || pScheme == IntPtr.Zero)
                    return null;

                Guid scheme = (Guid)Marshal.PtrToStructure(pScheme, typeof(Guid));
                Guid sub = GUID_SUB_VIDEO;
                Guid setting = GUID_VIDEO_BRIGHTNESS;
                uint val = 0;
                if (PowerReadACValueIndex(IntPtr.Zero, ref scheme, ref sub, ref setting, out val) == 0)
                    return (int)Math.Max(0, Math.Min(100, val));
            }
            catch { }
            finally
            {
                if (pScheme != IntPtr.Zero)
                    LocalFree(pScheme);
            }
            return null;
        }

        private void RegisterRawConsumerInput()
        {
            var rid = new RAWINPUTDEVICE[1];
            rid[0].usUsagePage = 0x0C; // Consumer
            rid[0].usUsage = 0x01;     // Consumer Control
            rid[0].dwFlags = RIDEV_INPUTSINK;
            rid[0].hwndTarget = Handle;

            RawInputRegistered = RegisterRawInputDevices(rid, 1, (uint)Marshal.SizeOf(typeof(RAWINPUTDEVICE)));
        }

        private void RegisterPowerNotification()
        {
            Guid guid = GUID_VIDEO_BRIGHTNESS;
            _ignoreInitialPowerNotify = true;
            IntPtr regHandle;
            if (PowerSettingRegisterNotification(ref guid, 0, Handle, out regHandle) == 0)
            {
                _powerNotifyHandle = regHandle;
            }
        }

        protected override void WndProc(ref Message m)
        {
            switch (m.Msg)
            {
                case WM_INPUT:
                    HandleRawInput(m.LParam);
                    break;

                case WM_HOTKEY:
                    int id = m.WParam.ToInt32();
                    if (id == HOTKEY_ID_UP && BrightnessStepRequested != null)
                        BrightnessStepRequested(1);
                    else if (id == HOTKEY_ID_DOWN && BrightnessStepRequested != null)
                        BrightnessStepRequested(-1);
                    break;

                case WM_POWERBROADCAST:
                    int pbt = m.WParam.ToInt32();
                    if (pbt == PBT_POWERSETTINGCHANGE)
                        HandlePowerBroadcast(m.LParam);
                    else if ((pbt == PBT_APMRESUMESUSPEND || pbt == PBT_APMRESUMEAUTOMATIC) && DisplayConfigurationChanged != null)
                        DisplayConfigurationChanged();
                    break;

                case WM_DISPLAYCHANGE:
                    if (DisplayConfigurationChanged != null)
                        DisplayConfigurationChanged();
                    break;

                case WM_APP_SHOW_SETTINGS:
                    if (ShowSettingsRequested != null)
                        ShowSettingsRequested();
                    break;
            }
            base.WndProc(ref m);
        }

        private void HandlePowerBroadcast(IntPtr lParam)
        {
            if (lParam == IntPtr.Zero) return;

            var setting = (POWERBROADCAST_SETTING)Marshal.PtrToStructure(lParam, typeof(POWERBROADCAST_SETTING));
            if (setting.PowerSetting != GUID_VIDEO_BRIGHTNESS || setting.DataLength < 4)
                return;

            int offset = Marshal.OffsetOf(typeof(POWERBROADCAST_SETTING), "Data").ToInt32();
            int pct = Marshal.ReadInt32(lParam, offset);
            pct = Math.Max(0, Math.Min(100, pct));

            if (_ignoreInitialPowerNotify)
            {
                _ignoreInitialPowerNotify = false;
                return;
            }

            if (DateTime.UtcNow <= _suppressPowerNotifyUntilUtc && pct == _lastWrittenPowerValue)
                return;

            if (_config.ListenPowerBrightness && SystemPowerBrightnessChanged != null)
                SystemPowerBrightnessChanged(pct);
        }

        private void HandleRawInput(IntPtr hRawInput)
        {
            uint size = 0;
            uint headerSize = (uint)Marshal.SizeOf(typeof(RAWINPUTHEADER));
            if (GetRawInputData(hRawInput, RID_INPUT, IntPtr.Zero, ref size, headerSize) != 0 || size == 0)
                return;

            IntPtr buf = Marshal.AllocHGlobal((int)size);
            try
            {
                if (GetRawInputData(hRawInput, RID_INPUT, buf, ref size, headerSize) != size)
                    return;

                var header = (RAWINPUTHEADER)Marshal.PtrToStructure(buf, typeof(RAWINPUTHEADER));
                if (header.dwType != RIM_TYPEHID)
                    return;

                byte[] preparsed = GetPreparsedData(header.hDevice);
                if (preparsed == null)
                    return;

                int rawHidOffset = (int)headerSize;
                uint dwSizeHid = (uint)Marshal.ReadInt32(buf, rawHidOffset);
                uint dwCount = (uint)Marshal.ReadInt32(buf, rawHidOffset + 4);
                int dataOffset = rawHidOffset + 8;

                if (dwSizeHid == 0 || dwCount == 0 || dataOffset + (dwSizeHid * dwCount) > size)
                    return;

                GCHandle pinnedPreparsed = GCHandle.Alloc(preparsed, GCHandleType.Pinned);
                try
                {
                    IntPtr pPreparsed = pinnedPreparsed.AddrOfPinnedObject();
                    HIDP_CAPS caps;
                    if (HidP_GetCaps(pPreparsed, out caps) != HIDP_STATUS_SUCCESS)
                        return;

                    for (uint i = 0; i < dwCount; i++)
                    {
                        byte[] report = new byte[dwSizeHid];
                        Marshal.Copy(IntPtr.Add(buf, dataOffset + (int)(i * dwSizeHid)), report, 0, (int)dwSizeHid);

                        uint usageCount = Math.Max(8u, caps.NumberInputButtonCaps);
                        ushort[] usages = new ushort[usageCount];
                        int status = HidP_GetUsages(
                            HidP_Input,
                            0x0C,
                            0,
                            usages,
                            ref usageCount,
                            pPreparsed,
                            report,
                            dwSizeHid);

                        if (status == HIDP_STATUS_SUCCESS)
                        {
                            ProcessConsumerUsages(header.hDevice, usages, (int)usageCount);
                        }
                    }
                }
                finally
                {
                    pinnedPreparsed.Free();
                }
            }
            catch
            {
                // Keep message pump resilient against malformed HID reports
            }
            finally
            {
                Marshal.FreeHGlobal(buf);
            }
        }

        private void ProcessConsumerUsages(IntPtr hDevice, ushort[] usages, int count)
        {
            HashSet<ushort> prev;
            if (!_activeUsagesByDevice.TryGetValue(hDevice, out prev))
            {
                prev = new HashSet<ushort>();
                _activeUsagesByDevice[hDevice] = prev;
            }

            var current = new HashSet<ushort>();
            for (int i = 0; i < count; i++)
            {
                ushort u = usages[i];
                if (u != 0)
                    current.Add(u);
            }

            foreach (ushort u in current)
            {
                if (!prev.Contains(u))
                {
                    if (HidConsumerKeyDetected != null)
                        HidConsumerKeyDetected(0x0C, u);

                    if (_config.EnableConsumerKeys)
                    {
                        if (u == _config.ConsumerUpUsage)
                            StartConsumerHold(1);
                        else if (u == _config.ConsumerDownUsage)
                            StartConsumerHold(-1);
                    }
                }
            }

            // Stop repeat if the held brightness key was released
            if (_heldDirection == 1 && !current.Contains(_config.ConsumerUpUsage))
                StopConsumerHold();
            else if (_heldDirection == -1 && !current.Contains(_config.ConsumerDownUsage))
                StopConsumerHold();

            _activeUsagesByDevice[hDevice] = current;
        }

        private void StartConsumerHold(int direction)
        {
            _heldDirection = direction;
            _holdStartUtc = DateTime.UtcNow;
            if (BrightnessStepRequested != null)
                BrightnessStepRequested(direction);
            _repeatTimer.Start();
        }

        private void StopConsumerHold()
        {
            _heldDirection = 0;
            _repeatTimer.Stop();
        }

        private void OnRepeatTick(object sender, EventArgs e)
        {
            if (_heldDirection == 0)
            {
                _repeatTimer.Stop();
                return;
            }

            if ((DateTime.UtcNow - _holdStartUtc).TotalMilliseconds < 380)
                return;

            if (BrightnessStepRequested != null)
                BrightnessStepRequested(_heldDirection);
        }

        private byte[] GetPreparsedData(IntPtr hDevice)
        {
            byte[] cached;
            if (_preparsedCache.TryGetValue(hDevice, out cached))
                return cached;

            uint size = 0;
            GetRawInputDeviceInfo(hDevice, RIDI_PREPARSEDDATA, IntPtr.Zero, ref size);
            if (size == 0) return null;

            byte[] data = new byte[size];
            GCHandle pin = GCHandle.Alloc(data, GCHandleType.Pinned);
            try
            {
                if (GetRawInputDeviceInfo(hDevice, RIDI_PREPARSEDDATA, pin.AddrOfPinnedObject(), ref size) == unchecked((uint)-1))
                    return null;
            }
            finally
            {
                pin.Free();
            }

            _preparsedCache[hDevice] = data;
            return data;
        }

        public void Dispose()
        {
            if (_disposed) return;
            _disposed = true;

            _repeatTimer.Stop();
            _repeatTimer.Dispose();

            if (Handle != IntPtr.Zero)
            {
                UnregisterHotKey(Handle, HOTKEY_ID_UP);
                UnregisterHotKey(Handle, HOTKEY_ID_DOWN);
            }

            if (_powerNotifyHandle != IntPtr.Zero)
            {
                try { PowerSettingUnregisterNotification(_powerNotifyHandle); } catch { }
                _powerNotifyHandle = IntPtr.Zero;
            }

            DestroyHandle();
        }

        #region P/Invoke

        [StructLayout(LayoutKind.Sequential)]
        private struct RAWINPUTDEVICE
        {
            public ushort usUsagePage;
            public ushort usUsage;
            public uint dwFlags;
            public IntPtr hwndTarget;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct RAWINPUTHEADER
        {
            public uint dwType;
            public uint dwSize;
            public IntPtr hDevice;
            public IntPtr wParam;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct HIDP_CAPS
        {
            public ushort Usage;
            public ushort UsagePage;
            public ushort InputReportByteLength;
            public ushort OutputReportByteLength;
            public ushort FeatureReportByteLength;
            [MarshalAs(UnmanagedType.ByValArray, SizeConst = 17)]
            public ushort[] Reserved;
            public ushort NumberLinkCollectionNodes;
            public ushort NumberInputButtonCaps;
            public ushort NumberInputValueCaps;
            public ushort NumberInputDataIndices;
            public ushort NumberOutputButtonCaps;
            public ushort NumberOutputValueCaps;
            public ushort NumberOutputDataIndices;
            public ushort NumberFeatureButtonCaps;
            public ushort NumberFeatureValueCaps;
            public ushort NumberFeatureDataIndices;
        }

        [StructLayout(LayoutKind.Sequential)]
        private struct POWERBROADCAST_SETTING
        {
            public Guid PowerSetting;
            public uint DataLength;
            public byte Data;
        }

        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool RegisterRawInputDevices(RAWINPUTDEVICE[] pRawInputDevices, uint uiNumDevices, uint cbSize);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern uint GetRawInputData(IntPtr hRawInput, uint uiCommand, IntPtr pData, ref uint pcbSize, uint cbSizeHeader);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern uint GetRawInputDeviceInfo(IntPtr hDevice, uint uiCommand, IntPtr pData, ref uint pcbSize);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool RegisterHotKey(IntPtr hWnd, int id, uint fsModifiers, uint vk);

        [DllImport("user32.dll", SetLastError = true)]
        private static extern bool UnregisterHotKey(IntPtr hWnd, int id);

        [DllImport("hid.dll")]
        private static extern int HidP_GetCaps(IntPtr PreparsedData, out HIDP_CAPS Capabilities);

        [DllImport("hid.dll")]
        private static extern int HidP_GetUsages(
            int ReportType,
            ushort UsagePage,
            ushort LinkCollection,
            [Out] ushort[] UsageList,
            ref uint UsageLength,
            IntPtr PreparsedData,
            [In] byte[] Report,
            uint ReportLength);

        [DllImport("powrprof.dll", SetLastError = true)]
        private static extern uint PowerSettingRegisterNotification(ref Guid SettingGuid, uint Flags, IntPtr Recipient, out IntPtr RegistrationHandle);

        [DllImport("powrprof.dll", SetLastError = true)]
        private static extern uint PowerSettingUnregisterNotification(IntPtr RegistrationHandle);

        [DllImport("powrprof.dll")]
        private static extern uint PowerGetActiveScheme(IntPtr UserRootPowerKey, out IntPtr ActivePolicyGuid);

        [DllImport("powrprof.dll")]
        private static extern uint PowerReadACValueIndex(IntPtr RootPowerKey, ref Guid SchemeGuid, ref Guid SubGroupOfPowerSettingsGuid, ref Guid PowerSettingGuid, out uint AcValueIndex);

        [DllImport("powrprof.dll")]
        private static extern uint PowerWriteACValueIndex(IntPtr RootPowerKey, ref Guid SchemeGuid, ref Guid SubGroupOfPowerSettingsGuid, ref Guid PowerSettingGuid, uint AcValueIndex);

        [DllImport("powrprof.dll")]
        private static extern uint PowerWriteDCValueIndex(IntPtr RootPowerKey, ref Guid SchemeGuid, ref Guid SubGroupOfPowerSettingsGuid, ref Guid PowerSettingGuid, uint DcValueIndex);

        [DllImport("powrprof.dll")]
        private static extern uint PowerSetActiveScheme(IntPtr UserRootPowerKey, ref Guid SchemeGuid);

        [DllImport("kernel32.dll")]
        private static extern IntPtr LocalFree(IntPtr hMem);

        #endregion
    }
}
