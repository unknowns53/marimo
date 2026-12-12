import { invoke } from "@tauri-apps/api/core";

import { syncActiveTotal } from "./activeDays";
import { formatDuration, PROVIDER_NAME } from "./format";
import { t } from "./i18n";
import { marimoSvg } from "./marimoBall";
import { LOOKBACK_MS, liveKeys, rangeStart, STATS_RANGES, summarize, type StatEvent, type StatsRange, type StatsSummary } from "./stats";
import type { Snapshot } from "./types";

const REFRESH_MS = 60_000;

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;

let range: StatsRange = "today";
let shown = false;
let timer: ReturnType<typeof setInterval> | undefined;
let last: StatsSummary | null = null;
let totalMs: number | null = null;
// 期間を続けて切り替えると、長い期間の応答が後から届くことがある。最後に出した要求の応答だけを描く。
let loadSeq = 0;

/** 設定のウィンドウの統計の欄。開いている間は 1 分ごとに読み直す。 */
export function bindStats(): void {
  for (const input of document.querySelectorAll<HTMLInputElement>("input[name=stats_range]")) {
    input.addEventListener("change", () => {
      range = STATS_RANGES.find((r) => r === input.value) ?? "today";
      void load();
    });
  }
}

export function setStatsShown(next: boolean): void {
  if (next === shown) return;
  shown = next;
  clearInterval(timer);
  timer = undefined;
  if (!shown) return;
  void load();
  void loadTotal();
  timer = setInterval(() => void load(), REFRESH_MS);
}

/** 言語を切り替えたときに、読み直さずに描き直す。 */
export function renderStatsAgain(): void {
  if (last) render(last);
  if (totalMs !== null) renderTotal(totalMs);
}

async function loadTotal(): Promise<void> {
  try {
    const snapshot = await invoke<Snapshot>("get_snapshot").catch(() => null);
    totalMs = await syncActiveTotal(liveKeys(snapshot));
    renderTotal(totalMs);
  } catch (e) {
    console.error("stats total", e);
  }
}

function renderTotal(ms: number): void {
  $("stats-marimo").hidden = false;
  $("stats-marimo-art").innerHTML = marimoSvg(ms / 3_600_000);
  const hours = Math.floor(ms / 3_600_000);
  const caption = $("stats-marimo-total");
  const total = hours > 0 ? t(`${hours}時間`, `${hours}h`) : formatDuration(ms);
  caption.textContent = t(`累計 ${total}`, `${total} total`);
  caption.title = t(`記録を始めてからの動いていた時間 ${formatDuration(ms)}`, `Active time since recording began: ${formatDuration(ms)}`);
}

async function load(): Promise<void> {
  const seq = ++loadSeq;
  const now = Date.now();
  const from = rangeStart(range, now);
  try {
    const [events, snapshot] = await Promise.all([
      invoke<StatEvent[]>("get_stats", { sinceMs: from - LOOKBACK_MS }),
      invoke<Snapshot>("get_snapshot").catch(() => null),
    ]);
    if (seq !== loadSeq || !shown) return;
    last = summarize(events, from, now, liveKeys(snapshot));
    render(last);
  } catch (e) {
    console.error("stats", e);
  }
}

function render(s: StatsSummary): void {
  const empty =
    s.sessions === 0 &&
    s.turns === 0 &&
    s.busyMs === 0 &&
    s.waits === 0 &&
    s.waitMs === 0 &&
    s.errors === 0 &&
    s.agents === 0 &&
    s.compactions === 0 &&
    s.tools.length === 0;
  $("stats-empty").hidden = !empty;
  $("stats-body").hidden = empty;
  if (empty) return;

  const times = (n: number) => t(`${n}回`, `${n}`);
  const rows: [string, string][] = [
    [t("セッション", "Sessions"), String(s.sessions)],
    [t("ターン", "Turns"), String(s.turns)],
    [t("動いていた時間", "Active time"), formatDuration(s.activeMs)],
    [t("セッションごとの合計", "Sum over sessions"), formatDuration(s.busyMs)],
    [t("最も長いターン", "Longest turn"), formatDuration(s.longestMs)],
    [
      t("確認待ち", "Waiting for you"),
      t(`${s.waits}回（計 ${formatDuration(s.waitMs)}）`, `${s.waits} (${formatDuration(s.waitMs)} total)`),
    ],
    [t("エラー", "Errors"), times(s.errors)],
    [t("サブエージェント", "Subagents"), times(s.agents)],
    ["compaction", times(s.compactions)],
  ];
  $("stats-numbers").replaceChildren(
    ...rows.flatMap(([k, v]) => [el("dt", k), el("dd", v)]),
  );

  columns(
    $("stats-hours"),
    s.hours.map((ms, h) => ({
      ms,
      label: h % 6 === 0 ? String(h) : "",
      tip: t(`${h}時台 ${formatDuration(ms)}`, `${h}:00 ${formatDuration(ms)}`),
    })),
  );
  const multiDay = s.days.length > 1;
  $("stats-days-group").hidden = !multiDay;
  if (multiDay) {
    const every = s.days.length > 7 ? 5 : 1;
    columns(
      $("stats-days"),
      s.days.map(({ start, ms }, i) => {
        const d = new Date(start);
        const date = `${d.getMonth() + 1}/${d.getDate()}`;
        return { ms, label: (s.days.length - 1 - i) % every === 0 ? date : "", tip: `${date} ${formatDuration(ms)}` };
      }),
    );
  }

  bars($("stats-tools"), s.tools.map(([name, n]) => ({ name, value: n, text: String(n) })));
  bars(
    $("stats-providers"),
    s.providers.map(([p, ms]) => ({ name: PROVIDER_NAME[p] ?? p, value: ms, text: formatDuration(ms) })),
  );
  bars($("stats-repos"), s.repos.map(([name, ms]) => ({ name, value: ms, text: formatDuration(ms) })));
  for (const id of ["stats-tools", "stats-providers", "stats-repos"]) {
    $(`${id}-group`).hidden = $(id).childElementCount === 0;
  }
}

function el(tag: string, text: string, className?: string): HTMLElement {
  const node = document.createElement(tag);
  node.textContent = text;
  if (className) node.className = className;
  return node;
}

function columns(root: HTMLElement, items: { ms: number; label: string; tip: string }[]): void {
  const max = Math.max(1, ...items.map((i) => i.ms));
  root.style.setProperty("--count", String(items.length));
  root.replaceChildren(
    ...items.map(({ ms, label, tip }) => {
      const col = el("div", "", "col");
      col.title = tip;
      const bar = el("div", "", "bar");
      bar.style.height = `${(ms / max) * 100}%`;
      col.append(el("div", "", "slot"), el("span", label, "tick"));
      col.firstElementChild?.append(bar);
      return col;
    }),
  );
}

function bars(root: HTMLElement, items: { name: string; value: number; text: string }[]): void {
  const max = Math.max(1, ...items.map((i) => i.value));
  root.replaceChildren(
    ...items.map(({ name, value, text }) => {
      const row = el("div", "", "row");
      const track = el("div", "", "track");
      const bar = el("div", "", "bar");
      bar.style.width = `${(value / max) * 100}%`;
      track.append(bar);
      const label = el("span", name, "name");
      label.title = name;
      row.append(label, track, el("span", text, "value"));
      return row;
    }),
  );
}
