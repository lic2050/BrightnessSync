import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

interface OsdPayload {
  masterPercent: number;
  title: string;
  summaries: string[];
}

const card = document.getElementById("osd-card") as HTMLDivElement;
const titleEl = document.getElementById("osd-title") as HTMLSpanElement;
const pctEl = document.getElementById("osd-pct") as HTMLSpanElement;
const fillEl = document.getElementById("osd-fill") as HTMLDivElement;
const subEl = document.getElementById("osd-sub") as HTMLDivElement;

let targetPct = 80;
let displayPct = 80;
let initialized = false;
let animHandle: number | null = null;
let hideTimer: number | null = null;
let fadeOutTimer: number | null = null;

function stepAnimation(): void {
  const diff = targetPct - displayPct;
  if (Math.abs(diff) > 0.15) {
    displayPct += diff * 0.28;
    renderBar();
    animHandle = window.requestAnimationFrame(stepAnimation);
  } else {
    displayPct = targetPct;
    renderBar();
    animHandle = null;
  }
}

function renderBar(): void {
  const rounded = Math.max(0, Math.min(100, Math.round(displayPct)));
  pctEl.textContent = `${rounded}%`;
  fillEl.style.width = `${Math.max(0, Math.min(100, displayPct))}%`;
}

function showOsd(payload: OsdPayload): void {
  const clamped = Math.max(0, Math.min(100, payload.masterPercent));
  if (!initialized) {
    displayPct = clamped;
    initialized = true;
  }
  targetPct = clamped;

  titleEl.textContent = payload.title || "系统亮度";
  subEl.textContent =
    payload.summaries.length > 0
      ? payload.summaries.join("   ·   ")
      : "未检测到支持 DDC/CI 的外接显示器";

  if (hideTimer !== null) window.clearTimeout(hideTimer);
  if (fadeOutTimer !== null) window.clearTimeout(fadeOutTimer);

  card.classList.add("visible");
  renderBar();

  if (animHandle === null) {
    animHandle = window.requestAnimationFrame(stepAnimation);
  }

  hideTimer = window.setTimeout(() => {
    card.classList.remove("visible");
    fadeOutTimer = window.setTimeout(() => {
      void invoke("hide_osd_window");
    }, 240);
  }, 1500);
}

void listen<OsdPayload>("osd-update", (event) => {
  showOsd(event.payload);
});
