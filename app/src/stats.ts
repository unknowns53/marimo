import { formatDuration } from "./format";
import { t } from "./i18n";
import type { Provider, Snapshot, Status } from "./types";

/** marimo-core の stats::StatEvent を serde で直列化した形。 */
export type StatEvent = { t: number; p: Provider; s: string } & (
  | { e: "prompt"; r?: string }
  | { e: "status"; from: Status; to: Status; r?: string }
  | { e: "tool"; name: string; cmd?: string }
  | { e: "agent" }
  | { e: "compact" }
);

export type StatsRange = "today" | "week" | "month";

export const STATS_RANGES: readonly StatsRange[] = ["today", "week", "month"];

const DAY_MS = 24 * 60 * 60 * 1000;

/** 範囲の始まりの地方時の 0 時。週は今日を含む 7 日、月は 30 日にする。 */
export function rangeStart(range: StatsRange, now: number): number {
  const days = { today: 1, week: 7, month: 30 }[range];
  const d = new Date(now);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() - (days - 1)).getTime();
}

/**
 * 範囲の始まりより前に始まったターンを範囲の中で数えるため、記録はこれだけ前から読む。
 * これより長く続いたターンは、範囲の中の分だけでなく、範囲より前の分も失う。
 */
export const LOOKBACK_MS = DAY_MS;

/** 記録が残っている最も古い日。ファイルは UTC の日付で RETENTION_DAYS（32 日）残るので、地方時との差を見込む。 */
const KEPT_DAYS = 31;

const dateKey = (ms: number) => {
  const d = new Date(ms);
  return `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
};

const dayStart = (ms: number, offset = 0) => {
  const d = new Date(ms);
  return new Date(d.getFullYear(), d.getMonth(), d.getDate() + offset).getTime();
};

/** 累計のために集計し直す範囲の始まり。保存した最後の日の翌日からで、記録が残っていない日は遡らない。 */
export function totalFrom(saved: Readonly<Record<string, number>>, now: number): number {
  const oldest = dayStart(now, -(KEPT_DAYS - 1));
  const last = Object.keys(saved).sort().at(-1);
  if (!last) return oldest;
  const [y, m, d] = last.split("-").map(Number);
  return Math.max(oldest, new Date(y, m - 1, d + 1).getTime());
}

/**
 * 保存した日ごとの合計と、totalFrom から集計し直した日ごとの値を足して累計にする。
 * 一昨日より前の日は、日をまたいだターンの終わりの記録も届いているものとして確定させ、fresh に返す。
 */
export function activeTotal(
  saved: Readonly<Record<string, number>>,
  days: readonly { start: number; ms: number }[],
  now: number,
): { totalMs: number; fresh: Record<string, number> } {
  const settled = dayStart(now, -1);
  const fresh: Record<string, number> = {};
  let recent = 0;
  for (const { start, ms } of days) {
    const key = dateKey(start);
    if (key in saved) continue;
    if (start < settled) fresh[key] = ms;
    else recent += ms;
  }
  const totalMs = [...Object.values(saved), ...Object.values(fresh)].reduce((a, b) => a + b, recent);
  return { totalMs, fresh };
}

export interface StatsSummary {
  /** 範囲の中でプロンプトを受けたか、作業中か確認待ちだったセッションの数。 */
  sessions: number;
  turns: number;
  /** 作業中の時間を、並行したセッションの分も足した合計。確認待ちの時間は waitMs に分ける。 */
  busyMs: number;
  /** どれかのセッションが作業中だった時間。 */
  activeMs: number;
  /** ターンの中の作業中の時間の最大。確認待ちを挟んでも一つのターンとして足す。 */
  longestMs: number;
  waits: number;
  waitMs: number;
  errors: number;
  agents: number;
  compactions: number;
  /** 多い順。シェルのコマンドは「Bash: git」のようにコマンドの名前ごとに分ける。 */
  tools: [string, number][];
  /** 地方時の時ごとの activeMs。 */
  hours: number[];
  /** 範囲の日ごとの activeMs。古い日から。 */
  days: { start: number; ms: number }[];
  /** busyMs の内訳。多い順。 */
  providers: [Provider, number][];
  repos: [string, number][];
}

type Interval = [number, number];

const busy = (s: Status) => s === "working" || s === "waiting";

/**
 * 記録を [from, now] の範囲で集計する。時間は作業中の区間だけを数え、確認待ちの区間は waitMs に分ける。
 * live は今作業中か確認待ちのセッションのキー（`${p}:${s}`）で、
 * 終わりの記録がまだ無い区間を今まで続いているものとして数える。live に無いのに終わりの記録が無い区間は、
 * marimo が終わりを書けなかったものなので、そのセッションの最後の記録で閉じる。
 * 記録を始める前から作業中だったセッションには作業中になった記録が無いので、ツールの呼び出しか、作業中から
 * 抜けた記録を見た時点で、そのセッションの最初の記録から作業中だったとみなす。ツールを呼ぶ間は確認待ちでなければ作業中である。
 * 状態の記録を一度でも見たセッションにはこの見なしを当てない。完了から PreToolUse で作業中に戻るときは、同じ時刻の
 * ツールの記録が状態の記録より先に並ぶので、当てると完了していた間まで作業中として数えてしまう。
 */
export function summarize(events: StatEvent[], from: number, now: number, live: ReadonlySet<string>): StatsSummary {
  const sorted = [...events].sort((a, b) => a.t - b.t);
  const inRange = (t: number) => t >= from && t <= now;
  const busySpans: { key: string; p: Provider; span: Interval }[] = [];
  const waitSpans: { key: string; span: Interval }[] = [];
  const turnSpans: { ms: number; end: number }[] = [];
  const open = new Map<
    string,
    { busy?: number; wait?: number; turn: number; first: number; last: number; p: Provider; status?: Status }
  >();
  const closeBusy = (key: string, o: { busy?: number; turn: number; p: Provider }, end: number) => {
    if (o.busy === undefined) return;
    busySpans.push({ key, p: o.p, span: [o.busy, end] });
    o.turn += end - o.busy;
    o.busy = undefined;
  };
  const endTurn = (o: { turn: number }, end: number) => {
    if (o.turn > 0) turnSpans.push({ ms: o.turn, end });
    o.turn = 0;
  };
  const repoOf = new Map<string, string>();
  const counted = new Set<string>();
  const tools = new Map<string, number>();
  let turns = 0;
  let waits = 0;
  let errors = 0;
  let agents = 0;
  let compactions = 0;

  for (const ev of sorted) {
    const key = `${ev.p}:${ev.s}`;
    const o = open.get(key) ?? { turn: 0, first: ev.t, last: ev.t, p: ev.p };
    open.set(key, o);
    o.last = ev.t;
    if ((ev.e === "prompt" || ev.e === "status") && ev.r) repoOf.set(key, ev.r);
    const here = inRange(ev.t);
    switch (ev.e) {
      case "prompt":
        if (here) {
          turns++;
          counted.add(key);
        }
        break;
      case "tool":
        if (here) {
          const name = ev.cmd ? `${ev.name}: ${ev.cmd}` : ev.name;
          tools.set(name, (tools.get(name) ?? 0) + 1);
        }
        if (o.status !== "waiting") o.busy ??= o.status ? ev.t : o.first;
        break;
      case "agent":
        if (here) agents++;
        break;
      case "compact":
        if (here) compactions++;
        break;
      case "status":
        if (ev.from === "working" && o.busy === undefined) o.busy = o.status ? ev.t : o.first;
        o.status = ev.to;
        if (ev.to === "working") o.busy ??= ev.t;
        else closeBusy(key, o, ev.t);
        if (!busy(ev.to)) endTurn(o, ev.t);
        if (ev.to === "waiting" && o.wait === undefined) {
          o.wait = ev.t;
          if (here) waits++;
        }
        if (ev.to !== "waiting" && o.wait !== undefined) {
          waitSpans.push({ key, span: [o.wait, ev.t] });
          o.wait = undefined;
        }
        if (ev.to === "error" && here) errors++;
        break;
    }
  }
  for (const [key, o] of open) {
    const end = live.has(key) ? now : o.last;
    closeBusy(key, o, end);
    endTurn(o, end);
    if (o.wait !== undefined) waitSpans.push({ key, span: [o.wait, end] });
  }

  const clip = ([a, b]: Interval): Interval | null => {
    const lo = Math.max(a, from);
    const hi = Math.min(b, now);
    return hi > lo ? [lo, hi] : null;
  };
  const providers = new Map<Provider, number>();
  const repos = new Map<string, number>();
  const clipped: Interval[] = [];
  let busyMs = 0;
  for (const { key, p, span } of busySpans) {
    const c = clip(span);
    if (!c) continue;
    const ms = c[1] - c[0];
    clipped.push(c);
    counted.add(key);
    busyMs += ms;
    providers.set(p, (providers.get(p) ?? 0) + ms);
    const repo = repoOf.get(key);
    if (repo) repos.set(repo, (repos.get(repo) ?? 0) + ms);
  }
  let waitMs = 0;
  for (const { key, span } of waitSpans) {
    const c = clip(span);
    if (!c) continue;
    counted.add(key);
    waitMs += c[1] - c[0];
  }
  const longestMs = Math.max(0, ...turnSpans.filter(({ end }) => end > from).map(({ ms }) => ms));

  const union = mergeIntervals(clipped);
  const hours = Array.from({ length: 24 }, () => 0);
  const days = dayStarts(from, now).map((start) => ({ start, ms: 0 }));
  for (const [a, b] of union) {
    for (let t = a; t < b; ) {
      const d = new Date(t);
      const next = Math.min(b, new Date(d.getFullYear(), d.getMonth(), d.getDate(), d.getHours() + 1).getTime());
      hours[d.getHours()] += next - t;
      let day = days.length - 1;
      while (day > 0 && days[day].start > t) day--;
      if (days[day]) days[day].ms += next - t;
      t = next;
    }
  }

  const desc = <K>(m: Map<K, number>): [K, number][] => [...m].sort((a, b) => b[1] - a[1]);
  return {
    sessions: counted.size,
    turns,
    busyMs,
    activeMs: union.reduce((sum, [a, b]) => sum + b - a, 0),
    longestMs,
    waits,
    waitMs,
    errors,
    agents,
    compactions,
    tools: desc(tools),
    hours,
    days,
    providers: desc(providers),
    repos: desc(repos),
  };
}

function mergeIntervals(spans: Interval[]): Interval[] {
  const out: Interval[] = [];
  for (const [a, b] of [...spans].sort((x, y) => x[0] - y[0])) {
    const last = out.at(-1);
    if (last && a <= last[1]) last[1] = Math.max(last[1], b);
    else out.push([a, b]);
  }
  return out;
}

// 夏時間で一日の長さが変わっても日付で区切れるよう、0 時を Date で作る。
function dayStarts(from: number, now: number): number[] {
  const out: number[] = [];
  const d = new Date(from);
  for (let i = 0; ; i++) {
    const start = new Date(d.getFullYear(), d.getMonth(), d.getDate() + i).getTime();
    if (start > now) return out;
    out.push(start);
  }
}

/** 作業中か確認待ちのセッションのキー。summarize の live に渡す。 */
export function liveKeys(snapshot: Snapshot | null): Set<string> {
  return new Set(
    (snapshot?.sessions ?? []).filter((s) => busy(s.status)).map((s) => `${s.provider ?? "claude"}:${s.session_id}`),
  );
}

/** トレイのメニューに出す今日の要約。記録が無ければ null。 */
export function traySummary(s: StatsSummary): string | null {
  if (s.turns === 0 && s.activeMs === 0) return null;
  const time = formatDuration(s.activeMs);
  return t(`今日 ${s.turns} ターン、${time}`, `Today: ${s.turns} turns, ${time}`);
}
