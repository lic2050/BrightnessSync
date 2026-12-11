using System;
using System.Collections.Generic;
using System.IO;
using System.Runtime.Serialization;
using System.Runtime.Serialization.Json;
using System.Text;
using Microsoft.Win32;

namespace BrightnessSync
{
    [DataContract]
    public class MonitorMapping
    {
        [DataMember] public string DeviceKey { get; set; }
        [DataMember] public string FriendlyName { get; set; }
        [DataMember] public bool Enabled { get; set; }
        [DataMember] public int MinBrightness { get; set; }
        [DataMember] public int MaxBrightness { get; set; }

        public MonitorMapping()
        {
            Enabled = true;
            MinBrightness = 0;
            MaxBrightness = 100;
        }

        public int MapBrightness(int masterPercent)
        {
            int m = Math.Max(0, Math.Min(100, masterPercent));
            int min = Math.Max(0, Math.Min(100, MinBrightness));
            int max = Math.Max(0, Math.Min(100, MaxBrightness));
            double val = min + (m / 100.0) * (max - min);
            return Math.Max(0, Math.Min(100, (int)Math.Round(val)));
        }
    }

    [DataContract]
    public class AppConfig
    {
        [DataMember] public int MasterBrightness { get; set; }
        [DataMember] public int StepPercent { get; set; }
        [DataMember] public bool ShowOsd { get; set; }

        // Listen to HID Consumer Control keys (0x006F Brightness+, 0x0070 Brightness-)
        [DataMember] public bool EnableConsumerKeys { get; set; }
        [DataMember] public ushort ConsumerUpUsage { get; set; }
        [DataMember] public ushort ConsumerDownUsage { get; set; }

        // Global hotkey fallback / complement (e.g. Ctrl+Alt+Up / Down)
        [DataMember] public bool EnableCustomHotkeys { get; set; }
        [DataMember] public uint HotkeyUpModifiers { get; set; } // MOD_CONTROL=2, MOD_ALT=1, MOD_SHIFT=4, MOD_WIN=8
        [DataMember] public uint HotkeyUpVk { get; set; }
        [DataMember] public uint HotkeyDownModifiers { get; set; }
        [DataMember] public uint HotkeyDownVk { get; set; }

        // Windows Power Plan Brightness sync (GUID_DEVICE_POWER_POLICY_VIDEO_BRIGHTNESS)
        [DataMember] public bool ListenPowerBrightness { get; set; }
        [DataMember] public bool WritePowerBrightness { get; set; }

        [DataMember] public List<MonitorMapping> Monitors { get; set; }

        public AppConfig()
        {
            MasterBrightness = 80;
            StepPercent = 5;
            ShowOsd = true;
            EnableConsumerKeys = true;
            ConsumerUpUsage = 0x006F;
            ConsumerDownUsage = 0x0070;
            EnableCustomHotkeys = false;
            HotkeyUpModifiers = 0x0002 | 0x0001;   // Ctrl + Alt
            HotkeyUpVk = 0x26;                    // Up Arrow
            HotkeyDownModifiers = 0x0002 | 0x0001; // Ctrl + Alt
            HotkeyDownVk = 0x28;                  // Down Arrow
            ListenPowerBrightness = true;
            WritePowerBrightness = true;
            Monitors = new List<MonitorMapping>();
        }

        public MonitorMapping GetOrCreateMapping(string deviceKey, string friendlyName)
        {
            if (Monitors == null) Monitors = new List<MonitorMapping>();
            foreach (var m in Monitors)
            {
                if (string.Equals(m.DeviceKey, deviceKey, StringComparison.OrdinalIgnoreCase))
                {
                    if (!string.IsNullOrEmpty(friendlyName))
                        m.FriendlyName = friendlyName;
                    return m;
                }
            }

            var created = new MonitorMapping
            {
                DeviceKey = deviceKey,
                FriendlyName = friendlyName,
                Enabled = true,
                MinBrightness = 0,
                MaxBrightness = 100
            };
            Monitors.Add(created);
            return created;
        }
    }

    public static class ConfigManager
    {
        private const string RunRegistryPath = @"Software\Microsoft\Windows\CurrentVersion\Run";
        private const string RunValueName = "BrightnessSync";

        public static string ConfigDir
        {
            get
            {
                return Path.Combine(
                    Environment.GetFolderPath(Environment.SpecialFolder.LocalApplicationData),
                    "BrightnessSync");
            }
        }

        public static string ConfigPath
        {
            get { return Path.Combine(ConfigDir, "config.json"); }
        }

        public static AppConfig Load()
        {
            try
            {
                if (File.Exists(ConfigPath))
                {
                    byte[] bytes = File.ReadAllBytes(ConfigPath);
                    using (var ms = new MemoryStream(bytes))
                    {
                        var ser = new DataContractJsonSerializer(typeof(AppConfig));
                        var cfg = ser.ReadObject(ms) as AppConfig;
                        if (cfg != null)
                        {
                            if (cfg.Monitors == null) cfg.Monitors = new List<MonitorMapping>();
                            if (cfg.StepPercent < 1 || cfg.StepPercent > 50) cfg.StepPercent = 5;
                            if (cfg.ConsumerUpUsage == 0) cfg.ConsumerUpUsage = 0x006F;
                            if (cfg.ConsumerDownUsage == 0) cfg.ConsumerDownUsage = 0x0070;
                            return cfg;
                        }
                    }
                }
            }
            catch
            {
                // Fall back to defaults on corrupt config
            }
            return new AppConfig();
        }

        public static void Save(AppConfig config)
        {
            try
            {
                if (!Directory.Exists(ConfigDir))
                    Directory.CreateDirectory(ConfigDir);

                using (var ms = new MemoryStream())
                {
                    using (var writer = JsonReaderWriterFactory.CreateJsonWriter(
                        ms, Encoding.UTF8, true, true, "  "))
                    {
                        var ser = new DataContractJsonSerializer(typeof(AppConfig));
                        ser.WriteObject(writer, config);
                        writer.Flush();
                    }
                    File.WriteAllBytes(ConfigPath, ms.ToArray());
                }
            }
            catch
            {
                // Ignore transient write failures
            }
        }

        public static bool IsAutoStartEnabled()
        {
            try
            {
                using (var key = Registry.CurrentUser.OpenSubKey(RunRegistryPath, false))
                {
                    return key != null && key.GetValue(RunValueName) != null;
                }
            }
            catch
            {
                return false;
            }
        }

        public static void SetAutoStart(bool enabled, string exePath)
        {
            try
            {
                using (var key = Registry.CurrentUser.OpenSubKey(RunRegistryPath, true))
                {
                    if (key == null) return;
                    if (enabled)
                        key.SetValue(RunValueName, "\"" + exePath + "\" --minimized");
                    else
                        key.DeleteValue(RunValueName, false);
                }
            }
            catch
            {
                // Ignore registry errors
            }
        }
    }
}
