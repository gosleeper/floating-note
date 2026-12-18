import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  element,
  isMac,
  loadState,
  paintText,
  shortcutLabel,
  type Appearance,
  type AttachmentStats,
  type CleanupResult,
  type FieldMapping,
  type NoteState,
  type UpdateConfig,
  type UpdateInfo,
  type UpdateProgress,
  type VocabImportPreview,
  type VocabSnapshot,
  type WidgetsConfig,
} from "./shared";

interface ImportPreview {
  sourceDir: string;
  hasNotes: boolean;
  hasConfig: boolean;
  hasHistory: boolean;
  hasAttachments: boolean;
  hasExistingData: boolean;
}

function localTimestamp(epoch: number) {
  const date = new Date(epoch * 1000);
  return new Date(date.valueOf() - date.getTimezoneOffset() * 60000).toISOString().slice(0, 19);
}

function captureShortcut(event: KeyboardEvent) {
  const modifiers = [event.metaKey && "Super", event.ctrlKey && "Ctrl", event.altKey && "Alt", event.shiftKey && "Shift"].filter(Boolean);
  if (!modifiers.length || !/^(Key[A-Z]|Digit\d|F(?:[1-9]|1\d|2[0-4])|Space|Tab|Enter|Backspace|Insert|Delete|Home|End|PageUp|PageDown|Arrow(?:Left|Up|Right|Down)|Semicolon|Equal|Comma|Minus|Period|Slash|Backquote|BracketLeft|Backslash|BracketRight|Quote)$/.test(event.code)) return null;
  return [...modifiers, event.code].join("+");
}

export async function startPanel(root: HTMLElement) {
  const win = getCurrentWindow();
  const state = await loadState();
  root.innerHTML = `
    <header class="panel-head">
      <strong class="brand" lang="en">FloatNote</strong>
      <nav aria-label="便签设置">
        <button data-tab="style">文字样式</button><button data-tab="hotkey">快捷键</button><button data-tab="history">变更记录</button><button data-tab="vocab">词库/题库</button><button data-tab="data">数据与迁移</button><button data-tab="update" id="nav-update">更新</button>
      </nav>
    </header>
    <section id="style" class="panel" aria-labelledby="style-title">
      <h1 id="style-title">文字样式</h1>
      <div class="sample" aria-label="样式预览"><span id="sample-text" class="note-text"></span></div>
      <form id="style-form">
        <div class="style-grid">
          <label>字号（磅）<input id="font-size" type="number" min="10" max="64" step="1" required></label>
          <label>便签宽度（像素）<input id="width" type="number" min="240" max="1200" step="1" required></label>
          <label>文字颜色<input id="color" type="color"></label>
          <label>不透明度 <output id="opacity-value" for="opacity"></output><input id="opacity" type="range" min="20" max="100" step="1"></label>
        </div>
        <label class="check"><input id="outline" type="checkbox">文字描边</label>
        <footer><span id="style-status" role="status"></span><button type="submit" class="primary">应用样式</button></footer>
      </form>
    </section>
    <section id="hotkey" class="panel" aria-labelledby="hotkey-title" hidden>
      <h1 id="hotkey-title">显示或隐藏便签</h1>
      <p class="hint" id="capture-hint">点击输入框后按下组合键，至少包含 ${isMac ? "Ctrl、Option、Shift 或 Cmd" : "Ctrl、Alt、Shift 或 Win"} 之一。</p>
      <form id="hotkey-form">
        <label>全局快捷键<input id="capture" aria-describedby="capture-hint" readonly class="shortcut"></label>
        <footer><button type="button" id="reset-key">恢复默认</button><span id="key-status" role="status"></span><button type="submit" class="primary">应用快捷键</button></footer>
      </form>
    </section>
    <section id="history" class="panel" aria-labelledby="history-title" hidden>
      <h1 id="history-title">变更记录</h1>
      <p id="history-warning" class="panel-notice" role="status" hidden></p>
      <form id="range"><label>从<input type="datetime-local" id="start" step="1" required></label>
        <label>到<input type="datetime-local" id="end" step="1" required></label><button type="submit" class="primary">生成</button></form>
      <textarea id="history-output" readonly wrap="off" aria-label="所选时间段的增删记录"></textarea>
      <footer><span id="history-status" role="status"></span><button id="copy" disabled>复制记录</button></footer>
    </section>
    <section id="vocab" class="panel" aria-labelledby="vocab-title" hidden>
      <h1 id="vocab-title">第三区 · 词库与题库</h1>
      <p class="hint">独立运行于浮窗底部扩展区（widgets/vocab），绝不修改 notes.txt 或变更记录；重启后默认自动隐藏。</p>
      <form id="vocab-settings-form" class="vocab-box">
        <div class="style-grid">
          <label>每日新词上限 <input id="vocab-daily-limit" type="number" min="1" max="200" step="1" required></label>
        </div>
        <label class="check"><input id="vocab-enabled" type="checkbox">在浮窗显示第三区（雅思词库 / 题库，仅本次运行有效，重启后默认隐藏）</label>
        <label class="check"><input id="vocab-auto-running" type="checkbox">仅在有 Agent 运行时自动弹出（等待任务期间背词）</label>
        <label class="check"><input id="vocab-show-example" type="checkbox">翻面时显示例句</label>
        <label class="check"><input id="vocab-auto-audio" type="checkbox">切换新卡时自动朗读（有 Anki 音频则播放原声）</label>
        <footer><span id="vocab-settings-status" role="status"></span><button type="submit" class="primary">保存显示设置</button></footer>
      </form>
      <section class="import-section" aria-labelledby="vocab-import-title">
        <h2 id="vocab-import-title">导入 Anki 牌组或词表</h2>
        <p class="hint">支持离线导入 Anki <code>.apkg</code>（含新版 <code>anki21b</code> 与音频）以及 <code>.tsv</code> / <code>.csv</code> / <code>.txt</code>。</p>
        <div class="vocab-btn-row">
          <button type="button" id="pick-vocab-file">选择 .apkg / .tsv / .csv 文件…</button>
          <button type="button" id="import-sample-vocab">导入内置示例词库（12 词）</button>
        </div>
        <p class="hint" id="vocab-import-status" role="status"></p>
        <div id="vocab-import-preview" class="import-summary" hidden>
          <dl class="directory">
            <dt>已选文件</dt><dd><code id="vocab-source-path"></code></dd>
            <dt>检测结果</dt><dd id="vocab-detect-summary"></dd>
          </dl>
          <div class="vocab-mapping-grid">
            <label>词库名称 <input id="vocab-deck-name" type="text" required></label>
            <label>正面（单词） <select id="map-front"></select></label>
            <label>音标（可选） <select id="map-phonetic"></select></label>
            <label>背面（释义） <select id="map-back"></select></label>
            <label>例句（可选） <select id="map-example"></select></label>
          </div>
          <div id="vocab-sample-cards" class="vocab-preview-list"></div>
          <div class="vocab-btn-row">
            <button type="button" class="primary" id="confirm-vocab-import">确认导入并启用</button>
          </div>
        </div>
      </section>
      <section class="import-section" aria-labelledby="vocab-decks-title">
        <h2 id="vocab-decks-title">已导入词库</h2>
        <div id="vocab-deck-list" class="vocab-deck-list"></div>
      </section>
    </section>
    <section id="data" class="panel" aria-labelledby="data-title" hidden>
      <h1 id="data-title">数据与迁移</h1>
      <dl class="directory">
        <dt>当前数据目录</dt><dd><code id="data-dir"></code></dd>
      </dl>
      <p id="data-warning" class="panel-notice" role="status" hidden></p>
      <section class="import-section" aria-labelledby="import-title">
        <h2 id="import-title">导入旧版数据</h2>
        <p class="hint">选择旧版 FloatNote 的数据目录。应用会复制便签正文、设置和变更记录，在重启后启用导入的数据。</p>
        <button type="button" id="pick-import">选择旧版目录…</button>
        <section class="import-summary" id="import-preview" aria-label="导入预览" hidden>
          <dl class="directory">
            <dt>导入目录</dt><dd><code id="import-source"></code></dd>
            <dt>检测到的内容</dt><dd id="import-files"></dd>
          </dl>
          <div id="import-conflict" class="panel-notice" hidden>
            <p>当前目录已有数据。重启后将切换到导入的数据副本，原有目录仍可用于恢复。</p>
            <label class="check"><input id="confirm-import" type="checkbox">确认切换到导入的数据</label>
          </div>
          <button type="button" class="primary" id="import-data">导入</button>
        </section>
        <section class="import-summary" id="import-prepared" aria-label="导入结果" hidden>
          <p>数据已复制。重启 FloatNote 后即可使用。</p>
          <dl class="directory">
            <dt>已复制到</dt><dd><code id="import-destination"></code></dd>
          </dl>
          <button type="button" class="primary" id="restart-import">立即重启</button>
        </section>
        <p class="hint" id="import-status" role="status"></p>
      </section>
      <section class="import-section" aria-labelledby="attachments-title">
        <h2 id="attachments-title">粘贴图片附件</h2>
        <p class="hint">在便签编辑框按 <code>Ctrl+V</code> 可粘贴截图；阅读态默认折叠为标签，点击才展示图片。正文中删除引用后可在此清理未被引用的旧图片。</p>
        <p id="attachments-summary" class="hint">正在统计图片附件…</p>
        <div class="vocab-btn-row">
          <button type="button" id="refresh-attachments">刷新统计</button>
          <button type="button" id="cleanup-attachments">清理未引用图片</button>
        </div>
        <p class="hint" id="attachments-status" role="status"></p>
      </section>
    </section>
    <section id="update" class="panel" aria-labelledby="update-title" hidden>
      <h1 id="update-title">检查更新</h1>
      <div class="update-card">
        <dl class="directory">
          <dt>当前版本</dt><dd id="update-current-version"></dd>
          <dt>安装模式</dt><dd id="update-install-kind"></dd>
          <dt>最新版本状态</dt><dd id="update-latest-status"></dd>
          <dt>上次检查</dt><dd id="update-checked-at"></dd>
        </dl>
        <div id="update-notes-wrap" class="update-notes-wrap" hidden>
          <h2 id="update-release-title">更新说明</h2>
          <pre id="update-notes" class="update-notes"></pre>
        </div>
        <div id="update-progress-wrap" class="update-progress-wrap" hidden>
          <div id="update-progress-text" class="hint"></div>
          <div class="update-progress-track">
            <div id="update-progress-bar" class="update-progress-bar"></div>
          </div>
        </div>
        <label class="check"><input id="update-auto-check" type="checkbox">启动后与后台自动检查 GitHub 更新</label>
        <div class="vocab-btn-row update-actions">
          <button type="button" id="check-update-btn">立即检查更新</button>
          <button type="button" id="install-update-btn" class="primary" hidden>立即在线更新</button>
          <button type="button" id="open-release-btn">打开 GitHub Release</button>
          <button type="button" id="clear-skipped-btn" hidden></button>
        </div>
        <p class="hint" id="update-panel-status" role="status"></p>
      </div>
    </section>`;
  const font = element<HTMLInputElement>("font-size");
  const width = element<HTMLInputElement>("width");
  const color = element<HTMLInputElement>("color");
  const opacity = element<HTMLInputElement>("opacity");
  const outline = element<HTMLInputElement>("outline");
  const sample = element("sample-text");
  const styleStatus = element("style-status");
  const styleForm = element<HTMLFormElement>("style-form");
  let appearance = state.config;
  font.value = String(appearance.font_size);
  width.value = String(appearance.width);
  color.value = appearance.color;
  opacity.value = String(Math.round(appearance.opacity * 100));
  outline.checked = appearance.outline;
  sample.textContent = state.text.trim().split(/\r?\n/)[0] || "双击这里开始记录";
  function chosenStyle(): Appearance {
    return { font_size: font.valueAsNumber, width: width.valueAsNumber, color: color.value, opacity: opacity.valueAsNumber / 100, outline: outline.checked };
  }
  function preview() {
    styleStatus.textContent = "";
    element("opacity-value").textContent = `${opacity.value}%`;
    if (styleForm.checkValidity()) {
      const next = chosenStyle();
      paintText(sample, next);
      sample.style.maxWidth = `${next.width}px`;
    }
  }
  preview();
  styleForm.addEventListener("input", preview);
  styleForm.addEventListener("submit", async event => {
    event.preventDefault();
    const next = chosenStyle();
    const config = Object.fromEntries(Object.entries(next).filter(([key, value]) => appearance[key as keyof Appearance] !== value));
    const button = styleForm.querySelector("button")!;
    button.disabled = true;
    try {
      if (Object.keys(config).length) {
        await invoke("save_config", { config });
        appearance = next;
      }
      styleStatus.textContent = "已应用";
    } catch (error) { styleStatus.textContent = `应用失败：${String(error)}`; }
    finally { button.disabled = false; }
  });

  const capture = element<HTMLInputElement>("capture");
  const keyStatus = element("key-status");
  let shortcut = state.shortcut;
  let activeShortcut = state.shortcutOk ? state.shortcut : null;
  function showShortcut(value: string) {
    shortcut = value;
    capture.value = shortcutLabel(value);
    keyStatus.textContent = "";
  }
  showShortcut(shortcut);
  if (!state.shortcutOk) keyStatus.textContent = "当前组合键注册失败，请选择其他组合键。";
  capture.addEventListener("keydown", event => {
    if (event.key === "Tab" && !event.ctrlKey && !event.altKey && !event.metaKey) return;
    event.preventDefault();
    if (event.repeat || event.isComposing) return;
    const value = captureShortcut(event);
    if (value) showShortcut(value);
    else if (!["Shift", "Alt", "Meta", "Control"].includes(event.key)) keyStatus.textContent = "请按下修饰键和一个字母、数字、功能键或其他常用按键。";
  });
  element("reset-key").onclick = () => showShortcut(state.defaultShortcut);
  element("hotkey-form").addEventListener("submit", async event => {
    event.preventDefault();
    const button = element("hotkey-form").querySelector<HTMLButtonElement>('[type="submit"]')!;
    const reset = element<HTMLButtonElement>("reset-key");
    button.disabled = reset.disabled = capture.disabled = true;
    try {
      const result = await invoke<string>("set_shortcut", { shortcut });
      activeShortcut = result;
      showShortcut(result);
      keyStatus.textContent = "已应用";
    } catch (error) {
      const previous = activeShortcut ? ` 仍在使用 ${shortcutLabel(activeShortcut)}。` : "";
      keyStatus.textContent = `注册失败。${String(error)}${previous}`;
    } finally {
      button.disabled = reset.disabled = capture.disabled = false;
    }
  });

  const start = element<HTMLInputElement>("start");
  const end = element<HTMLInputElement>("end");
  const output = element<HTMLTextAreaElement>("history-output");
  const copy = element<HTMLButtonElement>("copy");
  const historyStatus = element("history-status");
  const historyWarning = element("history-warning");
  if (state.historyWarning) {
    historyWarning.hidden = false;
    historyWarning.textContent = `变更记录暂不可用。${state.historyWarning}`;
  }
  let historyRequest = 0;
  let initializingHistory: Promise<void> | undefined;
  async function generate() {
    const request = ++historyRequest;
    const toEpoch = (value: string) => Math.floor(new Date(value).getTime() / 1000);
    let from = toEpoch(start.value), to = toEpoch(end.value);
    if (!Number.isFinite(from) || !Number.isFinite(to)) return;
    if (from > to) {
      [from, to] = [to, from];
      [start.value, end.value] = [end.value, start.value];
    }
    historyStatus.textContent = "正在读取记录…";
    copy.disabled = true;
    try {
      const result = await invoke<string>("history", { start: from, end: to });
      if (request !== historyRequest) return;
      output.value = result;
      historyStatus.textContent = "";
      copy.disabled = !result;
    } catch (error) {
      if (request !== historyRequest) return;
      output.value = "";
      historyStatus.textContent = `读取失败：${String(error)}`;
    }
  }
  async function initHistory() {
    try {
      const [first] = await invoke<[number | null, number | null]>("history_bounds");
      const now = Math.floor(Date.now() / 1000);
      start.value = localTimestamp(first ?? now);
      end.value = localTimestamp(now);
      await generate();
    } catch (error) {
      historyStatus.textContent = `读取失败：${String(error)}`;
      initializingHistory = undefined;
    }
  }
  element("range").addEventListener("submit", event => { event.preventDefault(); void generate(); });
  copy.onclick = async () => {
    try {
      await navigator.clipboard.writeText(output.value);
      historyStatus.textContent = "已复制";
    } catch {
      output.focus(); output.select();
      historyStatus.textContent = `已选中记录，按 ${isMac ? "Cmd" : "Ctrl"}+C 复制。`;
    }
  };
  const reportActionFailure = setupImport(state);
  const refreshAttachments = setupAttachmentsPanel();
  const { applyWidgets: applyVocabWidgets, applyVocab } = setupVocabPanel(state);
  const updatePanel = setupUpdatePanel(state);
  const tabs = Array.from(root.querySelectorAll<HTMLButtonElement>("[data-tab]"));
  function select(tab: string | null) {
    const selected = tabs.some(button => button.dataset.tab === tab) ? tab : "style";
    for (const button of tabs) {
      const active = button.dataset.tab === selected;
      button.setAttribute("aria-current", String(active));
      element(button.dataset.tab!).hidden = !active;
    }
    if (selected === "history") initializingHistory ??= initHistory();
    if (selected === "data") void refreshAttachments();
  }
  for (const button of tabs) button.onclick = () => select(button.dataset.tab!);
  let currentTab = new URLSearchParams(location.search).get("tab");
  await Promise.all([
    win.listen<string>("panel-tab", ({ payload }) => {
      currentTab = payload;
      select(currentTab);
    }),
    win.listen<WidgetsConfig>("widgets-changed", ({ payload }) => applyVocabWidgets(payload)),
    win.listen<VocabSnapshot>("vocab-changed", ({ payload }) => applyVocab(payload)),
    win.listen<UpdateInfo>("update-checked", ({ payload }) => updatePanel.applyUpdateInfo(payload)),
    win.listen<UpdateInfo>("update-available", ({ payload }) => updatePanel.applyUpdateInfo(payload)),
    win.listen<UpdateProgress>("update-progress", ({ payload }) => updatePanel.applyProgress(payload)),
    win.listen<UpdateConfig>("update-config-changed", ({ payload }) => updatePanel.applyUpdateConfig(payload)),
    win.listen<string>("action-failed", ({ payload }) => reportActionFailure(payload)),
  ]);
  select(currentTab);
}

function setupVocabPanel(state: NoteState) {
  let widgets: WidgetsConfig = state.widgets ?? {
    activeWidget: null,
    vocab: {
      enabled: false,
      collapsed: false,
      autoShowOnAgentRunning: false,
      dailyNewLimit: 20,
      showExample: true,
      autoPlayAudio: false,
    },
  };
  let vocab: VocabSnapshot = state.vocab ?? {
    decks: [],
    activeDeckId: null,
    activeDeckName: null,
    currentCard: null,
    dueCount: 0,
    newRemaining: 0,
    reviewedToday: 0,
    totalCards: 0,
    nextDueInSec: null,
  };

  const settingsForm = element<HTMLFormElement>("vocab-settings-form");
  const dailyLimitInput = element<HTMLInputElement>("vocab-daily-limit");
  const enabledInput = element<HTMLInputElement>("vocab-enabled");
  const autoRunningInput = element<HTMLInputElement>("vocab-auto-running");
  const showExampleInput = element<HTMLInputElement>("vocab-show-example");
  const autoAudioInput = element<HTMLInputElement>("vocab-auto-audio");
  const settingsStatus = element("vocab-settings-status");

  const pickFileBtn = element<HTMLButtonElement>("pick-vocab-file");
  const sampleBtn = element<HTMLButtonElement>("import-sample-vocab");
  const importStatus = element("vocab-import-status");
  const importPreview = element("vocab-import-preview");
  const sourcePathEl = element("vocab-source-path");
  const detectSummaryEl = element("vocab-detect-summary");
  const deckNameInput = element<HTMLInputElement>("vocab-deck-name");
  const mapFront = element<HTMLSelectElement>("map-front");
  const mapPhonetic = element<HTMLSelectElement>("map-phonetic");
  const mapBack = element<HTMLSelectElement>("map-back");
  const mapExample = element<HTMLSelectElement>("map-example");
  const sampleCardsEl = element("vocab-sample-cards");
  const confirmImportBtn = element<HTMLButtonElement>("confirm-vocab-import");
  const deckListEl = element("vocab-deck-list");

  let currentPreview: VocabImportPreview | null = null;
  let busy = false;

  function applyWidgets(next: WidgetsConfig) {
    widgets = next;
    dailyLimitInput.value = String(widgets.vocab.dailyNewLimit);
    enabledInput.checked = widgets.vocab.enabled;
    autoRunningInput.checked = widgets.vocab.autoShowOnAgentRunning;
    showExampleInput.checked = widgets.vocab.showExample;
    autoAudioInput.checked = widgets.vocab.autoPlayAudio;
  }

  function renderDeckList() {
    deckListEl.innerHTML = "";
    if (!vocab.decks.length) {
      const empty = document.createElement("p");
      empty.className = "hint";
      empty.textContent = "还没有导入词库。点击上方导入 .apkg / .tsv，或先导入内置示例词库体验。";
      deckListEl.append(empty);
      return;
    }
    for (const deck of vocab.decks) {
      const row = document.createElement("div");
      const isActive = deck.id === vocab.activeDeckId;
      row.className = `vocab-deck-row${isActive ? " is-active" : ""}`;

      const info = document.createElement("div");
      info.className = "vocab-deck-info";
      const title = document.createElement("strong");
      title.textContent = isActive ? `${deck.name}（当前）` : deck.name;
      const stats = document.createElement("div");
      stats.className = "hint";
      stats.textContent = deck.mode === "browse"
        ? `共 ${deck.totalCards} 题 · 纯看题模式`
        : `共 ${deck.totalCards} 词 · 待复习 ${deck.dueCount} · 未学 ${deck.newCount} · 已掌握 ${deck.masteredCount}`;
      info.append(title, stats);

      const btns = document.createElement("div");
      btns.className = "vocab-deck-actions";
      if (!isActive) {
        const useBtn = document.createElement("button");
        useBtn.type = "button";
        useBtn.textContent = "设为当前";
        useBtn.onclick = async () => {
          try {
            vocab = await invoke<VocabSnapshot>("select_vocab_deck", { deckId: deck.id });
            renderDeckList();
          } catch (error) {
            importStatus.textContent = `切换词库失败：${String(error)}`;
          }
        };
        btns.append(useBtn);
      }
      const delBtn = document.createElement("button");
      delBtn.type = "button";
      delBtn.textContent = "删除";
      delBtn.onclick = async () => {
        try {
          vocab = await invoke<VocabSnapshot>("delete_vocab_deck", { deckId: deck.id });
          renderDeckList();
        } catch (error) {
          importStatus.textContent = `删除词库失败：${String(error)}`;
        }
      };
      btns.append(delBtn);

      row.append(info, btns);
      deckListEl.append(row);
    }
  }

  function applyVocab(next: VocabSnapshot) {
    vocab = next;
    renderDeckList();
  }

  function fillSelect(select: HTMLSelectElement, fields: string[], allowNone: boolean, selected: number | null) {
    select.innerHTML = "";
    if (allowNone) {
      const opt = document.createElement("option");
      opt.value = "";
      opt.textContent = "（不使用）";
      select.append(opt);
    }
    fields.forEach((name, idx) => {
      const opt = document.createElement("option");
      opt.value = String(idx);
      opt.textContent = `${idx + 1}. ${name}`;
      select.append(opt);
    });
    select.value = selected === null ? "" : String(selected);
  }

  function currentMapping(): FieldMapping {
    return {
      front: Number(mapFront.value) || 0,
      phonetic: mapPhonetic.value === "" ? null : Number(mapPhonetic.value),
      back: Number(mapBack.value) || 0,
      example: mapExample.value === "" ? null : Number(mapExample.value),
    };
  }

  function renderPreviewSamples() {
    sampleCardsEl.innerHTML = "";
    if (!currentPreview) return;
    const mapping = currentMapping();
    for (const row of currentPreview.sampleRows.slice(0, 3)) {
      const card = document.createElement("div");
      card.className = "vocab-preview-item";
      const f = row[mapping.front] || "（空）";
      const p = mapping.phonetic !== null ? row[mapping.phonetic] : "";
      const b = row[mapping.back] || "（空）";
      const ex = mapping.example !== null ? row[mapping.example] : "";
      const head = document.createElement("div");
      head.className = "vocab-preview-front";
      head.textContent = p ? `${f}  ${p}` : f;
      const body = document.createElement("div");
      body.className = "vocab-preview-back";
      body.textContent = ex ? `${b} ｜ 例：${ex}` : b;
      card.append(head, body);
      sampleCardsEl.append(card);
    }
  }

  for (const sel of [mapFront, mapPhonetic, mapBack, mapExample]) {
    sel.addEventListener("change", renderPreviewSamples);
  }

  async function persistVocabDisplaySettings(showFeedback = true) {
    const button = settingsForm.querySelector<HTMLButtonElement>('[type="submit"]')!;
    button.disabled = true;
    if (showFeedback) settingsStatus.textContent = "";
    try {
      const updated = await invoke<WidgetsConfig>("save_widgets_config", {
        patch: {
          activeWidget: vocab.decks.length ? "vocab" : widgets.activeWidget,
          vocab: {
            ...widgets.vocab,
            enabled: enabledInput.checked,
            collapsed: enabledInput.checked ? false : widgets.vocab.collapsed,
            autoShowOnAgentRunning: autoRunningInput.checked,
            showExample: showExampleInput.checked,
            autoPlayAudio: autoAudioInput.checked,
            dailyNewLimit: Math.max(1, Math.min(200, Math.round(dailyLimitInput.valueAsNumber || 20))),
          },
        },
      });
      applyWidgets(updated);
      settingsStatus.textContent = updated.vocab.enabled ? "已开启第三区（本次运行有效）" : "已隐藏第三区";
    } catch (error) {
      settingsStatus.textContent = `保存失败：${String(error)}`;
    } finally {
      button.disabled = false;
    }
  }

  enabledInput.addEventListener("change", () => {
    void persistVocabDisplaySettings(true);
  });

  settingsForm.addEventListener("submit", async event => {
    event.preventDefault();
    await persistVocabDisplaySettings(true);
  });

  function setBusy(nextBusy: boolean) {
    busy = nextBusy;
    pickFileBtn.disabled = sampleBtn.disabled = confirmImportBtn.disabled = busy;
  }

  pickFileBtn.onclick = async () => {
    if (busy) return;
    setBusy(true);
    importStatus.textContent = "";
    try {
      const source = await invoke<string | null>("pick_vocab_file");
      if (!source) return;
      importStatus.textContent = "正在解析词库…";
      currentPreview = null;
      importPreview.hidden = true;
      const preview = await invoke<VocabImportPreview>("inspect_vocab_file", { source });
      currentPreview = preview;
      sourcePathEl.textContent = preview.sourcePath;
      detectSummaryEl.textContent = `格式 ${preview.format.toUpperCase()} · 共 ${preview.totalNotes} 条笔记${preview.audioCount ? ` · 含 ${preview.audioCount} 条音频引用` : ""}`;
      deckNameInput.value = preview.suggestedDeckName;
      fillSelect(mapFront, preview.fieldNames, false, preview.suggestedMapping.front);
      fillSelect(mapPhonetic, preview.fieldNames, true, preview.suggestedMapping.phonetic);
      fillSelect(mapBack, preview.fieldNames, false, preview.suggestedMapping.back);
      fillSelect(mapExample, preview.fieldNames, true, preview.suggestedMapping.example);
      renderPreviewSamples();
      importPreview.hidden = false;
      importStatus.textContent = "";
    } catch (error) {
      importStatus.textContent = `读取失败：${String(error)}`;
    } finally {
      setBusy(false);
    }
  };

  confirmImportBtn.onclick = async () => {
    if (busy || !currentPreview) return;
    setBusy(true);
    importStatus.textContent = "正在清洗并写入本地词库（含音频提取）…";
    try {
      const next = await invoke<VocabSnapshot>("import_vocab_file", {
        source: currentPreview.sourcePath,
        deckName: deckNameInput.value.trim() || currentPreview.suggestedDeckName,
        mapping: currentMapping(),
      });
      applyVocab(next);
      currentPreview = null;
      importPreview.hidden = true;
      importStatus.textContent = "导入成功，已自动在浮窗底部启用背单词区。";
    } catch (error) {
      importStatus.textContent = `导入失败：${String(error)}`;
    } finally {
      setBusy(false);
    }
  };

  sampleBtn.onclick = async () => {
    if (busy) return;
    setBusy(true);
    importStatus.textContent = "正在导入示例词库…";
    try {
      const next = await invoke<VocabSnapshot>("import_sample_vocab");
      applyVocab(next);
      importStatus.textContent = "示例词库已导入并启用，现在可在浮窗底部直接体验。";
    } catch (error) {
      importStatus.textContent = `导入失败：${String(error)}`;
    } finally {
      setBusy(false);
    }
  };

  applyWidgets(widgets);
  applyVocab(vocab);
  return { applyWidgets, applyVocab };
}

function setupImport(state: NoteState) {
  element("data-dir").textContent = state.dataDir;
  const dataWarning = element("data-warning");
  dataWarning.hidden = !state.warning;
  dataWarning.textContent = state.warning;

  const pick = element<HTMLButtonElement>("pick-import");
  const preview = element("import-preview");
  const conflict = element("import-conflict");
  const confirm = element<HTMLInputElement>("confirm-import");
  const importButton = element<HTMLButtonElement>("import-data");
  const prepared = element("import-prepared");
  const restart = element<HTMLButtonElement>("restart-import");
  const status = element("import-status");
  let candidate: ImportPreview | null = null;
  let busy = false;
  let restarting = false;

  function updateControls() {
    pick.disabled = confirm.disabled = busy;
    importButton.disabled = busy || !candidate || (candidate.hasExistingData && !confirm.checked);
  }

  confirm.onchange = updateControls;
  pick.onclick = async () => {
    busy = true;
    updateControls();
    try {
      const source = await invoke<string | null>("pick_import_directory");
      if (source === null) return;
      candidate = null;
      preview.hidden = true;
      confirm.checked = false;
      status.textContent = "正在检查目录…";
      const inspected = await invoke<ImportPreview>("inspect_import", { source });
      const files = [
        inspected.hasNotes && "便签正文",
        inspected.hasConfig && "设置",
        inspected.hasHistory && "变更记录",
        inspected.hasAttachments && "粘贴图片",
      ].filter(Boolean);
      if (!files.length) {
        status.textContent = "此目录没有可导入的便签数据。";
        return;
      }
      candidate = inspected;
      element("import-source").textContent = inspected.sourceDir;
      element("import-files").textContent = files.join("、");
      conflict.hidden = !inspected.hasExistingData;
      preview.hidden = false;
      status.textContent = "";
    } catch (error) {
      status.textContent = `读取目录失败。${String(error)}`;
    } finally {
      busy = false;
      updateControls();
    }
  };

  importButton.onclick = async () => {
    if (!candidate || importButton.disabled) return;
    const { sourceDir: source, hasExistingData } = candidate;
    const allowConflict = hasExistingData && confirm.checked;
    busy = true;
    updateControls();
    status.textContent = "正在复制数据…";
    try {
      const destination = await invoke<string>("import_data", { source, allowConflict });
      candidate = null;
      preview.hidden = pick.hidden = true;
      element("import-destination").textContent = destination;
      prepared.hidden = false;
      status.textContent = "";
      restart.focus();
    } catch (error) {
      status.textContent = `导入失败。${String(error)}`;
    } finally {
      busy = false;
      updateControls();
    }
  };

  function reportActionFailure(message: string) {
    if (!restarting) return;
    restarting = restart.disabled = false;
    status.textContent = message;
  }

  restart.onclick = async () => {
    restarting = restart.disabled = true;
    status.textContent = "正在保存当前便签并重启…";
    try {
      await invoke("restart_app");
    } catch (error) {
      reportActionFailure(`重启失败。${String(error)}`);
    }
  };
  return reportActionFailure;
}

function formatBytes(bytes: number) {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

function setupAttachmentsPanel() {
  const summaryEl = element("attachments-summary");
  const refreshBtn = element<HTMLButtonElement>("refresh-attachments");
  const cleanupBtn = element<HTMLButtonElement>("cleanup-attachments");
  const statusEl = element("attachments-status");
  let busy = false;

  function renderStats(stats: AttachmentStats) {
    summaryEl.textContent = stats.totalFiles === 0
      ? "当前没有图片附件。"
      : `共 ${stats.totalFiles} 张（${formatBytes(stats.totalBytes)}）· 正文已引用 ${stats.referencedFiles} 张 · 未引用 ${stats.unreferencedFiles} 张（${formatBytes(stats.unreferencedBytes)}）`;
    cleanupBtn.disabled = busy || stats.unreferencedFiles === 0;
    refreshBtn.disabled = busy;
  }

  async function refresh() {
    if (busy) return;
    busy = true;
    refreshBtn.disabled = cleanupBtn.disabled = true;
    try {
      const stats = await invoke<AttachmentStats>("inspect_attachments");
      renderStats(stats);
    } catch (error) {
      summaryEl.textContent = `统计失败：${String(error)}`;
    } finally {
      busy = false;
      refreshBtn.disabled = false;
    }
  }

  refreshBtn.onclick = () => {
    statusEl.textContent = "";
    void refresh();
  };

  cleanupBtn.onclick = async () => {
    if (busy) return;
    busy = true;
    refreshBtn.disabled = cleanupBtn.disabled = true;
    statusEl.textContent = "正在清理未引用图片（跳过 5 分钟内新粘贴文件）…";
    try {
      const res = await invoke<CleanupResult>("cleanup_unused_attachments");
      renderStats(res.stats);
      statusEl.textContent = res.removedFiles > 0
        ? `已清理 ${res.removedFiles} 张图片，释放 ${formatBytes(res.freedBytes)}。`
        : "没有可清理的旧图片（5 分钟内新建图片默认保留防误删）。";
    } catch (error) {
      statusEl.textContent = `清理失败：${String(error)}`;
    } finally {
      busy = false;
      refreshBtn.disabled = false;
    }
  };

  void refresh();
  return refresh;
}

function formatInstallKind(kind: string) {
  if (kind === "windows-nsis") return "Windows 安装版（NSIS）";
  if (kind === "windows-portable") return "Windows 便携版（直接替换可执行文件）";
  if (kind === "macos-dmg") return "macOS 磁盘映像（DMG）";
  return "当前平台需手动下载更新";
}

function setupUpdatePanel(state: NoteState) {
  const navUpdate = element<HTMLButtonElement>("nav-update");
  const currentVersionEl = element("update-current-version");
  const installKindEl = element("update-install-kind");
  const latestStatusEl = element("update-latest-status");
  const checkedAtEl = element("update-checked-at");
  const notesWrap = element("update-notes-wrap");
  const releaseTitleEl = element("update-release-title");
  const notesEl = element("update-notes");
  const progressWrap = element("update-progress-wrap");
  const progressText = element("update-progress-text");
  const progressBar = element("update-progress-bar");
  const autoCheckInput = element<HTMLInputElement>("update-auto-check");
  const checkBtn = element<HTMLButtonElement>("check-update-btn");
  const installBtn = element<HTMLButtonElement>("install-update-btn");
  const openReleaseBtn = element<HTMLButtonElement>("open-release-btn");
  const clearSkippedBtn = element<HTMLButtonElement>("clear-skipped-btn");
  const panelStatus = element("update-panel-status");

  let updateConfig: UpdateConfig = state.updateConfig ?? { autoCheck: true, skippedVersion: null };
  let updateInfo: UpdateInfo | null = state.updateInfo ?? null;
  let updateProgress: UpdateProgress | null = null;
  let checking = false;
  let installing = false;

  function render() {
    currentVersionEl.textContent = `v${state.appVersion}`;
    installKindEl.textContent = updateInfo
      ? formatInstallKind(updateInfo.installKind)
      : (isMac ? "macOS" : "Windows（检查更新后识别安装模式）");

    if (!updateInfo) {
      latestStatusEl.textContent = "尚未检查";
      checkedAtEl.textContent = "—";
      notesWrap.hidden = true;
      installBtn.hidden = true;
    } else {
      latestStatusEl.textContent = updateInfo.hasUpdate
        ? `发现新版本 v${updateInfo.latestVersion}${updateInfo.assetName ? `（${updateInfo.assetName}）` : ""}`
        : `已是最新版本（v${updateInfo.latestVersion}）`;
      checkedAtEl.textContent = updateInfo.checkedAt
        ? new Date(updateInfo.checkedAt * 1000).toLocaleString()
        : "刚刚";
      const notes = updateInfo.releaseNotes.trim();
      const showNotesWrap = Boolean(notes) || updateInfo.hasUpdate;
      notesWrap.hidden = !showNotesWrap;
      if (showNotesWrap) {
        releaseTitleEl.textContent = updateInfo.releaseName || `FloatNote ${updateInfo.tagName}`;
        notesEl.textContent =
          notes || "该版本暂未附带更新说明，可点击「打开 GitHub Release」查看详情。";
      }
      installBtn.hidden = !updateInfo.hasUpdate;
      installBtn.disabled = checking || installing || !updateInfo.canOnlineUpdate;
      installBtn.textContent = installing
        ? "正在在线更新…"
        : (updateInfo.canOnlineUpdate ? `立即在线更新到 v${updateInfo.latestVersion}` : "当前环境暂不支持自动安装");
    }

    navUpdate.classList.toggle("has-update", Boolean(updateInfo?.hasUpdate));
    autoCheckInput.checked = updateConfig.autoCheck;
    checkBtn.disabled = checking || installing;

    if (updateConfig.skippedVersion) {
      clearSkippedBtn.hidden = false;
      clearSkippedBtn.textContent = `恢复提醒 v${updateConfig.skippedVersion}`;
      clearSkippedBtn.disabled = checking || installing;
    } else {
      clearSkippedBtn.hidden = true;
    }

    if (updateProgress) {
      progressWrap.hidden = false;
      progressText.textContent = updateProgress.message;
      progressBar.classList.toggle("is-indeterminate", updateProgress.percent === null);
      if (updateProgress.percent !== null) {
        progressBar.style.width = `${Math.max(4, Math.min(100, updateProgress.percent))}%`;
      } else {
        progressBar.style.width = "100%";
      }
    } else {
      progressWrap.hidden = true;
    }
  }

  function applyUpdateInfo(next: UpdateInfo) {
    updateInfo = next;
    render();
  }

  function applyUpdateConfig(next: UpdateConfig) {
    updateConfig = next;
    render();
  }

  function applyProgress(next: UpdateProgress) {
    updateProgress = next;
    if (next.stage === "error" || next.stage === "completed") {
      installing = false;
    }
    render();
  }

  autoCheckInput.addEventListener("change", async () => {
    autoCheckInput.disabled = true;
    panelStatus.textContent = "";
    try {
      updateConfig = await invoke<UpdateConfig>("save_update_config", {
        autoCheck: autoCheckInput.checked,
        clearSkipped: false,
      });
      panelStatus.textContent = updateConfig.autoCheck ? "已开启自动检查更新" : "已关闭自动检查更新";
    } catch (error) {
      autoCheckInput.checked = updateConfig.autoCheck;
      panelStatus.textContent = `保存失败：${String(error)}`;
    } finally {
      autoCheckInput.disabled = false;
      render();
    }
  });

  checkBtn.onclick = async () => {
    if (checking || installing) return;
    checking = true;
    panelStatus.textContent = "正在连接 GitHub 检查最新版本…";
    render();
    try {
      const info = await invoke<UpdateInfo>("check_for_update");
      updateInfo = info;
      panelStatus.textContent = info.hasUpdate
        ? `检测到新版本 v${info.latestVersion}`
        : `当前 v${info.currentVersion} 已是最新`;
    } catch (error) {
      panelStatus.textContent = `检查更新失败：${String(error)}`;
    } finally {
      checking = false;
      render();
    }
  };

  installBtn.onclick = async () => {
    if (checking || installing || !updateInfo?.canOnlineUpdate) return;
    installing = true;
    panelStatus.textContent = "";
    updateProgress = {
      stage: "downloading",
      downloaded: 0,
      total: updateInfo.assetSize,
      percent: 0,
      message: "正在准备下载更新…",
    };
    render();
    try {
      await invoke("install_update");
    } catch (error) {
      installing = false;
      panelStatus.textContent = `在线更新失败：${String(error)}`;
    } finally {
      render();
    }
  };

  openReleaseBtn.onclick = () => {
    void invoke("open_release_page", { url: updateInfo?.releaseUrl ?? null }).catch(error => {
      panelStatus.textContent = `打开页面失败：${String(error)}`;
    });
  };

  clearSkippedBtn.onclick = async () => {
    panelStatus.textContent = "";
    try {
      updateConfig = await invoke<UpdateConfig>("save_update_config", {
        autoCheck: updateConfig.autoCheck,
        clearSkipped: true,
      });
      panelStatus.textContent = "已恢复版本更新提醒";
      render();
    } catch (error) {
      panelStatus.textContent = `操作失败：${String(error)}`;
    }
  };

  render();
  return { applyUpdateInfo, applyUpdateConfig, applyProgress };
}
