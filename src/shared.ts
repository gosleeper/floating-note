import { invoke } from "@tauri-apps/api/core";

export interface Appearance {
  font_size: number;
  width: number;
  color: string;
  opacity: number;
  outline: boolean;
}

export type AgentState = "running" | "waiting" | "done" | "error";

export interface AgentStatus {
  id: string;
  agent: string;
  state: AgentState;
  summary: string;
  updatedAt: number;
  ttlSec: number;
  expired: boolean;
}

export interface StatusHudConfig {
  enabled: boolean;
  defaultTtlSec: number;
  hideExpired: boolean;
  pulseOnChange: boolean;
}

export interface VocabWidgetConfig {
  enabled: boolean;
  collapsed: boolean;
  autoShowOnAgentRunning: boolean;
  dailyNewLimit: number;
  showExample: boolean;
  autoPlayAudio: boolean;
}

export interface WidgetsConfig {
  activeWidget: string | null;
  vocab: VocabWidgetConfig;
}

export interface IntervalHints {
  again: string;
  hard: string;
  good: string;
  easy: string;
}

export interface VocabCardView {
  id: string;
  deckId: string;
  front: string;
  phonetic: string | null;
  back: string;
  example: string | null;
  hasAudio: boolean;
  isNew: boolean;
  intervalHints: IntervalHints;
}

export type DeckMode = "flashcard" | "browse";

export interface VocabDeckSummary {
  id: string;
  name: string;
  sourceFormat: string;
  mode?: DeckMode;
  totalCards: number;
  dueCount: number;
  newCount: number;
  masteredCount: number;
}

export interface VocabSnapshot {
  decks: VocabDeckSummary[];
  activeDeckId: string | null;
  activeDeckName: string | null;
  activeMode?: DeckMode;
  currentIndex?: number;
  currentCard: VocabCardView | null;
  dueCount: number;
  newRemaining: number;
  reviewedToday: number;
  totalCards: number;
  nextDueInSec: number | null;
}

export interface FieldMapping {
  front: number;
  phonetic: number | null;
  back: number;
  example: number | null;
}

export interface VocabImportPreview {
  sourcePath: string;
  format: string;
  suggestedDeckName: string;
  totalNotes: number;
  fieldNames: string[];
  suggestedMapping: FieldMapping;
  sampleRows: string[][];
  audioCount: number;
}

export interface UpdateConfig {
  autoCheck: boolean;
  skippedVersion: string | null;
}

export interface UpdateInfo {
  currentVersion: string;
  latestVersion: string;
  tagName: string;
  hasUpdate: boolean;
  releaseName: string;
  releaseNotes: string;
  releaseUrl: string;
  publishedAt: string | null;
  assetName: string | null;
  assetUrl: string | null;
  assetSize: number | null;
  assetSha256: string | null;
  installKind: string;
  canOnlineUpdate: boolean;
  checkedAt: number;
}

export interface UpdateProgress {
  stage: "downloading" | "verifying" | "installing" | "completed" | "error";
  downloaded: number;
  total: number | null;
  percent: number | null;
  message: string;
}

export interface NoteState {
  text: string;
  config: Appearance;
  shortcut: string;
  defaultShortcut: string;
  shortcutOk: boolean;
  dataDir: string;
  warning: string | null;
  historyWarning: string | null;
  statuses: AgentStatus[];
  statusHud: StatusHudConfig;
  widgets: WidgetsConfig;
  vocab: VocabSnapshot;
  appVersion: string;
  updateConfig: UpdateConfig;
  updateInfo: UpdateInfo | null;
}

export interface SavedAttachment {
  relPath: string;
  fileName: string;
  mime: string;
  size: number;
}

export interface AttachmentStats {
  totalFiles: number;
  totalBytes: number;
  referencedFiles: number;
  unreferencedFiles: number;
  unreferencedBytes: number;
}

export interface CleanupResult {
  removedFiles: number;
  freedBytes: number;
  stats: AttachmentStats;
}

export type NoteToken =
  | { type: "text"; text: string; start: number; end: number }
  | { type: "image"; alt: string; relPath: string; start: number; end: number };

const NOTE_IMAGE_PATTERN = /!\[([^\]]*)\]\((attachments\/[a-f0-9]{8,64}\.(?:png|jpg|jpeg|webp|gif))\)/gi;

export function parseNoteTokens(text: string): NoteToken[] {
  const tokens: NoteToken[] = [];
  NOTE_IMAGE_PATTERN.lastIndex = 0;
  let cursor = 0;
  let match: RegExpExecArray | null;
  while ((match = NOTE_IMAGE_PATTERN.exec(text)) !== null) {
    if (match.index > cursor) {
      tokens.push({
        type: "text",
        text: text.slice(cursor, match.index),
        start: cursor,
        end: match.index,
      });
    }
    const start = match.index;
    const end = start + match[0].length;
    tokens.push({
      type: "image",
      alt: match[1].trim() || "图片",
      relPath: match[2],
      start,
      end,
    });
    cursor = end;
  }
  if (cursor < text.length || !tokens.length) {
    tokens.push({
      type: "text",
      text: text.slice(cursor),
      start: cursor,
      end: text.length,
    });
  }
  return tokens;
}

export const loadState = () => invoke<NoteState>("load_state");
export const isMac = /mac/i.test(navigator.platform);

export function element<T extends HTMLElement>(id: string): T {
  const node = document.getElementById(id);
  if (!node) throw new Error(`找不到界面元素 ${id}`);
  return node as T;
}

export function paintText(node: HTMLElement, config: Appearance) {
  const [r, g, b] = config.color.slice(1).match(/../g)!.map(s => parseInt(s, 16));
  const outline = 0.299 * r + 0.587 * g + 0.114 * b > 140 ? "#000" : "#fff";
  node.style.color = config.color;
  node.style.fontSize = `${config.font_size}pt`;
  node.style.opacity = String(config.opacity);
  node.style.webkitTextStroke = config.outline ? `${Math.max(2, config.font_size * 0.12)}px ${outline}` : "";
}

export function shortcutLabel(shortcut: string) {
  return shortcut.split("+").map(part => {
    const key = part.trim();
    if (/^(super|meta|win|cmd|command)$/i.test(key)) return isMac ? "Cmd" : "Win";
    if (/^(alt|option)$/i.test(key)) return isMac ? "Option" : "Alt";
    if (/^(control|ctrl)$/i.test(key)) return "Ctrl";
    if (/^shift$/i.test(key)) return "Shift";
    if (/^Key[A-Z]$/i.test(key)) return key.slice(3).toUpperCase();
    return key.replace(/^Digit(\d)$/i, "$1").replace(/^Arrow/, "");
  }).join("+");
}
