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

export interface VocabDeckSummary {
  id: string;
  name: string;
  sourceFormat: string;
  totalCards: number;
  dueCount: number;
  newCount: number;
  masteredCount: number;
}

export interface VocabSnapshot {
  decks: VocabDeckSummary[];
  activeDeckId: string | null;
  activeDeckName: string | null;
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
