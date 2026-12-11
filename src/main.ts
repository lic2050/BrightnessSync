import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface MonitorMapping {
  DeviceKey: string;
  FriendlyName: string;
  Enabled: boolean;
  MinBrightness: number;
  MaxBrightness: number;
}

interface AppConfig {
  MasterBrightness: number;
  ShowOsd: boolean;
  ShowTrayIcon: boolean;
  AutostartGuideDismissed: boolean;
  FollowBuiltinBrightness: boolean;
  ResyncOnWake: boolean;
  EnableConsumerKeys: boolean;
  ConsumerUpUsage: number;
  ConsumerDownUsage: number;
  EnableCustomHotkeys: boolean;
  HotkeyUp: string;
  HotkeyDown: string;
  HotkeyUpModifiers: number;
  HotkeyUpVk: number;
  HotkeyDownModifiers: number;
  HotkeyDownVk: number;
  ListenPowerBrightness: boolean;
  WritePowerBrightness: boolean;
  Monitors: MonitorMapping[];
}

interface MonitorInfoItem {
  deviceKey: string;
  friendlyName: string;
  displayName: string;
  hwMin: number;
  hwMax: number;
  currentPercent: number;
  isDdcSupported: boolean;
  isPrimary: boolean;
  isBuiltin: boolean;
}

interface PlatformCapabilities {
  platform: string;
  hasBuiltinDisplay: boolean;
  supportsHidConsumer: boolean;
  supportsPowerBrightness: boolean;
  rawInputRegistered: boolean;
}

interface UiStatePayload {
  config: AppConfig;
  monitors: MonitorInfoItem[];
  capabilities: PlatformCapabilities;
  hotkeyUpRegistered: boolean;
  hotkeyDownRegistered: boolean;
  autostartEnabled: boolean;
  lastHidUsage: number | null;
  lastHidUsagePage: number | null;
}

const DEFAULT_STEP_PERCENT = 5;

const el = {
  headerBadge: document.getElementById("header-badge") as HTMLSpanElement,
  autostartGuideBanner: document.getElementById("autostart-guide-banner") as HTMLElement,
  btnEnableAutostartGuide: document.getElementById("btn-enable-autostart-guide") as HTMLButtonElement,
  btnDismissAutostartGuide: document.getElementById("btn-dismiss-autostart-guide") as HTMLButtonElement,
  autostartHintBanner: document.getElementById("autostart-hint-banner") as HTMLElement,
  autostartHintText: document.getElementById("autostart-hint-text") as HTMLSpanElement,
  btnOpenLoginItems: document.getElementById("btn-open-login-items") as HTMLButtonElement,
  btnDismissAutostartHint: document.getElementById("btn-dismiss-autostart-hint") as HTMLButtonElement,
  masterTitle: document.getElementById("master-title") as HTMLHeadingElement,
  masterTag: document.getElementById("master-tag") as HTMLSpanElement,
  masterValue: document.getElementById("master-value") as HTMLSpanElement,
  masterSlider: document.getElementById("master-slider") as HTMLInputElement,
  monitorsList: document.getElementById("monitors-list") as HTMLDivElement,
  btnCalibrate: document.getElementById("btn-calibrate") as HTMLButtonElement,
  btnRefresh: document.getElementById("btn-refresh") as HTMLButtonElement,
  calibrateMsg: document.getElementById("calibrate-msg") as HTMLSpanElement,
  macosTriggers: document.getElementById("macos-triggers") as HTMLDivElement,
  windowsTriggers: document.getElementById("windows-triggers") as HTMLDivElement,
  chkFollowBuiltin: document.getElementById("chk-follow-builtin") as HTMLInputElement,
  chkResyncWake: document.getElementById("chk-resync-wake") as HTMLInputElement,
  chkConsumerKeys: document.getElementById("chk-consumer-keys") as HTMLInputElement,
  lblConsumerKeys: document.getElementById("lbl-consumer-keys") as HTMLSpanElement,
  lblLastHid: document.getElementById("lbl-last-hid") as HTMLSpanElement,
  btnBindHidUp: document.getElementById("btn-bind-hid-up") as HTMLButtonElement,
  btnBindHidDown: document.getElementById("btn-bind-hid-down") as HTMLButtonElement,
  chkListenPower: document.getElementById("chk-listen-power") as HTMLInputElement,
  chkWritePower: document.getElementById("chk-write-power") as HTMLInputElement,
  chkCustomHotkeys: document.getElementById("chk-custom-hotkeys") as HTMLInputElement,
  txtHotkeyUp: document.getElementById("txt-hotkey-up") as HTMLInputElement,
  txtHotkeyDown: document.getElementById("txt-hotkey-down") as HTMLInputElement,
  lblHotkeyStatus: document.getElementById("lbl-hotkey-status") as HTMLDivElement,
  chkShowOsd: document.getElementById("chk-show-osd") as HTMLInputElement,
  chkShowTrayIcon: document.getElementById("chk-show-tray-icon") as HTMLInputElement,
  lblShowTrayIcon: document.getElementById("lbl-show-tray-icon") as HTMLSpanElement,
  chkAutostart: document.getElementById("chk-autostart") as HTMLInputElement,
  lblAutostart: document.getElementById("lbl-autostart") as HTMLSpanElement,
  btnInlineLoginSettings: document.getElementById("btn-inline-login-settings") as HTMLButtonElement,
  trayHiddenHint: document.getElementById("tray-hidden-hint") as HTMLDivElement,
  btnOpenConfig: document.getElementById("btn-open-config") as HTMLButtonElement,
  btnHideTray: document.getElementById("btn-hide-tray") as HTMLButtonElement,
};

let currentState: UiStatePayload | null = null;
let isDraggingSlider = false;
let draggingMonitorKey: string | null = null;
let renderedMonitorSignature = "";
let feedbackTimer: number | null = null;
let showAutostartCheckHint = false;

function mapBrightness(master: number, min: number, max: number): number {
  const m = Math.max(0, Math.min(100, master));
  const lo = Math.max(0, Math.min(100, min));
  const hi = Math.max(0, Math.min(100, max));
  return Math.max(0, Math.min(100, Math.round(lo + (m / 100) * (hi - lo))));
}

function updateSliderVisual(val: number): void {
  const clamped = Math.max(0, Math.min(100, val));
  el.masterSlider.value = String(clamped);
  el.masterSlider.style.setProperty("--pct", `${clamped}%`);
  el.masterValue.textContent = `${clamped}%`;
}

function showInlineFeedback(text: string, isOk: boolean): void {
  el.calibrateMsg.textContent = text;
  el.calibrateMsg.classList.toggle("ok", isOk);
  if (feedbackTimer !== null) {
    window.clearTimeout(feedbackTimer);
  }
  if (text) {
    feedbackTimer = window.setTimeout(() => {
      el.calibrateMsg.textContent = "";
    }, 3200);
  }
}

function formatAcceleratorDisplay(acc: string, isMac: boolean): string {
  if (!acc.trim()) return "未设置";
  return acc
    .split("+")
    .map((part) => {
      const p = part.trim();
      if (p === "CommandOrControl") return isMac ? "Cmd" : "Ctrl";
      if (p === "Super" || p === "Meta") return isMac ? "Cmd" : "Win";
      if (p === "Alt") return isMac ? "Option" : "Alt";
      if (p === "Control") return "Ctrl";
      if (p === "Up") return "↑";
      if (p === "Down") return "↓";
      if (p === "Left") return "←";
      if (p === "Right") return "→";
      return p;
    })
    .join(" + ");
}

function keyEventToAccelerator(e: KeyboardEvent): string | null {
  const ignoreCodes = new Set([
    "ControlLeft",
    "ControlRight",
    "ShiftLeft",
    "ShiftRight",
    "AltLeft",
    "AltRight",
    "MetaLeft",
    "MetaRight",
  ]);
  if (ignoreCodes.has(e.code)) return null;

  let keyName: string | null = null;
  if (e.code.startsWith("Key") && e.code.length === 4) {
    keyName = e.code.slice(3);
  } else if (e.code.startsWith("Digit") && e.code.length === 6) {
    keyName = e.code;
  } else if (/^F([1-9]|1[0-2])$/.test(e.code)) {
    keyName = e.code;
  } else {
    const codeMap: Record<string, string> = {
      ArrowUp: "Up",
      ArrowDown: "Down",
      ArrowLeft: "Left",
      ArrowRight: "Right",
      Space: "Space",
      Equal: "Equal",
      Minus: "Minus",
      BracketLeft: "BracketLeft",
      BracketRight: "BracketRight",
    };
    keyName = codeMap[e.code] ?? null;
  }
  if (!keyName) return null;

  const mods: string[] = [];
  if (e.metaKey) mods.push("Super");
  if (e.ctrlKey) mods.push("Control");
  if (e.altKey) mods.push("Alt");
  if (e.shiftKey) mods.push("Shift");

  const isFunctionKey = /^F([1-9]|1[0-2])$/.test(keyName);
  if (mods.length === 0 && !isFunctionKey) return null;

  return [...mods, keyName].join("+");
}

function findOrDefaultMapping(cfg: AppConfig, mon: MonitorInfoItem): MonitorMapping {
  const existing = cfg.Monitors.find(
    (m) => m.DeviceKey.toUpperCase() === mon.deviceKey.toUpperCase()
  );
  if (existing) return existing;
  return {
    DeviceKey: mon.deviceKey,
    FriendlyName: mon.friendlyName,
    Enabled: true,
    MinBrightness: 0,
    MaxBrightness: 100,
  };
}

function updateMonitorSliderVisual(
  slider: HTMLInputElement,
  pctEl: HTMLElement,
  val: number,
  enabled: boolean
): void {
  const clamped = Math.max(0, Math.min(100, val));
  slider.value = String(clamped);
  slider.style.setProperty("--pct", `${clamped}%`);
  pctEl.textContent = enabled ? `${clamped}%` : "--";
  pctEl.classList.toggle("muted", !enabled);
}

function createMonitorSliderRow(mon: MonitorInfoItem): HTMLDivElement {
  const canAdjust = mon.isBuiltin || mon.isDdcSupported;

  const sliderRow = document.createElement("div");
  sliderRow.className = "monitor-slider-row";

  const sunIcon = document.createElement("span");
  sunIcon.className = canAdjust ? "monitor-sun-icon" : "monitor-sun-icon disabled";
  sunIcon.textContent = "☀";

  const slider = document.createElement("input");
  slider.type = "range";
  slider.className = "modern-slider monitor-slider";
  slider.min = "0";
  slider.max = "100";
  slider.disabled = !canAdjust;
  slider.setAttribute("data-slider-key", mon.deviceKey);

  const pctEl = document.createElement("span");
  pctEl.className = "monitor-pct";
  pctEl.setAttribute("data-pct-key", mon.deviceKey);

  updateMonitorSliderVisual(slider, pctEl, mon.currentPercent, canAdjust);

  const emitSingleBrightness = (val: number) => {
    const clamped = Math.max(0, Math.min(100, val));
    updateMonitorSliderVisual(slider, pctEl, clamped, canAdjust);
    if (currentState) {
      const target = currentState.monitors.find((m) => m.deviceKey === mon.deviceKey);
      if (target) target.currentPercent = clamped;
      if (mon.isBuiltin) {
        currentState.config.MasterBrightness = clamped;
        updateSliderVisual(clamped);
        updatePreviewsOnly(currentState);
      }
    }
    void invoke("set_monitor_brightness", { deviceKey: mon.deviceKey, value: clamped });
  };

  slider.addEventListener("pointerdown", () => {
    draggingMonitorKey = mon.deviceKey;
  });

  slider.addEventListener("input", () => {
    emitSingleBrightness(Number(slider.value));
  });

  slider.addEventListener(
    "wheel",
    (e) => {
      if (!canAdjust) return;
      e.preventDefault();
      const cur = Number(slider.value);
      const next = cur + (e.deltaY < 0 ? DEFAULT_STEP_PERCENT : -DEFAULT_STEP_PERCENT);
      emitSingleBrightness(next);
    },
    { passive: false }
  );

  sliderRow.append(sunIcon, slider, pctEl);
  return sliderRow;
}

function patchMonitorRows(state: UiStatePayload): void {
  const { monitors, config } = state;
  for (const mon of monitors) {
    const slider = el.monitorsList.querySelector(
      `[data-slider-key="${CSS.escape(mon.deviceKey)}"]`
    ) as HTMLInputElement | null;
    const pctEl = el.monitorsList.querySelector(
      `[data-pct-key="${CSS.escape(mon.deviceKey)}"]`
    ) as HTMLElement | null;

    if (slider && pctEl && draggingMonitorKey !== mon.deviceKey) {
      updateMonitorSliderVisual(
        slider,
        pctEl,
        mon.currentPercent,
        mon.isBuiltin || mon.isDdcSupported
      );
    }

    if (mon.isBuiltin) continue;

    const mapping = findOrDefaultMapping(config, mon);
    const preview = el.monitorsList.querySelector(
      `[data-preview-key="${CSS.escape(mon.deviceKey)}"]`
    ) as HTMLElement | null;
    if (preview) {
      applyPreviewText(preview, mon, mapping, config.MasterBrightness);
    }

    const chk = el.monitorsList.querySelector(
      `[data-enable-key="${CSS.escape(mon.deviceKey)}"]`
    ) as HTMLInputElement | null;
    if (chk) {
      chk.checked = mapping.Enabled;
      chk.disabled = !mon.isDdcSupported;
    }

    const numMin = el.monitorsList.querySelector(
      `[data-monitor-key="${CSS.escape(mon.deviceKey)}"][data-bound-type="min"]`
    ) as HTMLInputElement | null;
    if (numMin && document.activeElement !== numMin) {
      numMin.value = String(mapping.MinBrightness);
    }

    const numMax = el.monitorsList.querySelector(
      `[data-monitor-key="${CSS.escape(mon.deviceKey)}"][data-bound-type="max"]`
    ) as HTMLInputElement | null;
    if (numMax && document.activeElement !== numMax) {
      numMax.value = String(mapping.MaxBrightness);
    }
  }
}

function renderMonitors(state: UiStatePayload): void {
  const { monitors, config } = state;
  const externalDdcCount = monitors.filter((m) => !m.isBuiltin && m.isDdcSupported).length;

  if (state.capabilities.hasBuiltinDisplay) {
    el.headerBadge.textContent = config.FollowBuiltinBrightness
      ? `跟随内置屏 · ${externalDdcCount} 台外接屏`
      : `独立调节 · ${externalDdcCount} 台外接屏`;
  } else {
    el.headerBadge.textContent = `已就绪 · ${externalDdcCount} 台显示器`;
  }

  const signature = monitors
    .map((m) => `${m.deviceKey}:${m.isBuiltin ? 1 : 0}:${m.isPrimary ? 1 : 0}:${m.isDdcSupported ? 1 : 0}:${m.friendlyName}`)
    .join("|");

  // 显示器列表结构未变化时原地增量更新，避免拖拽滑块或输入数值时重建 DOM 丢焦点
  if (signature === renderedMonitorSignature && el.monitorsList.children.length > 0) {
    patchMonitorRows(state);
    return;
  }
  renderedMonitorSignature = signature;

  el.monitorsList.innerHTML = "";
  if (monitors.length === 0) {
    const empty = document.createElement("div");
    empty.className = "empty-monitors";
    empty.textContent = "未检测到可用的显示器。";
    el.monitorsList.appendChild(empty);
    return;
  }

  for (const mon of monitors) {
    const row = document.createElement("div");
    row.className = mon.isBuiltin ? "monitor-row builtin-row" : "monitor-row";

    const top = document.createElement("div");
    top.className = "monitor-top";

    const left = document.createElement("div");
    left.className = "monitor-left";

    const meta = document.createElement("div");
    meta.className = "monitor-meta";

    if (mon.isBuiltin) {
      const nameEl = document.createElement("span");
      nameEl.className = "monitor-name";
      nameEl.title = mon.friendlyName;
      nameEl.textContent = mon.friendlyName;
      left.appendChild(nameEl);

      const tag = document.createElement("span");
      tag.className = "badge-mini";
      tag.textContent = "内置屏";
      left.appendChild(tag);

      const preview = document.createElement("div");
      preview.className = "monitor-preview muted";
      preview.textContent = "实时基准源 · 独立调节";
      meta.appendChild(preview);

      top.append(left, meta);
      row.append(top, createMonitorSliderRow(mon));
      el.monitorsList.appendChild(row);
      continue;
    }

    const mapping = findOrDefaultMapping(config, mon);

    const chkWrap = document.createElement("label");
    chkWrap.className = "check-row";
    chkWrap.style.minWidth = "0";

    const chk = document.createElement("input");
    chk.type = "checkbox";
    chk.checked = mapping.Enabled;
    chk.disabled = !mon.isDdcSupported;
    chk.setAttribute("data-enable-key", mon.deviceKey);

    const nameEl = document.createElement("span");
    nameEl.className = "monitor-name";
    nameEl.title = mon.friendlyName;
    nameEl.textContent = mon.friendlyName;

    chkWrap.appendChild(chk);
    chkWrap.appendChild(nameEl);
    left.appendChild(chkWrap);

    if (mon.isPrimary) {
      const tag = document.createElement("span");
      tag.className = "badge-mini";
      tag.textContent = "主屏";
      left.appendChild(tag);
    }

    const bounds = document.createElement("div");
    bounds.className = "monitor-bounds";

    const lblMin = document.createElement("span");
    lblMin.textContent = "最低%";
    const numMin = document.createElement("input");
    numMin.type = "number";
    numMin.className = "num-input";
    numMin.min = "0";
    numMin.max = "100";
    numMin.value = String(mapping.MinBrightness);
    numMin.disabled = !mon.isDdcSupported;
    numMin.setAttribute("data-monitor-key", mon.deviceKey);
    numMin.setAttribute("data-bound-type", "min");

    const lblMax = document.createElement("span");
    lblMax.textContent = "最高%";
    const numMax = document.createElement("input");
    numMax.type = "number";
    numMax.className = "num-input";
    numMax.min = "0";
    numMax.max = "100";
    numMax.value = String(mapping.MaxBrightness);
    numMax.disabled = !mon.isDdcSupported;
    numMax.setAttribute("data-monitor-key", mon.deviceKey);
    numMax.setAttribute("data-bound-type", "max");

    bounds.append(lblMin, numMin, lblMax, numMax);

    const preview = document.createElement("div");
    preview.setAttribute("data-preview-key", mon.deviceKey);
    applyPreviewText(preview, mon, mapping, config.MasterBrightness);

    const commitMapping = () => {
      const minVal = Math.max(0, Math.min(100, Number(numMin.value) || 0));
      const maxVal = Math.max(0, Math.min(100, Number(numMax.value) || 0));
      numMin.value = String(minVal);
      numMax.value = String(maxVal);
      mapping.Enabled = chk.checked;
      mapping.MinBrightness = minVal;
      mapping.MaxBrightness = maxVal;
      applyPreviewText(preview, mon, mapping, config.MasterBrightness);
      void invoke("update_monitor_mapping", {
        deviceKey: mon.deviceKey,
        friendlyName: mon.friendlyName,
        enabled: chk.checked,
        minBrightness: minVal,
        maxBrightness: maxVal,
      });
    };

    chk.addEventListener("change", commitMapping);
    numMin.addEventListener("change", commitMapping);
    numMax.addEventListener("change", commitMapping);

    meta.append(bounds, preview);
    top.append(left, meta);
    row.append(top, createMonitorSliderRow(mon));
    el.monitorsList.appendChild(row);
  }
}

function applyPreviewText(
  node: HTMLElement,
  mon: MonitorInfoItem,
  mapping: MonitorMapping,
  master: number
): void {
  if (!mon.isDdcSupported) {
    node.className = "monitor-preview unsupported";
    node.textContent = "不支持 DDC/CI";
    return;
  }
  if (!mapping.Enabled) {
    node.className = "monitor-preview muted";
    node.textContent = "已暂停同步";
    return;
  }
  node.className = "monitor-preview";
  const mapped = mapBrightness(master, mapping.MinBrightness, mapping.MaxBrightness);
  node.textContent = `映射 ${mapped}%`;
}

function updatePreviewsOnly(state: UiStatePayload): void {
  const { monitors, config } = state;
  for (const mon of monitors) {
    if (mon.isBuiltin) {
      if (draggingMonitorKey !== mon.deviceKey) {
        const slider = el.monitorsList.querySelector(
          `[data-slider-key="${CSS.escape(mon.deviceKey)}"]`
        ) as HTMLInputElement | null;
        const pctEl = el.monitorsList.querySelector(
          `[data-pct-key="${CSS.escape(mon.deviceKey)}"]`
        ) as HTMLElement | null;
        if (slider && pctEl) {
          updateMonitorSliderVisual(slider, pctEl, config.MasterBrightness, true);
        }
      }
      continue;
    }

    const mapping = findOrDefaultMapping(config, mon);
    const node = el.monitorsList.querySelector(
      `[data-preview-key="${CSS.escape(mon.deviceKey)}"]`
    ) as HTMLElement | null;
    if (node) {
      applyPreviewText(node, mon, mapping, config.MasterBrightness);
    }

    if (mon.isDdcSupported && mapping.Enabled && draggingMonitorKey !== mon.deviceKey) {
      const slider = el.monitorsList.querySelector(
        `[data-slider-key="${CSS.escape(mon.deviceKey)}"]`
      ) as HTMLInputElement | null;
      const pctEl = el.monitorsList.querySelector(
        `[data-pct-key="${CSS.escape(mon.deviceKey)}"]`
      ) as HTMLElement | null;
      if (slider && pctEl) {
        const mapped = mapBrightness(
          config.MasterBrightness,
          mapping.MinBrightness,
          mapping.MaxBrightness
        );
        updateMonitorSliderVisual(slider, pctEl, mapped, true);
      }
    }
  }
}

function renderState(state: UiStatePayload): void {
  currentState = state;
  const { config, capabilities } = state;
  const isMac = capabilities.platform === "macos";

  // 平台专属区域切换
  el.macosTriggers.classList.toggle("hidden", !isMac);
  el.windowsTriggers.classList.toggle("hidden", isMac);
  el.lblShowTrayIcon.textContent = isMac ? "显示菜单栏图标" : "显示系统托盘图标";
  el.btnHideTray.textContent = config.ShowTrayIcon
    ? isMac
      ? "隐藏到菜单栏"
      : "最小化到托盘"
    : "隐藏到后台";
  el.lblAutostart.textContent = isMac
    ? "开机自动启动（后台静默运行）"
    : "开机自动启动（后台静默运行）";

  // 开机自启首次引导与开启后的系统登录项检查提示
  if (!state.autostartEnabled) {
    showAutostartCheckHint = false;
  }
  const showGuideBanner =
    !showAutostartCheckHint && !state.autostartEnabled && !config.AutostartGuideDismissed;
  el.autostartGuideBanner.classList.toggle("hidden", !showGuideBanner);

  el.autostartHintBanner.classList.toggle("hidden", !showAutostartCheckHint);
  if (showAutostartCheckHint) {
    el.autostartHintText.textContent = isMac
      ? "已开启开机自启，可在「系统设置 → 通用 → 登录项与扩展」的「登录时打开」中管理 BrightnessSync。"
      : "已开启开机自启。可在「设置 → 应用 → 启动」或任务管理器的「启动应用」中查看启动状态。";
    el.btnOpenLoginItems.textContent = isMac ? "打开登录项设置" : "打开启动设置";
  }

  el.btnInlineLoginSettings.classList.toggle("hidden", !state.autostartEnabled);
  el.btnInlineLoginSettings.textContent = isMac ? "登录项设置" : "启动项设置";

  // 主亮度卡片文案
  if (capabilities.hasBuiltinDisplay) {
    el.masterTitle.textContent = "内置屏主亮度";
    el.masterTag.classList.remove("hidden");
  } else {
    el.masterTitle.textContent = "系统主亮度";
    el.masterTag.classList.add("hidden");
  }

  if (!isDraggingSlider) {
    updateSliderVisual(config.MasterBrightness);
  }

  // macOS 设置
  el.chkFollowBuiltin.checked = config.FollowBuiltinBrightness;
  el.chkResyncWake.checked = config.ResyncOnWake;

  // Windows 设置
  const upHex = config.ConsumerUpUsage.toString(16).toUpperCase().padStart(4, "0");
  const downHex = config.ConsumerDownUsage.toString(16).toUpperCase().padStart(4, "0");
  el.lblConsumerKeys.textContent = `监听键盘硬件亮度键 (HID Consumer 0x${upHex} / 0x${downHex})`;
  el.chkConsumerKeys.checked = config.EnableConsumerKeys;
  el.chkListenPower.checked = config.ListenPowerBrightness;
  el.chkWritePower.checked = config.WritePowerBrightness;

  if (state.lastHidUsage !== null) {
    const uHex = state.lastHidUsage.toString(16).toUpperCase().padStart(4, "0");
    const pHex = (state.lastHidUsagePage ?? 0x0c).toString(16).toUpperCase().padStart(2, "0");
    el.lblLastHid.textContent = `HID 探测: 捕获 0x${uHex} (Page 0x${pHex})`;
    el.btnBindHidUp.disabled = false;
    el.btnBindHidDown.disabled = false;
  }

  // 全局快捷键与通用设置
  el.chkCustomHotkeys.checked = config.EnableCustomHotkeys;
  el.txtHotkeyUp.value = formatAcceleratorDisplay(config.HotkeyUp, isMac);
  el.txtHotkeyDown.value = formatAcceleratorDisplay(config.HotkeyDown, isMac);
  el.txtHotkeyUp.disabled = !config.EnableCustomHotkeys;
  el.txtHotkeyDown.disabled = !config.EnableCustomHotkeys;

  if (!config.EnableCustomHotkeys) {
    el.lblHotkeyStatus.textContent = "全局快捷键已禁用（勾选上方复选框可启用）";
    el.lblHotkeyStatus.className = "hotkey-status";
  } else if (state.hotkeyUpRegistered && state.hotkeyDownRegistered) {
    el.lblHotkeyStatus.textContent = "快捷键已生效（点击输入框并按下新组合键可修改）";
    el.lblHotkeyStatus.className = "hotkey-status ok";
  } else {
    el.lblHotkeyStatus.textContent = "部分快捷键可能被系统或其它应用占用，请点击输入框更换组合键";
    el.lblHotkeyStatus.className = "hotkey-status warn";
  }

  el.chkShowOsd.checked = config.ShowOsd;
  el.chkShowTrayIcon.checked = config.ShowTrayIcon;
  el.trayHiddenHint.classList.toggle("hidden", config.ShowTrayIcon);
  el.chkAutostart.checked = state.autostartEnabled;

  renderMonitors(state);
}

async function savePreferences(): Promise<void> {
  if (!currentState) return;
  const next: AppConfig = {
    ...currentState.config,
    FollowBuiltinBrightness: el.chkFollowBuiltin.checked,
    ResyncOnWake: el.chkResyncWake.checked,
    EnableConsumerKeys: el.chkConsumerKeys.checked,
    ListenPowerBrightness: el.chkListenPower.checked,
    WritePowerBrightness: el.chkWritePower.checked,
    EnableCustomHotkeys: el.chkCustomHotkeys.checked,
    ShowOsd: el.chkShowOsd.checked,
    ShowTrayIcon: el.chkShowTrayIcon.checked,
  };
  const updated = await invoke<UiStatePayload>("update_preferences", { config: next });
  renderState(updated);
}

function attachHotkeyCapture(input: HTMLInputElement, isUp: boolean): void {
  input.addEventListener("keydown", (e) => {
    e.preventDefault();
    e.stopPropagation();
    const acc = keyEventToAccelerator(e);
    if (!acc || !currentState) return;
    if (isUp) {
      currentState.config.HotkeyUp = acc;
    } else {
      currentState.config.HotkeyDown = acc;
    }
    void savePreferences();
  });
}

function wireEvents(): void {
  el.masterSlider.addEventListener("pointerdown", () => {
    isDraggingSlider = true;
  });
  window.addEventListener("pointerup", () => {
    isDraggingSlider = false;
    draggingMonitorKey = null;
  });
  window.addEventListener("pointercancel", () => {
    isDraggingSlider = false;
    draggingMonitorKey = null;
  });

  el.masterSlider.addEventListener("input", () => {
    const val = Number(el.masterSlider.value);
    updateSliderVisual(val);
    if (currentState) {
      currentState.config.MasterBrightness = val;
      updatePreviewsOnly(currentState);
    }
    void invoke("set_master_brightness", { value: val, showOsd: false });
  });

  el.masterSlider.addEventListener(
    "wheel",
    (e) => {
      e.preventDefault();
      const cur = Number(el.masterSlider.value);
      const next = Math.max(
        0,
        Math.min(100, cur + (e.deltaY < 0 ? DEFAULT_STEP_PERCENT : -DEFAULT_STEP_PERCENT))
      );
      updateSliderVisual(next);
      if (currentState) {
        currentState.config.MasterBrightness = next;
        updatePreviewsOnly(currentState);
      }
      void invoke("set_master_brightness", { value: next, showOsd: false });
    },
    { passive: false }
  );

  el.btnCalibrate.addEventListener("click", async () => {
    try {
      const updated = await invoke<UiStatePayload>("calibrate_monitors");
      renderState(updated);
      showInlineFeedback("已按当前亮度校准区间", true);
    } catch (err) {
      showInlineFeedback(String(err), false);
    }
  });

  el.btnRefresh.addEventListener("click", async () => {
    const updated = await invoke<UiStatePayload>("refresh_monitors");
    renderState(updated);
  });

  for (const chk of [
    el.chkFollowBuiltin,
    el.chkResyncWake,
    el.chkConsumerKeys,
    el.chkListenPower,
    el.chkWritePower,
    el.chkCustomHotkeys,
    el.chkShowOsd,
    el.chkShowTrayIcon,
  ]) {
    chk.addEventListener("change", () => {
      void savePreferences();
    });
  }

  const toggleAutostart = async (targetEnabled: boolean) => {
    try {
      const actual = await invoke<boolean>("set_autostart", {
        enabled: targetEnabled,
      });
      el.chkAutostart.checked = actual;
      showAutostartCheckHint = actual;
      if (currentState) {
        currentState.autostartEnabled = actual;
        if (actual) {
          currentState.config.AutostartGuideDismissed = true;
        }
        renderState(currentState);
      }
    } catch (err) {
      el.chkAutostart.checked = !targetEnabled;
      showInlineFeedback(`自启动设置失败: ${String(err)}`, false);
    }
  };

  el.chkAutostart.addEventListener("change", () => {
    void toggleAutostart(el.chkAutostart.checked);
  });

  el.btnEnableAutostartGuide.addEventListener("click", () => {
    void toggleAutostart(true);
  });

  el.btnDismissAutostartGuide.addEventListener("click", async () => {
    const updated = await invoke<UiStatePayload>("dismiss_autostart_guide");
    renderState(updated);
  });

  el.btnDismissAutostartHint.addEventListener("click", () => {
    showAutostartCheckHint = false;
    if (currentState) {
      renderState(currentState);
    }
  });

  el.btnOpenLoginItems.addEventListener("click", () => {
    void invoke("open_login_items_settings");
  });

  el.btnInlineLoginSettings.addEventListener("click", () => {
    void invoke("open_login_items_settings");
  });

  el.btnBindHidUp.addEventListener("click", async () => {
    const updated = await invoke<UiStatePayload>("bind_hid_usage", { bindUp: true });
    renderState(updated);
  });

  el.btnBindHidDown.addEventListener("click", async () => {
    const updated = await invoke<UiStatePayload>("bind_hid_usage", { bindUp: false });
    renderState(updated);
  });

  el.btnOpenConfig.addEventListener("click", () => {
    void invoke("open_config_dir");
  });

  el.btnHideTray.addEventListener("click", () => {
    void invoke("hide_main_window");
  });

  attachHotkeyCapture(el.txtHotkeyUp, true);
  attachHotkeyCapture(el.txtHotkeyDown, false);
}

async function init(): Promise<void> {
  wireEvents();
  const initial = await invoke<UiStatePayload>("get_state");
  renderState(initial);

  await listen<UiStatePayload>("state-updated", (event) => {
    renderState(event.payload);
  });
}

void init();
