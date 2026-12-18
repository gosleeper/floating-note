import { invoke } from "@tauri-apps/api/core";
import { Menu, MenuItem } from "@tauri-apps/api/menu";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  element,
  isMac,
  loadState,
  paintText,
  parseNoteTokens,
  shortcutLabel,
  type AgentStatus,
  type Appearance,
  type SavedAttachment,
  type UpdateConfig,
  type UpdateInfo,
  type UpdateProgress,
  type VocabCardView,
  type VocabSnapshot,
  type WidgetsConfig,
} from "./shared";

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
  let updateConfig: UpdateConfig = state.updateConfig ?? {
    autoCheck: true,
    skippedVersion: null,
  };
  let updateInfo: UpdateInfo | null = state.updateInfo ?? null;
  let updateProgress: UpdateProgress | null = null;
  let updateDismissed = false;
  let updateBusy = false;
  let vocab: VocabSnapshot = state.vocab ?? {
    decks: [],
    activeDeckId: null,
    activeDeckName: null,
    activeMode: "flashcard",
    currentIndex: 0,
    currentCard: null,
    dueCount: 0,
    newRemaining: 0,
    reviewedToday: 0,
    totalCards: 0,
    nextDueInSec: null,
  };
  let vocabFlipped = false;
  let browseExpanded = true;
  let lastCardKey = "";
  let vocabBusy = false;
  let currentAudio: HTMLAudioElement | undefined;
  let dragMoved = false;
  let runningTimer: number | undefined;
  let hudInitialized = false;
  const prevStates = new Map<string, AgentStatus["state"]>();
  const expandedImages = new Set<string>();
  const imageCache = new Map<string, string>();
  const imageDims = new Map<string, { w: number; h: number }>();
  const loadingImages = new Set<string>();
  const imageErrors = new Map<string, string>();
  let pastingPromise: Promise<void> | undefined;
  root.innerHTML = `
    <div id="surface">
      <div id="hud" aria-label="Agent 状态栏" hidden></div>
      <div id="note" class="note-text" tabindex="0" aria-label="便签正文"></div>
      <textarea id="editor" aria-label="编辑便签" spellcheck="false" hidden></textarea>
      <div id="measure" aria-hidden="true"></div>
      <div id="widget-slot" aria-label="扩展卡片区" hidden></div>
      <div id="notices" hidden>
        <div id="update-banner" class="update-banner" aria-live="polite" hidden></div>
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
  const widgetSlot = element("widget-slot");
  const notices = element("notices");
  const updateBanner = element("update-banner");
  const warnings = Array.from(notices.querySelectorAll<HTMLButtonElement>(".warning"));
  function syncNoticesVisibility() {
    notices.hidden = warnings.every(button => button.hidden) && updateBanner.hidden;
  }
  function message(id: string, text: string) {
    const warning = element(`${id}-warning`);
    warning.textContent = text;
    warning.hidden = !text;
    syncNoticesVisibility();
    scheduleFit();
  }
  for (const warning of warnings) {
    warning.onclick = () => message(warning.id.replace(/-warning$/, ""), "");
  }
  const report = (error: unknown) => message("action", String(error));

  function bannerBtn(label: string, className: string, onClick: () => void) {
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = className;
    btn.textContent = label;
    btn.onmousedown = event => {
      if (editing) event.preventDefault();
    };
    btn.onclick = event => {
      event.stopPropagation();
      onClick();
    };
    return btn;
  }

  function startOnlineUpdate() {
    if (updateBusy) return;
    updateBusy = true;
    updateDismissed = false;
    updateProgress = {
      stage: "downloading",
      downloaded: 0,
      total: updateInfo?.assetSize ?? null,
      percent: 0,
      message: "正在准备下载更新…",
    };
    renderUpdateBanner();
    void invoke("install_update")
      .catch(error => {
        if (!updateProgress || updateProgress.stage !== "error") {
          updateProgress = {
            stage: "error",
            downloaded: 0,
            total: updateInfo?.assetSize ?? null,
            percent: null,
            message: String(error),
          };
        }
      })
      .finally(() => {
        updateBusy = false;
        renderUpdateBanner();
      });
  }

  function renderUpdateBanner() {
    updateBanner.innerHTML = "";
    const hasPendingUpdate = Boolean(
      updateInfo?.hasUpdate &&
      updateInfo.latestVersion !== updateConfig.skippedVersion &&
      !updateDismissed,
    );
    if (!updateProgress && !hasPendingUpdate) {
      updateBanner.hidden = true;
      syncNoticesVisibility();
      scheduleFit();
      return;
    }

    updateBanner.hidden = false;
    if (updateProgress) {
      const top = document.createElement("div");
      top.className = "update-banner-row";
      const text = document.createElement("span");
      text.className = "update-banner-text";
      text.textContent = updateProgress.message;
      top.append(text);

      if (updateProgress.stage === "error") {
        const btns = document.createElement("div");
        btns.className = "update-banner-actions";
        if (updateInfo?.canOnlineUpdate) {
          btns.append(bannerBtn("重试", "update-banner-btn is-primary", startOnlineUpdate));
        }
        btns.append(
          bannerBtn("手动下载", "update-banner-btn", () => {
            void invoke("open_release_page", { url: updateInfo?.releaseUrl ?? null }).catch(report);
          }),
          bannerBtn("×", "update-banner-btn", () => {
            updateProgress = null;
            updateDismissed = true;
            renderUpdateBanner();
          }),
        );
        top.append(btns);
        updateBanner.append(top);
      } else if (updateProgress.stage === "completed") {
        const btns = document.createElement("div");
        btns.className = "update-banner-actions";
        btns.append(
          bannerBtn("知道了", "update-banner-btn", () => {
            updateProgress = null;
            updateDismissed = true;
            renderUpdateBanner();
          }),
        );
        top.append(btns);
        updateBanner.append(top);
      } else {
        updateBanner.append(top);
        const track = document.createElement("div");
        track.className = "update-banner-track";
        const bar = document.createElement("div");
        bar.className = `update-banner-bar${updateProgress.percent === null ? " is-indeterminate" : ""}`;
        if (updateProgress.percent !== null) {
          bar.style.width = `${Math.max(4, Math.min(100, updateProgress.percent))}%`;
        }
        track.append(bar);
        updateBanner.append(track);
      }
    } else if (updateInfo) {
      const top = document.createElement("div");
      top.className = "update-banner-row";
      const text = document.createElement("span");
      text.className = "update-banner-text";
      text.textContent = `发现新版本 v${updateInfo.latestVersion}`;
      const btns = document.createElement("div");
      btns.className = "update-banner-actions";
      if (updateInfo.canOnlineUpdate) {
        btns.append(bannerBtn("立即更新", "update-banner-btn is-primary", startOnlineUpdate));
      } else {
        btns.append(
          bannerBtn("前往下载", "update-banner-btn is-primary", () => {
            void invoke("open_release_page", { url: updateInfo?.releaseUrl ?? null }).catch(report);
          }),
        );
      }
      btns.append(
        bannerBtn("详情", "update-banner-btn", () => {
          void invoke("open_panel", { tab: "update" }).catch(report);
        }),
        bannerBtn("忽略", "update-banner-btn", () => {
          const version = updateInfo?.latestVersion ?? "";
          updateDismissed = true;
          renderUpdateBanner();
          if (version) {
            void invoke<UpdateConfig>("skip_update_version", { version })
              .then(next => {
                updateConfig = next;
                renderUpdateBanner();
              })
              .catch(report);
          }
        }),
      );
      top.append(text, btns);
      updateBanner.append(top);
      const notes = updateInfo.releaseNotes.trim();
      if (notes) {
        const notesEl = document.createElement("div");
        notesEl.className = "update-banner-notes";
        notesEl.textContent = notes;
        updateBanner.append(notesEl);
      }
    }

    syncNoticesVisibility();
    scheduleFit();
  }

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
    if (widgets.vocab.autoShowOnAgentRunning) renderWidgetSlot();
    scheduleFit();
  }

  function stopAudio() {
    if (currentAudio) {
      currentAudio.pause();
      currentAudio = undefined;
    }
    window.speechSynthesis?.cancel();
  }

  async function playCardAudio(card: VocabCardView) {
    stopAudio();
    if (card.hasAudio) {
      try {
        const dataUrl = await invoke<string | null>("read_vocab_audio", {
          deckId: card.deckId,
          cardId: card.id,
        });
        if (dataUrl) {
          const audio = new Audio(dataUrl);
          currentAudio = audio;
          await audio.play();
          return;
        }
      } catch {
        // Fall through to browser speech synthesis when local clip fails.
      }
    }
    if (typeof window.speechSynthesis !== "undefined") {
      const utter = new SpeechSynthesisUtterance(card.front);
      utter.lang = "en-US";
      utter.rate = 0.95;
      window.speechSynthesis.speak(utter);
    }
  }

  function updateVocabConfig(partial: Partial<WidgetsConfig["vocab"]>) {
    const nextVocab = { ...widgets.vocab, ...partial };
    void invoke<WidgetsConfig>("save_widgets_config", {
      patch: { activeWidget: "vocab", vocab: nextVocab },
    })
      .then(updated => {
        widgets = updated;
        renderWidgetSlot();
      })
      .catch(report);
  }

  function formatWaitSeconds(secs: number) {
    if (secs < 60) return `${secs} 秒`;
    const mins = Math.ceil(secs / 60);
    if (mins < 60) return `${mins} 分钟`;
    return `${Math.ceil(mins / 60)} 小时`;
  }

  function runVocabAction(task: () => Promise<VocabSnapshot>) {
    if (vocabBusy) return;
    vocabBusy = true;
    stopAudio();
    renderWidgetSlot();
    void task()
      .then(next => {
        vocab = next;
      })
      .catch(report)
      .finally(() => {
        vocabBusy = false;
        renderWidgetSlot();
      });
  }

  function nextDeckInList() {
    if (vocab.decks.length < 2) return null;
    const idx = vocab.decks.findIndex(d => d.id === vocab.activeDeckId);
    return vocab.decks[(idx + 1) % vocab.decks.length];
  }

  function switchToNextDeck() {
    const target = nextDeckInList();
    if (!target) return;
    runVocabAction(() => invoke<VocabSnapshot>("select_vocab_deck", { deckId: target.id }));
  }

  function renderWidgetSlot() {
    const vcfg = widgets.vocab;
    const hasDecks = vocab.decks.length > 0;
    const isVocabActive = widgets.activeWidget === "vocab" || (widgets.activeWidget === null && hasDecks);
    const agentRunning = statuses.some(item => item.state === "running");
    const shouldShow = vcfg.enabled && isVocabActive && hasDecks && (!vcfg.autoShowOnAgentRunning || agentRunning);

    widgetSlot.innerHTML = "";
    if (!shouldShow) {
      widgetSlot.hidden = true;
      scheduleFit();
      return;
    }
    widgetSlot.hidden = false;

    const isBrowse = vocab.activeMode === "browse";
    const card = vocab.currentCard;
    const cardKey = card ? `${card.deckId}:${card.id}` : "";
    if (cardKey !== lastCardKey) {
      lastCardKey = cardKey;
      vocabFlipped = false;
      if (card && !isBrowse && vcfg.autoPlayAudio && !vcfg.collapsed) {
        void playCardAudio(card);
      }
    }

    const deckLabel = vocab.activeDeckName || (isBrowse ? "题库" : "背单词");
    const pendingTotal = vocab.dueCount + vocab.newRemaining;
    const switchTarget = nextDeckInList();
    const pillChar = isBrowse ? "题" : "词";

    if (vcfg.collapsed) {
      const collapsedRow = document.createElement("div");
      collapsedRow.className = "widget-collapsed-row";
      const collapsedBar = document.createElement("button");
      collapsedBar.type = "button";
      collapsedBar.className = "widget-collapsed";
      collapsedBar.title = isBrowse ? "点击展开题目卡片" : "点击展开背单词卡片";
      collapsedBar.innerHTML = `<span class="widget-pill"></span><span class="widget-collapsed-title"></span><span class="widget-collapsed-meta"></span>`;
      collapsedBar.querySelector(".widget-pill")!.textContent = pillChar;
      collapsedBar.querySelector(".widget-collapsed-title")!.textContent = deckLabel;
      collapsedBar.querySelector(".widget-collapsed-meta")!.textContent = isBrowse
        ? `${vocab.currentIndex || 0}/${vocab.totalCards} · ${card ? card.front : "空"} ▸`
        : (card ? `待学 ${pendingTotal} · 今日 ${vocab.reviewedToday} ▸` : `今日已完成 (${vocab.reviewedToday}) ▸`);
      collapsedBar.onmousedown = event => {
        if (editing) event.preventDefault();
      };
      collapsedBar.onclick = event => {
        event.stopPropagation();
        updateVocabConfig({ collapsed: false });
      };
      collapsedRow.append(collapsedBar);
      if (switchTarget) {
        const swBtn = document.createElement("button");
        swBtn.type = "button";
        swBtn.className = "widget-icon-btn widget-switch-btn";
        swBtn.title = `切换到：${switchTarget.name}`;
        swBtn.setAttribute("aria-label", `切换到 ${switchTarget.name}`);
        swBtn.textContent = "⇄";
        swBtn.disabled = vocabBusy;
        swBtn.onmousedown = event => {
          if (editing) event.preventDefault();
        };
        swBtn.onclick = event => {
          event.stopPropagation();
          switchToNextDeck();
        };
        collapsedRow.append(swBtn);
      }
      const hideBtn = document.createElement("button");
      hideBtn.type = "button";
      hideBtn.className = "widget-icon-btn";
      hideBtn.title = "隐藏第三区（下次可在设置中重新打开）";
      hideBtn.setAttribute("aria-label", "隐藏第三区");
      hideBtn.textContent = "×";
      hideBtn.onmousedown = event => {
        if (editing) event.preventDefault();
      };
      hideBtn.onclick = event => {
        event.stopPropagation();
        updateVocabConfig({ enabled: false });
      };
      collapsedRow.append(hideBtn);
      widgetSlot.append(collapsedRow);
      scheduleFit();
      return;
    }

    const head = document.createElement("div");
    head.className = "widget-head";

    const titleWrap = document.createElement("div");
    titleWrap.className = "widget-title-wrap";
    const badge = document.createElement("span");
    badge.className = "widget-pill";
    badge.textContent = pillChar;
    const deckTitle = document.createElement("span");
    deckTitle.className = "widget-deck-name";
    deckTitle.textContent = deckLabel;
    const counters = document.createElement("span");
    counters.className = "widget-counters";
    counters.textContent = isBrowse
      ? `${vocab.currentIndex || 0}/${vocab.totalCards}`
      : `复 ${vocab.dueCount} · 新 ${vocab.newRemaining} · 今 ${vocab.reviewedToday}`;
    titleWrap.append(badge, deckTitle, counters);

    const actions = document.createElement("div");
    actions.className = "widget-head-actions";
    if (card) {
      if (isBrowse) {
        const prevBtn = document.createElement("button");
        prevBtn.type = "button";
        prevBtn.className = "widget-icon-btn widget-next-btn";
        prevBtn.title = "上一题";
        prevBtn.setAttribute("aria-label", "上一题");
        prevBtn.textContent = "‹ 上题";
        prevBtn.disabled = vocabBusy;
        prevBtn.onmousedown = event => {
          if (editing) event.preventDefault();
        };
        prevBtn.onclick = event => {
          event.stopPropagation();
          runVocabAction(() => invoke<VocabSnapshot>("step_vocab_card", { delta: -1 }));
        };

        const nextBtn = document.createElement("button");
        nextBtn.type = "button";
        nextBtn.className = "widget-icon-btn widget-next-btn";
        nextBtn.title = "下一题";
        nextBtn.setAttribute("aria-label", "下一题");
        nextBtn.textContent = "下题 ›";
        nextBtn.disabled = vocabBusy;
        nextBtn.onmousedown = event => {
          if (editing) event.preventDefault();
        };
        nextBtn.onclick = event => {
          event.stopPropagation();
          runVocabAction(() => invoke<VocabSnapshot>("step_vocab_card", { delta: 1 }));
        };
        actions.append(prevBtn, nextBtn);
      } else {
        const speakBtn = document.createElement("button");
        speakBtn.type = "button";
        speakBtn.className = "widget-icon-btn";
        speakBtn.title = card.hasAudio ? "播放 Anki 音频" : "朗读单词";
        speakBtn.setAttribute("aria-label", "朗读单词");
        speakBtn.textContent = "🔊";
        speakBtn.onmousedown = event => {
          if (editing) event.preventDefault();
        };
        speakBtn.onclick = event => {
          event.stopPropagation();
          void playCardAudio(card);
        };

        const nextBtn = document.createElement("button");
        nextBtn.type = "button";
        nextBtn.className = "widget-icon-btn widget-next-btn";
        nextBtn.title = "切到下一个单词";
        nextBtn.setAttribute("aria-label", "下一个单词");
        nextBtn.textContent = "下一词 ›";
        nextBtn.disabled = vocabBusy;
        nextBtn.onmousedown = event => {
          if (editing) event.preventDefault();
        };
        nextBtn.onclick = event => {
          event.stopPropagation();
          runVocabAction(() => invoke<VocabSnapshot>("skip_vocab_card", { cardId: card.id }));
        };
        actions.append(speakBtn, nextBtn);
      }
    }

    if (switchTarget) {
      const switchBtn = document.createElement("button");
      switchBtn.type = "button";
      switchBtn.className = "widget-icon-btn widget-switch-btn";
      switchBtn.title = `切换到：${switchTarget.name}`;
      switchBtn.setAttribute("aria-label", `切换到 ${switchTarget.name}`);
      switchBtn.textContent = "⇄";
      switchBtn.disabled = vocabBusy;
      switchBtn.onmousedown = event => {
        if (editing) event.preventDefault();
      };
      switchBtn.onclick = event => {
        event.stopPropagation();
        switchToNextDeck();
      };
      actions.append(switchBtn);
    }

    const collapseBtn = document.createElement("button");
    collapseBtn.type = "button";
    collapseBtn.className = "widget-icon-btn";
    collapseBtn.title = "收起扩展区";
    collapseBtn.setAttribute("aria-label", "收起扩展区");
    collapseBtn.textContent = "▾";
    collapseBtn.onmousedown = event => {
      if (editing) event.preventDefault();
    };
    collapseBtn.onclick = event => {
      event.stopPropagation();
      updateVocabConfig({ collapsed: true });
    };

    const settingsBtn = document.createElement("button");
    settingsBtn.type = "button";
    settingsBtn.className = "widget-icon-btn";
    settingsBtn.title = "词库与题库设置…";
    settingsBtn.setAttribute("aria-label", "打开词库与题库设置");
    settingsBtn.textContent = "⚙";
    settingsBtn.onmousedown = event => {
      if (editing) event.preventDefault();
    };
    settingsBtn.onclick = event => {
      event.stopPropagation();
      void invoke("open_panel", { tab: "vocab" }).catch(report);
    };

    const hideBtn = document.createElement("button");
    hideBtn.type = "button";
    hideBtn.className = "widget-icon-btn";
    hideBtn.title = "隐藏第三区（下次可在设置中重新打开）";
    hideBtn.setAttribute("aria-label", "隐藏第三区");
    hideBtn.textContent = "×";
    hideBtn.onmousedown = event => {
      if (editing) event.preventDefault();
    };
    hideBtn.onclick = event => {
      event.stopPropagation();
      updateVocabConfig({ enabled: false });
    };

    actions.append(collapseBtn, settingsBtn, hideBtn);
    head.append(titleWrap, actions);
    widgetSlot.append(head);

    if (!card) {
      const emptyBox = document.createElement("div");
      emptyBox.className = "vocab-done-box";
      const doneText = document.createElement("span");
      doneText.className = "vocab-done-text";
      doneText.textContent = isBrowse
        ? "当前题库为空"
        : (vocab.nextDueInSec
            ? `今日已完成 ${vocab.reviewedToday} 张 · 下次复习约 ${formatWaitSeconds(vocab.nextDueInSec)} 后`
            : `今日已完成 ${vocab.reviewedToday} 张`);
      emptyBox.append(doneText);
      if (!isBrowse) {
        const moreBtn = document.createElement("button");
        moreBtn.type = "button";
        moreBtn.className = "vocab-rate-btn";
        moreBtn.textContent = "再学 5 张";
        moreBtn.disabled = vocabBusy;
        moreBtn.onmousedown = event => {
          if (editing) event.preventDefault();
        };
        moreBtn.onclick = event => {
          event.stopPropagation();
          runVocabAction(() => invoke<VocabSnapshot>("study_more_vocab", { extra: 5 }));
        };
        emptyBox.append(moreBtn);
      }
      widgetSlot.append(emptyBox);
      scheduleFit();
      return;
    }

    const showBody = isBrowse ? browseExpanded : vocabFlipped;
    const cardEl = document.createElement("div");
    cardEl.className = `vocab-card${showBody ? " is-flipped" : ""}${isBrowse ? " is-browse" : ""}`;
    cardEl.title = isBrowse
      ? (browseExpanded ? "点击标题折叠题目内容" : "点击展开题目内容")
      : (vocabFlipped ? "点击收起释义" : "点击查看释义（按住可拖动便签）");

    const frontRow = document.createElement("div");
    frontRow.className = "vocab-front";
    const wordEl = document.createElement("span");
    wordEl.className = "vocab-word";
    wordEl.textContent = card.front;
    frontRow.append(wordEl);

    if (card.phonetic) {
      const phoneticEl = document.createElement("span");
      phoneticEl.className = "vocab-phonetic";
      phoneticEl.textContent = card.phonetic;
      frontRow.append(phoneticEl);
    }

    if (!isBrowse && !vocabFlipped) {
      const flipHint = document.createElement("span");
      flipHint.className = "vocab-flip-hint";
      flipHint.textContent = card.isNew ? "新词 · 点击翻面" : "点击翻面";
      frontRow.append(flipHint);
    }
    cardEl.append(frontRow);

    if (showBody) {
      const backEl = document.createElement("div");
      backEl.className = `vocab-back${isBrowse ? " is-browse" : ""}`;
      const meaningEl = document.createElement("div");
      meaningEl.className = "vocab-meaning";
      meaningEl.textContent = card.back;
      backEl.append(meaningEl);

      if (!isBrowse && vcfg.showExample && card.example) {
        const exampleEl = document.createElement("div");
        exampleEl.className = "vocab-example";
        exampleEl.textContent = card.example;
        backEl.append(exampleEl);
      }
      cardEl.append(backEl);
    }

    if (isBrowse) {
      frontRow.addEventListener("click", event => {
        if (dragMoved) return;
        event.stopPropagation();
        browseExpanded = !browseExpanded;
        renderWidgetSlot();
      });
    } else {
      cardEl.addEventListener("click", event => {
        if (dragMoved) return;
        if (event.target instanceof Element && event.target.closest("button")) return;
        event.stopPropagation();
        vocabFlipped = !vocabFlipped;
        renderWidgetSlot();
      });
    }
    widgetSlot.append(cardEl);

    if (!isBrowse && vocabFlipped) {
      const rateBar = document.createElement("div");
      rateBar.className = "vocab-rate-bar";
      const ratings: Array<{ rating: number; label: string; hint: string; cls: string }> = [
        { rating: 1, label: "重来", hint: card.intervalHints.again, cls: "is-again" },
        { rating: 2, label: "模糊", hint: card.intervalHints.hard, cls: "is-hard" },
        { rating: 3, label: "认识", hint: card.intervalHints.good, cls: "is-good" },
        { rating: 4, label: "简单", hint: card.intervalHints.easy, cls: "is-easy" },
      ];
      for (const item of ratings) {
        const btn = document.createElement("button");
        btn.type = "button";
        btn.className = `vocab-rate-btn ${item.cls}`;
        btn.disabled = vocabBusy;
        btn.innerHTML = `<span class="vocab-rate-label"></span><span class="vocab-rate-hint"></span>`;
        btn.querySelector(".vocab-rate-label")!.textContent = item.label;
        btn.querySelector(".vocab-rate-hint")!.textContent = item.hint;
        btn.onmousedown = event => {
          if (editing) event.preventDefault();
        };
        btn.onclick = event => {
          event.stopPropagation();
          runVocabAction(() => invoke<VocabSnapshot>("review_vocab_card", {
            cardId: card.id,
            rating: item.rating,
          }));
        };
        rateBar.append(btn);
      }

      const skipBtn = document.createElement("button");
      skipBtn.type = "button";
      skipBtn.className = "vocab-skip-btn";
      skipBtn.title = "今天先跳过这张卡，切下一个单词";
      skipBtn.textContent = "下一词";
      skipBtn.disabled = vocabBusy;
      skipBtn.onmousedown = event => {
        if (editing) event.preventDefault();
      };
      skipBtn.onclick = event => {
        event.stopPropagation();
        runVocabAction(() => invoke<VocabSnapshot>("skip_vocab_card", { cardId: card.id }));
      };
      rateBar.append(skipBtn);
      widgetSlot.append(rateBar);
    }

    scheduleFit();
  }

  function formatNoteTime() {
    const now = new Date();
    const hh = String(now.getHours()).padStart(2, "0");
    const mm = String(now.getMinutes()).padStart(2, "0");
    return `${hh}:${mm}`;
  }

  function sanitizeImageAlt(name: string) {
    const cleaned = name.replace(/[\r\n\[\]()]+/g, " ").trim();
    return cleaned || "图片";
  }

  function appendMarkdownImageToSaved(relPath: string, alt: string) {
    const snippet = `![${sanitizeImageAlt(alt)}](${relPath})`;
    if (!saved.trim()) return snippet;
    return saved.endsWith("\n") ? `${saved}${snippet}` : `${saved}\n${snippet}`;
  }

  function ensureImageLoaded(relPath: string) {
    if (imageCache.has(relPath) || loadingImages.has(relPath)) return;
    loadingImages.add(relPath);
    imageErrors.delete(relPath);
    void invoke<string>("read_note_image", { relPath })
      .then(dataUrl => {
        imageCache.set(relPath, dataUrl);
      })
      .catch(error => {
        imageErrors.set(relPath, String(error));
      })
      .finally(() => {
        loadingImages.delete(relPath);
        if (!editing) {
          renderNoteDisplay();
          scheduleFit();
        }
      });
  }

  function toggleInlineImage(key: string, relPath: string) {
    if (expandedImages.has(key)) {
      expandedImages.delete(key);
    } else {
      expandedImages.add(key);
      ensureImageLoaded(relPath);
    }
    renderNoteDisplay();
    scheduleFit();
  }

  function openViewerForImage(relPath: string, title: string) {
    void invoke("open_image_viewer", { relPath, title }).catch(report);
  }

  function renderNoteDisplay() {
    const tokens = parseNoteTokens(saved);
    const hasTrailingNewline = !saved || saved.endsWith("\n");
    const frag = document.createDocumentFragment();
    const validKeys = new Set<string>();

    tokens.forEach((token, idx) => {
      const isLast = idx === tokens.length - 1;
      if (token.type === "text") {
        const span = document.createElement("span");
        span.className = "note-seg";
        span.dataset.start = String(token.start);
        span.textContent = isLast && hasTrailingNewline ? `${token.text}\u200b` : token.text;
        frag.append(span);
        return;
      }

      const key = `${token.start}:${token.relPath}`;
      validKeys.add(key);
      const isExpanded = expandedImages.has(key);

      const wrap = document.createElement("span");
      wrap.className = `note-img-inline${isExpanded ? " is-expanded" : ""}`;
      wrap.dataset.start = String(token.start);
      wrap.dataset.end = String(token.end);

      const chip = document.createElement("button");
      chip.type = "button";
      chip.className = "note-img-chip";
      chip.title = isExpanded ? "点击收起图片" : "点击查看粘贴的图片（默认不主动展示）";
      chip.setAttribute("aria-expanded", String(isExpanded));
      chip.textContent = `🖼 ${token.alt} ${isExpanded ? "▴" : "▾"}`;
      chip.onclick = event => {
        if (dragMoved) return;
        event.stopPropagation();
        toggleInlineImage(key, token.relPath);
      };
      wrap.append(chip);

      if (isExpanded) {
        const preview = document.createElement("span");
        preview.className = "note-img-preview";

        const bar = document.createElement("span");
        bar.className = "note-img-bar";
        const label = document.createElement("span");
        label.className = "note-img-bar-label";
        label.textContent = token.alt;
        const barBtns = document.createElement("span");
        barBtns.className = "note-img-bar-actions";

        const fullBtn = document.createElement("button");
        fullBtn.type = "button";
        fullBtn.className = "note-img-action";
        fullBtn.textContent = "查看大图";
        fullBtn.onclick = event => {
          event.stopPropagation();
          openViewerForImage(token.relPath, token.alt);
        };

        const extBtn = document.createElement("button");
        extBtn.type = "button";
        extBtn.className = "note-img-action";
        extBtn.textContent = "系统打开";
        extBtn.onclick = event => {
          event.stopPropagation();
          void invoke("open_note_image_external", { relPath: token.relPath }).catch(report);
        };

        const closeBtn = document.createElement("button");
        closeBtn.type = "button";
        closeBtn.className = "note-img-action";
        closeBtn.textContent = "收起";
        closeBtn.onclick = event => {
          event.stopPropagation();
          expandedImages.delete(key);
          renderNoteDisplay();
          scheduleFit();
        };

        barBtns.append(fullBtn, extBtn, closeBtn);
        bar.append(label, barBtns);
        preview.append(bar);

        const cached = imageCache.get(token.relPath);
        const err = imageErrors.get(token.relPath);
        if (cached) {
          const img = document.createElement("img");
          img.className = "note-img-thumb";
          img.alt = token.alt;
          img.src = cached;
          img.title = "点击查看大图";
          img.onload = () => {
            if (img.naturalWidth && img.naturalHeight) {
              const prev = imageDims.get(token.relPath);
              if (!prev || prev.w !== img.naturalWidth || prev.h !== img.naturalHeight) {
                imageDims.set(token.relPath, { w: img.naturalWidth, h: img.naturalHeight });
                scheduleFit();
              }
            }
          };
          img.onclick = event => {
            if (dragMoved) return;
            event.stopPropagation();
            openViewerForImage(token.relPath, token.alt);
          };
          preview.append(img);
        } else {
          const statusEl = document.createElement("span");
          statusEl.className = "note-img-status";
          statusEl.textContent = err ? `加载失败：${err}` : "正在加载图片…";
          preview.append(statusEl);
        }
        wrap.append(preview);
      }

      frag.append(wrap);
      if (isLast && hasTrailingNewline) {
        const tail = document.createElement("span");
        tail.className = "note-seg";
        tail.dataset.start = String(token.end);
        tail.textContent = "\u200b";
        frag.append(tail);
      }
    });

    for (const key of Array.from(expandedImages)) {
      if (!validKeys.has(key)) expandedImages.delete(key);
    }
    display.replaceChildren(frag);
  }

  function renderMeasureForView() {
    const tokens = parseNoteTokens(saved);
    const hasTrailingNewline = !saved || saved.endsWith("\n");
    const frag = document.createDocumentFragment();
    const boxWidth = Math.max(120, viewport.width - 36);

    tokens.forEach((token, idx) => {
      const isLast = idx === tokens.length - 1;
      if (token.type === "text") {
        const span = document.createElement("span");
        span.textContent = isLast && hasTrailingNewline ? `${token.text}\u200b` : token.text;
        frag.append(span);
        return;
      }

      const key = `${token.start}:${token.relPath}`;
      const isExpanded = expandedImages.has(key);
      const wrap = document.createElement("span");
      wrap.className = `note-img-inline${isExpanded ? " is-expanded" : ""}`;
      const chip = document.createElement("span");
      chip.className = "note-img-chip";
      chip.textContent = `🖼 ${token.alt} ${isExpanded ? "▴" : "▾"}`;
      wrap.append(chip);

      if (isExpanded) {
        const dims = imageDims.get(token.relPath);
        let bodyHeight = 64;
        if (dims && dims.w > 0 && dims.h > 0) {
          const scaled = Math.round((dims.h * Math.min(dims.w, boxWidth)) / dims.w);
          bodyHeight = Math.max(48, Math.min(220, scaled));
        }
        const placeholder = document.createElement("span");
        placeholder.className = "note-img-preview-placeholder";
        placeholder.style.height = `${bodyHeight + 36}px`;
        wrap.append(placeholder);
      }

      frag.append(wrap);
      if (isLast && hasTrailingNewline) {
        const tail = document.createElement("span");
        tail.textContent = "\u200b";
        frag.append(tail);
      }
    });

    measure.replaceChildren(frag);
  }

  function layout() {
    surface.style.width = `${viewport.width}px`;
    measure.classList.toggle("measure-edit", editing);
    if (editing) {
      measure.textContent = withFinalLine(editor.value);
    } else {
      renderMeasureForView();
    }
    const maxHudPx = Math.max(88, Math.floor((screen.availHeight || 800) * 0.28));
    hud.style.maxHeight = `${maxHudPx}px`;
    const hudHeight = hud.hidden ? 0 : Math.min(hud.scrollHeight, maxHudPx) + 6;
    const widgetRatio = vocab.activeMode === "browse" ? 0.44 : 0.34;
    const widgetFloor = vocab.activeMode === "browse" ? 160 : 110;
    const maxWidgetPx = Math.max(widgetFloor, Math.floor((screen.availHeight || 800) * widgetRatio));
    widgetSlot.style.maxHeight = `${maxWidgetPx}px`;
    const widgetHeight = widgetSlot.hidden ? 0 : Math.min(widgetSlot.scrollHeight, maxWidgetPx) + 6;
    const statusHeight = notices.hidden ? 0 : notices.scrollHeight + 4;
    const height = Math.ceil(measure.getBoundingClientRect().height) + 20 + hudHeight + widgetHeight + statusHeight;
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

    const widgetPt = Math.max(10, Math.round(config.font_size * 0.78));
    widgetSlot.style.fontSize = `${widgetPt}pt`;
    widgetSlot.style.opacity = String(config.opacity);
    widgetSlot.style.setProperty("--widget-stroke", config.outline ? `${Math.max(1.6, widgetPt * 0.12).toFixed(2)}px ${strokeColor}` : "0px transparent");
    widgetSlot.style.setProperty("--widget-divider", isLightText ? "rgba(255, 255, 255, 0.18)" : "rgba(0, 0, 0, 0.18)");
    widgetSlot.style.setProperty("--widget-fg", config.color);
    widgetSlot.style.setProperty("--widget-muted", isLightText ? "rgba(226, 232, 240, 0.8)" : "#475569");
    widgetSlot.style.setProperty("--widget-accent", isLightText ? "#7dd3fc" : "#0369a1");
    widgetSlot.style.setProperty("--widget-pill-bg", isLightText ? "rgba(255, 255, 255, 0.14)" : "rgba(0, 0, 0, 0.1)");
    widgetSlot.style.setProperty("--widget-btn-bg", isLightText ? "rgba(15, 23, 42, 0.42)" : "rgba(255, 255, 255, 0.56)");
    widgetSlot.style.setProperty("--widget-btn-border", isLightText ? "rgba(255, 255, 255, 0.22)" : "rgba(15, 23, 42, 0.2)");
    widgetSlot.classList.toggle("no-outline", !config.outline);

    display.style.setProperty("--img-chip-bg", isLightText ? "rgba(15, 23, 42, 0.56)" : "rgba(255, 255, 255, 0.78)");
    display.style.setProperty("--img-chip-fg", isLightText ? "#e0f2fe" : "#0369a1");
    display.style.setProperty("--img-chip-border", isLightText ? "rgba(125, 211, 252, 0.42)" : "rgba(3, 105, 161, 0.35)");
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
      if (pastingPromise) await pastingPromise;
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
      // Collapse inline previews whenever leaving edit mode so images never display proactively.
      expandedImages.clear();
      renderNoteDisplay();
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
  async function preparePastedImageBytes(file: File): Promise<Uint8Array> {
    const raw = new Uint8Array(await file.arrayBuffer());
    if (file.type === "image/gif") return raw;

    const url = URL.createObjectURL(file);
    try {
      const img = await new Promise<HTMLImageElement>((resolve, reject) => {
        const el = new Image();
        el.onload = () => resolve(el);
        el.onerror = () => reject(new Error("无法解析剪贴板图片"));
        el.src = url;
      });
      const maxEdge = 1920;
      const tooBigDims = img.naturalWidth > maxEdge || img.naturalHeight > maxEdge;
      const tooLargeBytes = raw.byteLength > 1_500_000;
      if (!tooBigDims && !tooLargeBytes) {
        return raw;
      }
      const scale = tooBigDims ? maxEdge / Math.max(img.naturalWidth, img.naturalHeight) : 1;
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(img.naturalWidth * scale));
      canvas.height = Math.max(1, Math.round(img.naturalHeight * scale));
      const ctx = canvas.getContext("2d");
      if (!ctx) return raw;
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
      const encoded = await new Promise<Blob | null>(resolve =>
        canvas.toBlob(resolve, "image/png"),
      );
      if (!encoded) return raw;
      const encodedBytes = new Uint8Array(await encoded.arrayBuffer());
      return encodedBytes.byteLength < raw.byteLength || tooBigDims ? encodedBytes : raw;
    } catch {
      return raw;
    } finally {
      URL.revokeObjectURL(url);
    }
  }

  editor.addEventListener("paste", event => {
    const items = Array.from(event.clipboardData?.items ?? []);
    const imageItem = items.find(item => item.kind === "file" && item.type.startsWith("image/"));
    if (!imageItem) return;
    const file = imageItem.getAsFile();
    if (!file) return;

    event.preventDefault();
    const selStart = editor.selectionStart ?? editor.value.length;
    const selEnd = editor.selectionEnd ?? selStart;
    const task = (async () => {
      try {
        const bytes = await preparePastedImageBytes(file);
        const attachment = await invoke<SavedAttachment>("save_pasted_image", {
          bytes: Array.from(bytes),
        });
        const label = `图片 ${formatNoteTime()}`;
        const tag = `![${label}](${attachment.relPath})`;
        const cur = editor.value;
        const head = cur.slice(0, selStart);
        const tail = cur.slice(selEnd);
        const needLeadingNl = head.length > 0 && !head.endsWith("\n");
        const needTrailingNl = tail.length > 0 && !tail.startsWith("\n");
        const inserted = `${needLeadingNl ? "\n" : ""}${tag}${needTrailingNl ? "\n" : ""}`;
        editor.value = `${head}${inserted}${tail}`;
        const nextCaret = head.length + inserted.length;
        if (document.activeElement === editor) {
          editor.setSelectionRange(nextCaret, nextCaret);
        }
        message("action", "");
        scheduleFit();
      } catch (error) {
        report(`粘贴图片失败：${String(error)}`);
      }
    })();
    pastingPromise = task.finally(() => {
      if (pastingPromise === task) pastingPromise = undefined;
    });
  });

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
    dragMoved = false;
    const target = event.target;
    const inWidget = target instanceof Node && widgetSlot.contains(target);
    const inNoteInteractive = target instanceof Element && Boolean(target.closest(".note-img-chip, .note-img-bar, .note-img-thumb, .note-img-preview button"));
    const isInteractiveButton = target instanceof Element && (hud.contains(target) || inWidget) && Boolean(target.closest("button"));
    if (target instanceof Node && (notices.contains(target) || isInteractiveButton || inNoteInteractive)) {
      if (editing) event.preventDefault();
      return;
    }
    if (editing || event.button !== 0) return;
    press = { x: event.screenX, y: event.screenY };
    // Avoid capturing pointer on widgetSlot so card click events reach cardEl reliably in WebView2.
    if (!inWidget) {
      surface.setPointerCapture(event.pointerId);
    }
  });
  window.addEventListener("pointermove", event => {
    if (!press || !(event.buttons & 1)) return;
    if (Math.hypot(event.screenX - press.x, event.screenY - press.y) < 4) return;
    dragMoved = true;
    press = undefined;
    if (surface.hasPointerCapture(event.pointerId)) surface.releasePointerCapture(event.pointerId);
    void win.startDragging().catch(report);
  });
  window.addEventListener("pointerup", () => { press = undefined; });
  window.addEventListener("pointercancel", () => { press = undefined; });
  function caretOffsetFromPoint(x: number, y: number) {
    const caret = document.caretPositionFromPoint?.(x, y);
    const range = document.caretRangeFromPoint?.(x, y);
    const node = caret?.offsetNode ?? range?.startContainer ?? null;
    const localOffset = caret ? caret.offset : range ? range.startOffset : 0;
    const seg = node?.parentElement?.closest<HTMLElement>(".note-seg");
    if (seg?.dataset.start) {
      const base = Number(seg.dataset.start);
      if (Number.isFinite(base)) {
        return Math.min(base + localOffset, saved.length);
      }
    }
    return saved.length;
  }

  surface.addEventListener("dblclick", event => {
    if (
      event.button !== 0 ||
      editing ||
      (event.target instanceof Element &&
        (notices.contains(event.target) ||
          hud.contains(event.target) ||
          widgetSlot.contains(event.target) ||
          Boolean(event.target.closest(".note-img-inline"))))
    ) {
      return;
    }
    const rect = display.getBoundingClientRect();
    const x = Math.max(rect.left + 1, Math.min(event.clientX, rect.right - 1));
    const y = Math.max(rect.top + 1, Math.min(event.clientY, rect.bottom - 1));
    showEditor(caretOffsetFromPoint(x, y));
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
    {
      id: "insert-image",
      text: "插入图片…",
      action: () => {
        void (async () => {
          const picked = await invoke<SavedAttachment | null>("pick_and_save_image");
          if (!picked) return;
          const nextText = appendMarkdownImageToSaved(picked.relPath, `图片 ${formatNoteTime()}`);
          const warningText = await invoke<string | null>("save_note", { text: nextText });
          saved = nextText;
          message("history", warningText ? `正文已保存。记录变更失败。${warningText}` : "");
          renderNoteDisplay();
          scheduleFit();
        })().catch(report);
      },
    },
    hide,
    { item: "Separator" },
    { id: "style", text: "文字样式…", action: panel("style") },
    { id: "hotkey", text: "快捷键设置…", action: panel("hotkey") },
    { id: "history", text: "查看变更记录…", action: panel("history") },
    { id: "vocab", text: "词库与题库设置…", action: panel("vocab") },
    { id: "data", text: "数据与迁移…", action: panel("data") },
    { id: "update", text: "检查更新…", action: panel("update") },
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
  await win.listen<WidgetsConfig>("widgets-changed", ({ payload }) => {
    widgets = payload;
    renderWidgetSlot();
  });
  await win.listen<UpdateInfo>("update-available", ({ payload }) => {
    updateInfo = payload;
    if (payload.hasUpdate && payload.latestVersion !== updateConfig.skippedVersion) {
      updateDismissed = false;
    }
    renderUpdateBanner();
  });
  await win.listen<UpdateProgress>("update-progress", ({ payload }) => {
    updateProgress = payload;
    renderUpdateBanner();
  });
  await win.listen<UpdateConfig>("update-config-changed", ({ payload }) => {
    updateConfig = payload;
    renderUpdateBanner();
  });
  await win.listen<VocabSnapshot>("vocab-changed", ({ payload }) => {
    vocab = payload;
    renderWidgetSlot();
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
  renderNoteDisplay();
  applyAppearance();
  renderHud(statuses);
  renderWidgetSlot();
  renderUpdateBanner();
  if (state.warning) message("migration", state.warning);
  if (state.historyWarning) message("history", `变更记录暂不可用。${state.historyWarning}`);
  if (!state.shortcutOk) message("shortcut", `${shortcutLabel(state.shortcut)} 注册失败，请在快捷键设置中更换组合键。`);
  await fit();
  await invoke("note_ready");
}
