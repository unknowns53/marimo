import { isRead, sessionKey, STATUS_PRIORITY, triggerKey, type Acknowledged } from "./acknowledged";
import { chatTitle, folderName, formatAge, statusLabel } from "./format";
import { lang, t } from "./i18n";
import type { SessionState, Snapshot, Status } from "./types";

export type RowOrder = "started" | "status" | "updated";

export const ROW_ORDERS: readonly RowOrder[] = ["started", "status", "updated"];

// 英語はトレイのメニュー（tray.rs の order_label）と揃える。
export function rowOrderLabel(order: RowOrder): string {
  switch (order) {
    case "started":
      return t("開始順", "Start Time");
    case "status":
      return t("状態順", "Status");
    case "updated":
      return t("更新順", "Last Update");
  }
}

export interface PanelPlan {
  rows: SessionState[];
  /** その場所に残している既読の完了とエラーの行の sessionKey。薄く描く。 */
  read: ReadonlySet<string>;
  /** 今日完了かエラーになって既読にしたセッションのうち、その場所に残していないもの。その状態になった時刻の新しい順。 */
  today: SessionState[];
}


/**
 * 待機以外のセッションは作業中も折りたたまずに 1 行ずつ並べ、パネルに収まらない分はスクロールで見せるので、
 * 行の数に上限を設けない。
 * 見たと示された完了とエラーは折りたたむが、keep に triggerKey のある行だけはその場所に薄くして残す。パネルは下端を
 * 固定しているので、続けて ✓ を押す間に行が折りたたまれると上の行が下へずれ、次に押そうとした行がマウスの下から
 * 動いてしまうからである。keep はマウスがパネルの上にある間に既読にした行で、呼び出し側がマウスがパネルを
 * 離れたときに空にする。状態順でも、残した行は未読の同じ状態の行と同じ規則で並べて動かさない。
 * 折りたたんだ既読の行のうち、その状態になったのが今日のものは today に集め、パネルの下の 1 行から開いて見せる。
 * 完了やエラーのまま放っておかれるセッションは多く、前の日の分まで並べると古い既読で埋まる。
 *
 * started は started_at の新しい順に並べる。パネルは下端を固定して上へ伸びるので、新しいセッションが
 * 一番上に加わっても既にある行は画面上の位置が変わらず、状態が変わっても行は動かない。started_at を
 * 持たない古いファイルのセッションは最も古いものとして一番下に置き、更新のたびに動かないようにする。
 * どの並べ方でも最後は sessionKey で決め、描き直すたびに同じ順にする。
 */
export function planPanel(
  snapshot: Snapshot | null,
  ack: Acknowledged,
  order: RowOrder = "started",
  now: number = Date.now(),
  keep: ReadonlySet<string> = new Set(),
): PanelPlan {
  const active = (snapshot?.sessions ?? []).filter((s) => s.status !== "idle");
  const kept = active.filter((s) => isRead(s, ack) && keep.has(triggerKey(s)));
  const read = new Set(kept.map(sessionKey));
  const compare: Record<RowOrder, (a: SessionState, b: SessionState) => number> = {
    started: (a, b) => b.started_at - a.started_at,
    status: (a, b) =>
      STATUS_PRIORITY.indexOf(a.status) - STATUS_PRIORITY.indexOf(b.status) ||
      b.updated_at - a.updated_at,
    updated: (a, b) => b.updated_at - a.updated_at,
  };
  const rows = [...active.filter((s) => !isRead(s, ack)), ...kept].sort(
    (a, b) => compare[order](a, b) || compareIds(sessionKey(a), sessionKey(b)),
  );
  const today = active
    .filter((s) => isRead(s, ack) && !keep.has(triggerKey(s)) && sameLocalDay(s.status_since, now))
    .sort((a, b) => b.status_since - a.status_since || compareIds(sessionKey(a), sessionKey(b)));
  return { rows, read, today };
}

function sameLocalDay(a: number, b: number): boolean {
  const x = new Date(a);
  const y = new Date(b);
  return x.getFullYear() === y.getFullYear() && x.getMonth() === y.getMonth() && x.getDate() === y.getDate();
}

function compareIds(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

export function isEmpty(plan: PanelPlan): boolean {
  return plan.rows.length === 0;
}

/**
 * パネルを出すかどうかは、立ち絵を出すかどうかとは独立に選べる。collapsed ではパネルごと隠す。ただし立ち絵も
 * 隠しているときと hide_keeps_limits を選んだときは、セッションの行と今日の既読だけを隠し、利用制限の欄を残す。
 */
export type PanelStyle = "detail" | "collapsed";

// 範囲と既定は Rust 側の scale.rs と揃える（sharedConstants.test.ts が照合する）。保存するときは Rust が範囲に収め直す。
export const PANEL_OPACITY_MIN = 0.2;
export const PANEL_OPACITY_MAX = 1;
export const DEFAULT_PANEL_OPACITY = 0.8;
export const PANEL_SCALE_MIN = 0.8;
export const PANEL_SCALE_MAX = 1.3;
export const DEFAULT_PANEL_SCALE = 1;
export const TINT_MIN = 0.4;
export const TINT_MAX = 2;
export const DEFAULT_TINT = 1;

/** Rust の scale::PanelDisplay と同じ形で、display.json に保存する。 */
export interface PanelDisplay {
  show_character: boolean;
  panel_style: PanelStyle;
  row_order: RowOrder;
  /** パネルの背景だけの不透明度。文字やアイコンは薄くしない。 */
  panel_opacity: number;
  /** パネルの文字と幅をまとめて変える倍率。立ち絵の倍率とは独立に選べる。 */
  panel_scale: number;
  /** 行の状態の色の濃さに掛ける倍率。 */
  tint_strength: number;
  /** コンテキスト使用率と利用制限の数値を、ツールチップだけでなくバーの横にも出す。 */
  show_numbers: boolean;
  /** パネルを隠すときも、立ち絵の有無によらず利用制限の欄を残す。 */
  hide_keeps_limits: boolean;
  /** 利用制限のバーとツールチップに、リセット時の使用率の見込みを出す。 */
  show_projection: boolean;
}

export const DEFAULT_PANEL_DISPLAY: PanelDisplay = {
  show_character: true,
  panel_style: "detail",
  row_order: "started",
  panel_opacity: DEFAULT_PANEL_OPACITY,
  panel_scale: DEFAULT_PANEL_SCALE,
  tint_strength: DEFAULT_TINT,
  show_numbers: false,
  hide_keeps_limits: false,
  show_projection: true,
};

export interface PanelView {
  collapsed: boolean;
  keepLimits: boolean;
  numbers: boolean;
  projection: boolean;
  order: RowOrder;
  plan: PanelPlan;
}

export function panelView(
  snapshot: Snapshot | null,
  ack: Acknowledged,
  display: Pick<
    PanelDisplay,
    "panel_style" | "row_order" | "show_numbers" | "hide_keeps_limits" | "show_projection"
  > = DEFAULT_PANEL_DISPLAY,
  now: number = Date.now(),
  keep: ReadonlySet<string> = new Set(),
): PanelView {
  const order = display.row_order;
  return {
    collapsed: display.panel_style === "collapsed",
    keepLimits: display.hide_keeps_limits,
    numbers: display.show_numbers,
    projection: display.show_projection,
    order,
    plan: planPanel(snapshot, ack, order, now, keep),
  };
}

/**
 * パネルの行の描き方を決める入力をまとめた文字列。同じなら作り直しても同じ行になるので、呼び出し側は DOM を
 * 置き換えずに済ませる。作り直すと押している途中の行やボタンが消えてクリックを取りこぼし、ツールチップも消えるからである。
 * 行の押したときの操作はセッションの値を持つので、表示に出ない値もセッションごと含める。時刻からは経過時間の
 * 表記だけが表示に効くので、now そのものではなくその表記を含める。
 */
export function panelSignature(view: PanelView, now: number, todayOpen: boolean): string {
  const { plan } = view;
  const ages = [...plan.rows, ...plan.today].map((s) => formatAge(s.updated_at, now));
  return JSON.stringify([
    lang(),
    view.collapsed,
    view.numbers,
    view.order,
    todayOpen,
    plan.rows,
    [...plan.read].sort(),
    plan.today,
    ages,
  ]);
}

/** トレイのメニューの先頭に並べる、手を貸す必要のあるセッション。key は sessionKey である。 */
export interface TrayItem {
  key: string;
  label: string;
}

export interface TrayList {
  items: TrayItem[];
  /** 上限を超えて並べなかった件数。 */
  more: number;
}

// メニューが長くなると下の操作が画面の外へ押し出されるので、件数と 1 項目の長さを抑える。
export const TRAY_LIMIT = 10;
const TRAY_LABEL_CHARS = 40;
// 名前が長くてもタイトルの頭は読めるよう、タイトルにはこれだけの字数を残す。
const TRAY_TITLE_MIN_CHARS = 10;
const TRAY_ORDER: Status[] = ["waiting", "error", "done"];

/**
 * 承認待ち、まだ既読にしていないエラーと完了を、この状態の順に、同じ状態の中では更新の新しい順に並べる。
 * 並べ方の選択には従わない。メニューは開いたときに一番上から読むので、急ぐものを上に置く。
 */
export function trayList(snapshot: Snapshot | null, ack: Acknowledged): TrayList {
  const sessions = (snapshot?.sessions ?? [])
    .filter((s) => TRAY_ORDER.includes(s.status) && !isRead(s, ack))
    .sort(
      (a, b) =>
        TRAY_ORDER.indexOf(a.status) - TRAY_ORDER.indexOf(b.status) ||
        b.updated_at - a.updated_at ||
        compareIds(sessionKey(a), sessionKey(b)),
    );
  const items = sessions.slice(0, TRAY_LIMIT).map((s) => ({ key: sessionKey(s), label: trayLabel(s) }));
  return { items, more: sessions.length - items.length };
}

// 字数はコードポイントで数え、Rust の activity::clip と同じく末尾を … にする。
function trayLabel(s: SessionState): string {
  const head = `${statusLabel(s.status)}  ${folderName(s)}`;
  const title = chatTitle(s);
  if (!title) return head;
  const room = Math.max(TRAY_LABEL_CHARS - [...head].length - 2, TRAY_TITLE_MIN_CHARS);
  const chars = [...title];
  const clipped = chars.length <= room ? title : `${chars.slice(0, room - 1).join("").trimEnd()}…`;
  return `${head}  ${clipped}`;
}
