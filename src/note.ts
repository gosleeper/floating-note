import { invoke } from "@tauri-apps/api/core";
import { Menu, MenuItem } from "@tauri-apps/api/menu";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { element, isMac, loadState, paintText, shortcutLabel, type AgentStatus, type Appearance } from "./shared";

interface NoteSize {
  width: number;
  height: number;
}

// Preserve the layout of the final blank line without changing the draft.
function withFinalLine(text: string) {
  return !text || text.endsWith("\n") ? `${text}\u200b` : text;
}

export async function startNote(root: HTMLElement) {
  const win = getCurrentWindow();
  const state = await loadState();
  let config = state.config;
  let saved = state.text.replace(/\r\n?/g, "\n");
  let editing = false;
  let composing = false;
  let opening: Promise<void> | undefined;
  let saving: Promise<void> | undefined;
  let saveFailed = false;
  let statuses: AgentStatus[] = state.statuses ?? [];
  let runningTimer: number | undefined;
  let hudInitialized = false;
  const prevStates = new Map<string, AgentStatus["state"]>();
  root.innerHTML = `
    <div id="surface">
      <div id="hud" aria-label="Agent 状态栏" hidden></div>
      <div id="note" class="note-text" tabindex="0" aria-label="便签正文"></div>
      <textarea id="editor" aria-label="编辑便签" spellcheck="false" hidden></textarea>
      <div id="measure" aria-hidden="true"></div>
      <div id="notices" hidden>
        <button id="migration-warning" class="warning" title="关闭迁移提示" aria-live="polite" hidden></button>
        <button id="history-warning" class="warning" title="关闭历史提示" aria-live="polite" hidden></button>
        <button id="shortcut-warning" class="warning" title="关闭快捷键提示" aria-live="polite" hidden></button>
        <button id="action-warning" class="warning" title="关闭操作提示" aria-live="polite" hidden></button>
      </div>
    </div>`;
  const surface = element("surface");
  const hud = element("hud");
  const display = element("note");
  const editor = element<HTMLTextAreaElement>("editor");
  const measure = element("measure");
  const notices = element("notices");
  const warnings = Array.from(notices.querySelectorAll<HTMLButtonElement>(".warning"));
  function message(id: string, text: string) {
    const warning = element(`${id}-warning`);
    warning.textContent = text;
    warning.hidden = !text;
    notices.hidden = warnings.every(button => button.hidden);
    scheduleFit();
  }
  for (const warning of warnings) {
    warning.onclick = () => message(warning.id.replace(/-warning$/, ""), "");
  }
  const report = (error: unknown) => message("action", String(error));

  let viewport: NoteSize = {
    width: Math.min(config.width, screen.availWidth || config.width),
    height: Math.max(1, Math.floor(screen.availHeight * 0.8)),
  };
  let lastRequest: NoteSize | undefined;
  let frame = 0;
  let monitorTimer = 0;
  let resizing: Promise<void> | undefined;
  let fitPending = false;
  let refreshMonitor = false;
  function formatElapsed(updatedAt: number) {
    const secs = Math.max(0, Math.floor(Date.now() / 1000) - updatedAt);
    if (secs < 60) return `${secs}s`;
    const mins = Math.floor(secs / 60);
    if (mins < 60) return `${mins}m`;
    return `${Math.floor(mins / 60)}h`;
  }
  function syncRunningClock() {
    const hasRunning = !hud.hidden && statuses.some(item => item.state === "running");
    if (hasRunning && runningTimer === undefined) {
      runningTimer = window.setInterval(() => {
        for (const el of hud.querySelectorAll<HTMLElement>("[data-running-since]")) {
          const ts = Number(el.dataset.runningSince);
          if (Number.isFinite(ts)) el.textContent = formatElapsed(ts);
        }
      }, 1000);
    } else if (!hasRunning && runningTimer !== undefined) {
      clearInterval(runningTimer);
      runningTimer = undefined;
    }
  }
  function renderHud(next: AgentStatus[]) {
    const pulsingIds = new Set<string>();
    if (hudInitialized && state.statusHud.pulseOnChange) {
      for (const item of next) {
        const prev = prevStates.get(item.id);
        if (
          prev !== item.state &&
          (item.state === "waiting" || item.state === "done" || item.state === "error")
        ) {
          pulsingIds.add(item.id);
        }
      }
    }
    prevStates.clear();
    for (const item of next) prevStates.set(item.id, item.state);
    hudInitialized = true;

    statuses = next;
    hud.innerHTML = "";
    if (!state.statusHud.enabled || statuses.length === 0) {
      hud.hidden = true;
      syncRunningClock();
      scheduleFit();
      return;
    }
    hud.hidden = false;
    const frag = document.createDocumentFragment();
    for (const item of statuses) {
      const row = document.createElement("div");
      const pulseClass = pulsingIds.has(item.id) ? " is-pulsing" : "";
      row.className = `hud-row hud-${item.state}${item.expired ? " is-expired" : ""}${pulseClass}`;
      row.title = `[${item.agent}] ${item.summary}`;

      const dot = document.createElement("span");
      dot.className = "hud-dot";
      dot.setAttribute("aria-hidden", "true");

      const agent = document.createElement("span");
      agent.className = "hud-agent";
      agent.textContent = item.agent;

      const summary = document.createElement("span");
      summary.className = "hud-summary";
      summary.textContent = item.summary;

      row.append(dot, agent, summary);

      if (item.state === "running") {
        const elapsed = document.createElement("span");
        elapsed.className = "hud-elapsed";
        elapsed.dataset.runningSince = String(item.updatedAt);
        elapsed.textContent = formatElapsed(item.updatedAt);
        row.append(elapsed);
      }

      const dismiss = document.createElement("button");
      dismiss.type = "button";
      dismiss.className = `hud-clear${item.state === "done" || item.state === "error" ? " is-primary" : ""}`;
      dismiss.title = "清除该状态";
      dismiss.setAttribute("aria-label", `清除 ${item.agent} 状态`);
      dismiss.textContent = "×";
      dismiss.onmousedown = event => {
        if (editing) event.preventDefault();
      };
      dismiss.onclick = event => {
        event.stopPropagation();
        void invoke<AgentStatus[]>("clear_status", { id: item.id })
          .then(renderHud)
          .catch(report);
      };
      row.append(dismiss);
      frag.append(row);
    }

    const finished = statuses.filter(item => item.state === "done" || item.state === "error");
    if (finished.length >= 2) {
      const foot = document.createElement("div");
      foot.className = "hud-foot";
      const clearAll = document.createElement("button");
      clearAll.type = "button";
      clearAll.className = "hud-clear-all";
      clearAll.textContent = `清除已完成 (${finished.length})`;
      clearAll.onmousedown = event => {
        if (editing) event.preventDefault();
      };
      clearAll.onclick = event => {
        event.stopPropagation();
        void invoke<AgentStatus[]>("clear_finished_statuses")
          .then(renderHud)
          .catch(report);
      };
      foot.append(clearAll);
      frag.append(foot);
    }

    hud.append(frag);
    syncRunningClock();
    scheduleFit();
  }
  function layout() {
    surface.style.width = `${viewport.width}px`;
    measure.classList.toggle("measure-edit", editing);
    measure.textContent = withFinalLine(editing ? editor.value : saved);
    const maxHudPx = Math.max(88, Math.floor((screen.availHeight || 800) * 0.28));
    hud.style.maxHeight = `${maxHudPx}px`;
    const hudHeight = hud.hidden ? 0 : Math.min(hud.scrollHeight, maxHudPx) + 6;
    const statusHeight = notices.hidden ? 0 : notices.scrollHeight + 4;
    const height = Math.ceil(measure.getBoundingClientRect().height) + 20 + hudHeight + statusHeight;
    surface.style.height = `${Math.min(height, viewport.height)}px`;
    return height;
  }
  async function resizeToContent() {
    while (fitPending) {
      const refresh = refreshMonitor;
      fitPending = refreshMonitor = false;
      const request = { width: config.width, height: layout() };
      if (!refresh && lastRequest?.width === request.width && lastRequest.height === request.height) continue;
      const fitted = await invoke<NoteSize>("fit_note", { height: request.height });
      lastRequest = request;
      const wrapped = viewport.width !== fitted.width;
      viewport = fitted;
      surface.style.height = `${fitted.height}px`;
      if (wrapped && layout() !== request.height) fitPending = true;
    }
  }
  function fit(refresh = false) {
    fitPending = true;
    refreshMonitor ||= refresh;
    resizing ??= resizeToContent().finally(() => { resizing = undefined; });
    return resizing;
  }
  const reportFit = (error: unknown) => console.error("调整浮窗尺寸失败", error);
  function scheduleFit() {
    cancelAnimationFrame(frame);
    frame = requestAnimationFrame(() => { void fit().catch(reportFit); });
  }
  function monitorChanged() {
    clearTimeout(monitorTimer);
    monitorTimer = window.setTimeout(() => { void fit(true).catch(reportFit); }, 150);
  }
  function applyAppearance() {
    paintText(display, config);
    surface.style.fontSize = `${config.font_size}pt`;
    const [r, g, b] = config.color.slice(1).match(/../g)!.map(s => parseInt(s, 16));
    const isLightText = 0.299 * r + 0.587 * g + 0.114 * b > 140;
    const strokeColor = isLightText ? "#000" : "#fff";
    const hudPt = Math.max(10, Math.round(config.font_size * 0.72));
    hud.style.fontSize = `${hudPt}pt`;
    hud.style.opacity = String(config.opacity);
    hud.style.setProperty("--hud-stroke", config.outline ? `${Math.max(1.6, hudPt * 0.12).toFixed(2)}px ${strokeColor}` : "0px transparent");
    hud.style.setProperty("--hud-divider", isLightText ? "rgba(255, 255, 255, 0.18)" : "rgba(0, 0, 0, 0.18)");
    hud.style.setProperty("--hud-dot-ring", isLightText ? "rgba(0, 0, 0, 0.7)" : "rgba(255, 255, 255, 0.7)");
    hud.style.setProperty("--hud-running-color", isLightText ? "rgba(226, 232, 240, 0.86)" : "#334155");
    hud.style.setProperty("--hud-waiting-color", isLightText ? "#fbbf24" : "#b45309");
    hud.style.setProperty("--hud-done-color", isLightText ? "#4ade80" : "#15803d");
    hud.style.setProperty("--hud-error-color", isLightText ? "#f87171" : "#dc2626");
    hud.style.setProperty("--hud-muted-color", isLightText ? "rgba(226, 232, 240, 0.8)" : "#475569");
    hud.classList.toggle("no-outline", !config.outline);
  }
  function keepCaretVisible(index: number) {
    const range = document.createRange();
    range.setStart(measure.firstChild!, index);
    const caret = range.getBoundingClientRect();
    const top = caret.top - measure.getBoundingClientRect().top;
    const bottom = top + caret.height;
    if (top < editor.scrollTop) editor.scrollTop = top;
    else if (bottom > editor.scrollTop + editor.clientHeight) {
      editor.scrollTop = bottom - editor.clientHeight + 4;
    }
  }
  function showEditor(index = saved.length) {
    if (editing || saving) return;
    const scroll = display.scrollTop;
    editing = true;
    editor.value = saved;
    editor.hidden = false;
    display.hidden = true;
    layout();
    void fit().catch(reportFit);
    opening = (async () => {
      await win.setFocusable(true);
      if (saving) return;
      await win.setFocus();
      if (!saving) {
        editor.focus({ preventScroll: true });
        editor.setSelectionRange(index, index);
        editor.scrollTop = scroll;
        keepCaretVisible(index);
      }
    })().catch(async error => {
      editing = false;
      editor.hidden = true;
      display.hidden = false;
      await win.setFocusable(false).catch(report);
      report(error);
    }).finally(() => { opening = undefined; });
  }
  async function finish() {
    if (saving) return saving;
    if (!editing) return;
    saving = (async () => {
      await opening;
      if (!editing) return;
      // Blurring commits an active IME composition before the value is read.
      await new Promise<void>(resolve => setTimeout(resolve, 0));
      if (document.activeElement === editor) editor.blur();
      await new Promise<void>(resolve => setTimeout(resolve, 0));
      const text = editor.value;
      editor.readOnly = true;
      if (text !== saved) {
        const warningText = await invoke<string | null>("save_note", { text });
        saved = text;
        message("history", warningText ? `正文已保存。记录变更失败。${warningText}` : "");
      }
      if (saveFailed) message("action", "");
      saveFailed = false;
      const scroll = editor.scrollTop;
      editing = composing = false;
      display.textContent = withFinalLine(saved);
      display.hidden = false;
      editor.hidden = true;
      void fit().catch(reportFit);
      display.scrollTop = scroll;
      await win.setFocusable(false).catch(report);
    })();
    try {
      await saving;
    } catch (error) {
      saveFailed = true;
      message("action", `保存失败。草稿仍在编辑框内。按 ${isMac ? "Cmd" : "Ctrl"}+Enter 重试。${String(error)}`);
      if (document.hasFocus()) editor.focus();
      throw error;
    } finally {
      editor.readOnly = false;
      saving = undefined;
    }
  }
  const finishFromUI = () => void finish().catch(() => {});
  editor.addEventListener("compositionstart", () => { composing = true; });
  editor.addEventListener("compositionend", () => { composing = false; });
  editor.addEventListener("input", scheduleFit);
  editor.addEventListener("keydown", event => {
    if (event.isComposing || composing || event.keyCode === 229) return;
    if (event.key === "Escape" || (event.key === "Enter" && (event.ctrlKey || (isMac && event.metaKey)))) {
      event.preventDefault();
      finishFromUI();
    }
  });
  editor.addEventListener("blur", finishFromUI);
  window.addEventListener("blur", finishFromUI);

  let press: { x: number; y: number } | undefined;
  surface.addEventListener("pointerdown", event => {
    const target = event.target;
    const isHudButton = target instanceof Element && hud.contains(target) && Boolean(target.closest("button"));
    if (target instanceof Node && (notices.contains(target) || isHudButton)) {
      if (editing) event.preventDefault();
      return;
    }
    if (editing || event.button !== 0) return;
    press = { x: event.screenX, y: event.screenY };
    surface.setPointerCapture(event.pointerId);
  });
  surface.addEventListener("pointermove", event => {
    if (!press || !(event.buttons & 1)) return;
    if (Math.hypot(event.screenX - press.x, event.screenY - press.y) < 4) return;
    press = undefined;
    if (surface.hasPointerCapture(event.pointerId)) surface.releasePointerCapture(event.pointerId);
    void win.startDragging().catch(report);
  });
  surface.addEventListener("pointerup", () => { press = undefined; });
  surface.addEventListener("pointercancel", () => { press = undefined; });
  surface.addEventListener("dblclick", event => {
    if (event.button !== 0 || editing || (event.target instanceof Node && (notices.contains(event.target) || hud.contains(event.target)))) return;
    const rect = display.getBoundingClientRect();
    const x = Math.max(rect.left + 1, Math.min(event.clientX, rect.right - 1));
    const y = Math.max(rect.top + 1, Math.min(event.clientY, rect.bottom - 1));
    const caret = document.caretPositionFromPoint?.(x, y);
    const range = document.caretRangeFromPoint?.(x, y);
    const offset = caret?.offsetNode === display.firstChild ? caret.offset
      : range?.startContainer === display.firstChild ? range.startOffset : saved.length;
    showEditor(Math.min(offset, saved.length));
  });
  display.addEventListener("keydown", event => {
    if (event.key === "Enter") { event.preventDefault(); showEditor(); }
  });
  const action = (run: () => Promise<unknown>) => () => { void run().catch(report); };
  const panel = (tab: string) => action(() => invoke("open_panel", { tab }));
  const hideLabel = (shortcut: string) => `隐藏便签（${shortcutLabel(shortcut)}）`;
  const hide = await MenuItem.new({
    id: "hide",
    text: state.shortcutOk ? hideLabel(state.shortcut) : "隐藏便签",
    action: action(() => invoke("toggle_note")),
  });
  const menu = await Menu.new({ items: [
    { id: "edit", text: "编辑内容", action: () => showEditor() },
    hide,
    { item: "Separator" },
    { id: "style", text: "文字样式…", action: panel("style") },
    { id: "hotkey", text: "快捷键设置…", action: panel("hotkey") },
    { id: "history", text: "查看变更记录…", action: panel("history") },
    { id: "data", text: "数据与迁移…", action: panel("data") },
    { id: "position", text: "重置位置", action: action(() => invoke("reset_position")) },
    { item: "Separator" },
    { id: "restart", text: "重启", action: action(() => invoke("restart_app")) },
    { id: "exit", text: "退出", action: action(() => invoke("exit_app")) }
  ] });
  surface.addEventListener("contextmenu", event => {
    if (editing) return;
    event.preventDefault();
    void menu.popup().catch(report);
  });
  await win.listen<AgentStatus[]>("statuses-changed", ({ payload }) => {
    renderHud(payload);
  });
  await win.listen<Partial<Appearance>>("config-changed", ({ payload }) => {
    config = { ...config, ...payload };
    applyAppearance();
    void fit().catch(reportFit);
  });
  await win.listen<string>("shortcut-changed", ({ payload }) => {
    message("shortcut", "");
    void hide.setText(hideLabel(payload)).catch(report);
  });
  await win.listen<string>("action-failed", ({ payload }) => {
    if (!saveFailed) report(payload);
  });
  await win.listen<string>("note-flush", async ({ payload: requestId }) => {
    let ok = true;
    try { await finish(); } catch { ok = false; }
    await invoke("flush_complete", { requestId, ok }).catch(report);
  });
  await win.onMoved(monitorChanged);
  await win.onScaleChanged(monitorChanged);
  display.textContent = withFinalLine(saved);
  applyAppearance();
  renderHud(statuses);
  if (state.warning) message("migration", state.warning);
  if (state.historyWarning) message("history", `变更记录暂不可用。${state.historyWarning}`);
  if (!state.shortcutOk) message("shortcut", `${shortcutLabel(state.shortcut)} 注册失败，请在快捷键设置中更换组合键。`);
  await fit();
  await invoke("note_ready");
}
