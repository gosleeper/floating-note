import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  element,
  isMac,
  loadState,
  paintText,
  shortcutLabel,
  type Appearance,
  type FieldMapping,
  type NoteState,
  type VocabImportPreview,
  type VocabSnapshot,
  type WidgetsConfig,
} from "./shared";

interface ImportPreview {
  sourceDir: string;
  hasNotes: boolean;
  hasConfig: boolean;
  hasHistory: boolean;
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
        <button data-tab="style">文字样式</button><button data-tab="hotkey">快捷键</button><button data-tab="history">变更记录</button><button data-tab="vocab">背单词</button><button data-tab="data">数据与迁移</button>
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
      <h1 id="vocab-title">背单词 · 离线 Anki 卡片</h1>
      <p class="hint">独立运行于浮窗底部扩展区（widgets/vocab），绝不修改 notes.txt 或变更记录。</p>
      <form id="vocab-settings-form" class="vocab-box">
        <div class="style-grid">
          <label>每日新词上限 <input id="vocab-daily-limit" type="number" min="1" max="200" step="1" required></label>
        </div>
        <label class="check"><input id="vocab-enabled" type="checkbox">在浮窗显示背单词区</label>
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
  const { applyWidgets: applyVocabWidgets, applyVocab } = setupVocabPanel(state);
  const tabs = Array.from(root.querySelectorAll<HTMLButtonElement>("[data-tab]"));
  function select(tab: string | null) {
    const selected = tabs.some(button => button.dataset.tab === tab) ? tab : "style";
    for (const button of tabs) {
      const active = button.dataset.tab === selected;
      button.setAttribute("aria-current", String(active));
      element(button.dataset.tab!).hidden = !active;
    }
    if (selected === "history") initializingHistory ??= initHistory();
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
    win.listen<string>("action-failed", ({ payload }) => reportActionFailure(payload)),
  ]);
  select(currentTab);
}

function setupVocabPanel(state: NoteState) {
  let widgets: WidgetsConfig = state.widgets ?? {
    activeWidget: null,
    vocab: {
      enabled: true,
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
      stats.textContent = `共 ${deck.totalCards} 词 · 待复习 ${deck.dueCount} · 未学 ${deck.newCount} · 已掌握 ${deck.masteredCount}`;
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

  settingsForm.addEventListener("submit", async event => {
    event.preventDefault();
    const button = settingsForm.querySelector<HTMLButtonElement>('[type="submit"]')!;
    button.disabled = true;
    settingsStatus.textContent = "";
    try {
      const updated = await invoke<WidgetsConfig>("save_widgets_config", {
        patch: {
          activeWidget: vocab.decks.length ? "vocab" : widgets.activeWidget,
          vocab: {
            ...widgets.vocab,
            enabled: enabledInput.checked,
            autoShowOnAgentRunning: autoRunningInput.checked,
            showExample: showExampleInput.checked,
            autoPlayAudio: autoAudioInput.checked,
            dailyNewLimit: Math.max(1, Math.min(200, Math.round(dailyLimitInput.valueAsNumber || 20))),
          },
        },
      });
      applyWidgets(updated);
      settingsStatus.textContent = "已保存并应用";
    } catch (error) {
      settingsStatus.textContent = `保存失败：${String(error)}`;
    } finally {
      button.disabled = false;
    }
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
      const files = [inspected.hasNotes && "便签正文", inspected.hasConfig && "设置", inspected.hasHistory && "变更记录"].filter(Boolean);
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
