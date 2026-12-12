import { formatClock, formatDateTime } from "./format";
import { t } from "./i18n";
import type { CodexRateLimits, LimitTool, RateLimits } from "./types";

// statusLine はアシスタントの応答ごとに走り、Codex の値も応答ごとに rollout へ書かれるので、
// これより古い値はローカルの作業が止まっている間に実際の値から離れている可能性が高い。
// Antigravity の値は再取得のときにしか届かないが、同じ基準で薄くする。
export const RATE_STALE_MS = 30 * 60 * 1000;

export interface LimitReset {
  label: string | null;
  /** リセット時刻（Unix 秒）。 */
  at: number;
}

export interface LimitGroup {
  provider: LimitTool;
  text: string;
  /** 表示中の各ウィンドウの使用率（%）。text と同じ順に並べ、パネルではバーで示し、数値を常に出す設定のときは数字も添える。 */
  used: number[];
  /** 値が最後に届いた時刻（Unix ミリ秒）。Codex では rollout の行の時刻を使う。 */
  updatedAt: number;
  stale: boolean;
  /** 表示中の各ウィンドウのリセット時刻。ツールチップで示す。 */
  resets: LimitReset[];
  /** 各ウィンドウのリセット時の使用率の見込み。used と同じ順に並べ、見込みを出せないウィンドウは null にする。 */
  projections: (LimitProjection | null)[];
}

export interface LimitProjection {
  label: string | null;
  /** ウィンドウの始まりから値が届いた時点までと同じ速さで使い続けたときの、リセット時の使用率（%）。 */
  percent: number;
  /** 同じ速さで 100% に達する時刻（Unix 秒）。リセットまでに達しないときと、すでに達しているときは null。 */
  fullAt: number | null;
}

export interface LimitLine {
  groups: LimitGroup[];
  /** Claude Code 以外の値があるときだけ、どのツールの値かをアイコンで示す。無ければ以前のバージョンと同じ見た目にする。 */
  marked: boolean;
}

/** Codex のウィンドウの長さを 5h や 7d のような短い名前にする。長さが分からないウィンドウには名前を付けない。 */
export function windowLabel(minutes: number | null): string | null {
  if (minutes == null || minutes <= 0) return null;
  if (minutes % 1440 === 0) return `${minutes / 1440}d`;
  if (minutes % 60 === 0) return `${minutes / 60}h`;
  return `${minutes}m`;
}

// リセット時刻を過ぎたウィンドウの値はもう意味を持たないので出さない。
function live(resetsAt: number | null, now: number): boolean {
  return resetsAt == null || resetsAt * 1000 > now;
}

// ウィンドウの始まった直後は、少し使っただけで見込みが何倍にも跳ねるので、1 割が過ぎるまでは出さない。
const PROJECTION_MIN_ELAPSED = 0.1;

/**
 * ウィンドウの始まりはリセット時刻からウィンドウの長さを引いて求める。経過は今ではなく値が届いた時刻で数え、
 * 作業を止めている間に見込みが下がっていかないようにする。
 */
export function projectWindow(
  label: string | null,
  used: number,
  resetsAt: number | null,
  minutes: number | null,
  updatedAt: number,
): LimitProjection | null {
  if (resetsAt == null || minutes == null || minutes <= 0) return null;
  const length = minutes * 60;
  const elapsed = updatedAt / 1000 - (resetsAt - length);
  if (elapsed < length * PROJECTION_MIN_ELAPSED || elapsed >= length) return null;
  const percent = (used / elapsed) * length;
  const fullAt = used > 0 && used < 100 && percent > 100 ? resetsAt - length + (100 / used) * elapsed : null;
  return { label, percent, fullAt };
}

function percent(label: string | null, used: number): string {
  const value = `${Math.round(used)}%`;
  return label ? `${label} ${value}` : value;
}

/** 出さないツールの値は、呼ぶ側が null にして渡す。 */
export interface LimitSources {
  claude: RateLimits | null;
  codex: CodexRateLimits | null;
  antigravity: RateLimits | null;
}

interface LimitWindow {
  label: string | null;
  minutes: number | null;
  used_percentage: number;
  resets_at: number | null;
}

// Claude Code と Antigravity は 5 時間と 7 日のウィンドウを決まった名前で持つ。
function fixedWindows(rl: RateLimits): LimitWindow[] {
  const windows = [
    ["5h", 300, rl.five_hour],
    ["7d", 10080, rl.seven_day],
  ] as const;
  return windows.flatMap(([label, minutes, w]) => (w ? [{ label, minutes, ...w }] : []));
}

/** projection が偽のときは、どのウィンドウの見込みも null にして、バーにもツールチップにも出さない。 */
export function limitLine(
  { claude: rl, codex, antigravity }: LimitSources,
  now: number,
  projection = true,
): LimitLine | null {
  const groups: LimitGroup[] = [];
  const add = (provider: LimitTool, windows: LimitWindow[], updatedAt: number) => {
    const shown = windows.filter((w) => live(w.resets_at, now));
    if (shown.length === 0) return;
    groups.push({
      provider,
      text: shown.map((w) => percent(w.label, w.used_percentage)).join(" · "),
      used: shown.map((w) => w.used_percentage),
      updatedAt,
      stale: now - updatedAt > RATE_STALE_MS,
      resets: shown.flatMap((w) => (w.resets_at != null ? [{ label: w.label, at: w.resets_at }] : [])),
      projections: shown.map((w) =>
        projection ? projectWindow(w.label, w.used_percentage, w.resets_at, w.minutes, updatedAt) : null,
      ),
    });
  };
  if (rl) add("claude", fixedWindows(rl), rl.updated_at);
  if (codex) {
    const windows = codex.windows.map((w) => ({ label: windowLabel(w.window_minutes), minutes: w.window_minutes, ...w }));
    add("codex", windows, codex.observed_at);
  }
  if (antigravity) add("antigravity", fixedWindows(antigravity), antigravity.updated_at);
  if (groups.length === 0) return null;
  return {
    groups,
    marked: groups.some((g) => g.provider !== "claude"),
  };
}

/**
 * 利用制限のグループにマウスを載せたときに出すツールチップ。パネルではバーと数字だけを出し、どれが 5h でどれが 7d かの
 * 見出しを省くので、見出し付きの値をここで示し、リセット時刻と更新時刻を続ける。
 */
export function limitTooltip(group: LimitGroup, providerName: string, now: number): string {
  const clock = formatClock(group.updatedAt);
  const updated = t(`${clock} 更新`, `Updated ${clock}`);
  const resets = group.resets
    .map((r) => {
      const when = formatDateTime(r.at * 1000, now);
      const prefix = r.label ? `${r.label} ` : "";
      return t(`${prefix}リセット ${when}`, `${prefix}resets ${when}`);
    })
    .join(" · ");
  return [`${providerName}  ${group.text}`, projectionText(group, now), resets, updated].filter(Boolean).join("\n");
}

// 見込みは、使用率と同じくウィンドウの名前を付けて並べ、100% に達する見込みのウィンドウはその時刻を添える。
function projectionText(group: LimitGroup, now: number): string {
  const parts: string[] = [];
  const full: string[] = [];
  for (const p of group.projections) {
    if (!p) continue;
    parts.push(percent(p.label, p.percent));
    if (p.fullAt != null) {
      const when = formatDateTime(p.fullAt * 1000, now);
      const prefix = p.label ? `${p.label} ` : "";
      full.push(t(`${prefix}${when} ごろ上限`, `${prefix}limit ~${when}`));
    }
  }
  if (parts.length === 0) return "";
  const tail = full.length > 0 ? t(`（${full.join("、")}）`, ` (${full.join(", ")})`) : "";
  return t(`見込み ${parts.join(" · ")}${tail}`, `Projected ${parts.join(" · ")}${tail}`);
}
