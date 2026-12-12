import { MARKABLE, sessionKey } from "./acknowledged";
import { chatTitle, folderName, formatAge, formatTokens, formatUpdated, PROVIDER_NAME } from "./format";
import { plural, t } from "./i18n";
import { limitLine, limitTooltip, type LimitLine, type LimitSources } from "./limits";
import { isEmpty, panelSignature, type PanelPlan, type PanelView } from "./panelModel";
import type { AppIcons, ContextUsage, Provider, SessionState, Status } from "./types";

function fallbackSummary(status: Status): string {
  switch (status) {
    case "idle":
      return "";
    case "working":
      return t("考え中…", "Thinking…");
    case "waiting":
      return t("確認待ち", "Needs your input");
    case "done":
      return t("完了", "Done");
    case "error":
      return t("エラー", "Error");
  }
}

export interface PanelElements {
  panel: HTMLElement;
  rows: HTMLElement;
  limits: HTMLElement;
  drag: HTMLElement;
}

// Claude、Codex、Antigravity のアイコンは同梱できないので利用者のデスクトップアプリから読み、読めないときはこの文字で示す。
const PROVIDER_BADGE: Record<Provider, string> = {
  claude: "CC",
  codex: "CX",
  hermes: "HM",
  opencode: "OC",
  antigravity: "AG",
};

// Hermes Agent と OpenCode は MIT ライセンスで配られているアイコンを同梱し、デスクトップアプリが無くても出す。
// 出どころと許諾は LICENSE-ASSETS に書いている。
const BUNDLED_ICON: Partial<Record<Provider, string>> = {
  hermes: new URL("./assets/providers/hermes.png", import.meta.url).href,
  opencode: new URL("./assets/providers/opencode.png", import.meta.url).href,
};

/** 行を押したときの操作。markRead は移動せずに、そのトリガーを見たものとして扱う。 */
export interface RowActions {
  select: (session: SessionState) => void;
  markRead: (session: SessionState) => void;
  /** 今日の既読の行を押したときに、その下の一覧を開閉する。 */
  toggleToday: () => void;
}

// 移動せずに既読にする修飾キー。macOS の Option と、それ以外の Alt は同じ altKey で届く。
export const READ_KEY = navigator.userAgent.includes("Mac") ? "Option" : "Alt";

function press(e: MouseEvent, session: SessionState, actions: RowActions): void {
  if (e.altKey) actions.markRead(session);
  else actions.select(session);
}

// 行を作り直すと、押している途中の行やボタンが DOM から外れてクリックを取りこぼし、title のツールチップも消える。
// そこで、描き方を決める入力が前と同じなら行を置き換えず、ボタンを押している間は離すまで置き換えを遅らせる。
let shownSignature: string | null = null;
let pressed = false;
let deferred = false;

/** 行の上でボタンを押している間は行を置き換えず、離したら redraw で描き直す。起動時に一度だけ呼ぶ。 */
export function holdRowsWhilePressed(rows: HTMLElement, redraw: () => void): void {
  rows.addEventListener("pointerdown", () => {
    pressed = true;
  });
  const release = (): void => {
    if (!pressed) return;
    pressed = false;
    if (!deferred) return;
    deferred = false;
    // 離した後の click の処理が終わってから描き直す。
    window.setTimeout(redraw, 0);
  };
  // ウィンドウの外で離したときは pointerup が届かないことがあるので、blur でも離したものとする。
  for (const type of ["pointerup", "pointercancel", "blur"]) window.addEventListener(type, release);
}

export function renderPanel(
  { panel, rows, limits, drag }: PanelElements,
  view: PanelView,
  rateLimits: LimitSources,
  icons: AppIcons,
  now: number,
  actions: RowActions,
  todayOpen: boolean,
  characterShown: boolean,
): void {
  const line = limitLine(rateLimits, now, view.projection);
  if (line) renderLimits(limits, line, icons, now, view.numbers);
  // パネルを隠す間も、立ち絵を出していれば立ち絵を押して戻せるので、パネルごと隠す。立ち絵も隠しているときは、
  // 何も残らないと掴んで動かせず、どこにあるかも分からなくなるので、利用制限の欄だけを残す。利用制限の欄も
  // 無いときは、隠していることを示す 1 行を出す。keepLimits を選んだときは、立ち絵を出していても利用制限の欄を残す。
  // 利用制限の欄の有無は行の描き方を決める入力に含めないので、下の早期の return より前で決める。
  const collapsed = view.collapsed;
  panel.hidden = collapsed && characterShown && !(view.keepLimits && line !== null);
  limits.hidden = line === null;
  rows.hidden = collapsed && line !== null;
  drag.dataset.tip = t("ドラッグしてウィンドウを移動", "Drag to move window");
  const iconsShown = Object.entries(icons).map(([provider, src]) => [provider, src !== null]);
  const signature = panelSignature(view, now, todayOpen) + JSON.stringify(iconsShown);
  if (signature === shownSignature) return;
  if (pressed) {
    deferred = true;
    return;
  }
  const { plan } = view;
  let children: HTMLElement[];
  if (collapsed) children = [el("div", "empty", t("パネルを隠しています", "Panel hidden"))];
  else {
    const today = todayChildren(plan, icons, now, actions, todayOpen, view.numbers);
    children = isEmpty(plan)
      ? [el("div", "empty", t("進行中のセッションはありません", "No active sessions")), ...today]
      : [...plan.rows.map((s) => renderRow(s, plan.read.has(sessionKey(s)), icons, now, actions, view.numbers)), ...today];
  }
  // 描き直すたびに行を作り直すので、何もしなければスクロールの位置が一番上へ戻ってしまう。行が減って
  // 届かなくなった位置は、ブラウザが一番下へ詰める。
  const top = rows.scrollTop;
  rows.replaceChildren(...children);
  rows.scrollTop = top;
  shownSignature = signature;
}

/** スクロールバーの操作を、行を押したことやウィンドウのドラッグと取り違えないために見分ける。 */
export function onScrollbar(e: MouseEvent): boolean {
  const target = e.target;
  return target instanceof HTMLElement && target.classList.contains("row-scroll") && e.offsetX >= target.clientWidth;
}

// 折りたたんだ既読の完了とエラーは 1 行の件数にまとめ、押すとその下に既読の行と同じ薄さで並べる。もう既読なので
// 既読にするボタンは出さない。
function todayChildren(
  plan: PanelPlan,
  icons: AppIcons,
  now: number,
  actions: RowActions,
  open: boolean,
  numbers: boolean,
): HTMLElement[] {
  if (plan.today.length === 0) return [];
  const line = el("div", "today-line");
  line.dataset.tip = t(
    "今日完了かエラーになって既読にしたセッション",
    "Sessions that finished or failed today and were marked read",
  );
  line.setAttribute("role", "button");
  line.setAttribute("aria-expanded", String(open));
  const count = plan.today.length;
  line.append(
    el("span", "today-marker", open ? "▾" : "▸"),
    el("span", "", t(`今日の既読 ${count} 件`, `Read today: ${count}`)),
  );
  line.addEventListener("click", (e) => {
    e.stopPropagation();
    actions.toggleToday();
  });
  if (!open) return [line];
  return [line, ...plan.today.map((s) => renderRow(s, true, icons, now, actions, numbers))];
}

// 状態は点ではなく、行の左から右へ薄れていく色で示す。文字を読まなくても、視界の端で何色の行が何本あるかが分かる。
// 作業中の行は、眺めるときに要る名前、要約、経過時間、コンテキスト使用率だけを 1 段に並べ、手を貸す必要のある
// 承認待ち、エラー、完了の行だけを 2 段にして目立たせる。
// 行は広げない。広げるレイヤーを重ねると、押したときにレイヤーの開閉とクリックが競り、1 回で移動できないことがある。
// チャットのタイトル、ツール、要約の全文、コマンドは title のツールチップで読める。
// 2 段の行では、どのツールのセッションかを示すマークを 2 段目の左に置き、名前より一段下げて行の高さを変えない。
// まだ見ていない完了とエラーの行は、マウスを載せている間だけ時間の場所に既読にするボタンを出し、アプリを開かずに折りたためるようにする。
function renderRow(
  s: SessionState,
  read: boolean,
  icons: AppIcons,
  now: number,
  actions: RowActions,
  numbers: boolean,
): HTMLElement {
  const compact = s.status === "working";
  const classes = ["row", `s-${s.status}`];
  if (compact) classes.push("compact");
  if (read) classes.push("read");
  const row = el("div", classes.join(" "));
  row.dataset.sessionKey = sessionKey(s);
  const provider = s.provider ?? "claude";
  const summary = s.activity?.summary || fallbackSummary(s.status);
  row.dataset.tip = rowTooltip(s, provider, summary);
  row.dataset.tipSlow = "";
  row.addEventListener("click", (e) => {
    e.stopPropagation();
    press(e, s, actions);
  });

  const folder = el("span", "folder", folderName(s));
  if (compact) {
    row.append(folder, renderSummary(s, summary));
    // 作業中の行は更新が続くので「今」が並ぶだけになる。時間は 1 分以上止まったときにだけ出し、止まっていることを示す。
    if (now - s.updated_at < 60_000) row.classList.add("fresh");
    else row.append(renderAge(s.updated_at, now));
    row.append(renderContext(s, numbers));
    return row;
  }
  const names = el("span", "names");
  names.append(folder);
  const title = chatTitle(s);
  if (title) names.append(el("span", "chat-title", title));
  // 名前とコンテキスト使用率は 1 段目の中だけで並べ、グリッドの右の列に入れない。右の列に入れると、使用率の数値で
  // 広がった列の分だけ、2 段目の要約まで狭くなる。2 段目の右には経過時間しか無い。
  const head = el("div", "row-head");
  head.append(names, renderContext(s, numbers));
  row.append(
    head,
    providerMarker(provider, icons),
    renderSummary(s, summary),
    renderAge(s.updated_at, now),
  );
  if (MARKABLE.has(s.status) && !read) {
    row.classList.add("markable");
    row.append(markReadButton(s, actions));
  }
  return row;
}

// 未読の完了とエラーの行では、マウスを載せると既読にするボタンがコンテキスト使用率の上に重なり、バーのツールチップを
// 読めなくなる。そこで行のツールチップにもコンテキストを入れる。
function rowTooltip(s: SessionState, provider: Provider, summary: string): string {
  const tool = isProjectThread(s)
    ? t(`${PROVIDER_NAME[provider]}（プロジェクトのスレッド）`, `${PROVIDER_NAME[provider]} (project thread)`)
    : PROVIDER_NAME[provider];
  const place = [tool, s.title, s.cwd ?? s.session_id].filter(Boolean).join("\n");
  const context = s.context ? contextParts(s.context).join(" · ") : "";
  return [place, context, summary, s.activity?.detail ?? ""].filter(Boolean).join("\n\n");
}

// デスクトップアプリのプロジェクトのスレッドを、このコンピュータで動かしている会話か。
function isProjectThread(s: SessionState): boolean {
  return (s.provider ?? "claude") === "claude" && s.origin?.projects_session === true;
}

// プロジェクトのスレッドの印と、動いているサブエージェントの数は、要約の頭に小さく出す。要約は右から省略されるので、数は隠れない。
// Hermes Agent のサブエージェントは別の行になるので、ここには数えない。
function renderSummary(s: SessionState, summary: string): HTMLElement {
  const line = el("div", "row-summary");
  if (isProjectThread(s)) {
    const badge = el("span", "row-badge row-project", "PJ");
    badge.dataset.tip = t("Claude のプロジェクトのスレッド", "Claude project thread");
    line.append(badge);
  }
  const agents = Object.keys(s.agents ?? {}).length;
  if (agents > 0) {
    const badge = el("span", "row-badge row-agents", t(`サブ ${agents}`, `Sub ${agents}`));
    badge.dataset.tip = t(`サブエージェント ${agents} 件が動いています`, `${plural(agents, "subagent", "subagents")} running`);
    line.append(badge);
  }
  line.append(summary);
  return line;
}

function markReadButton(s: SessionState, actions: RowActions): HTMLElement {
  const button = el("button", "row-read", "✓");
  button.type = "button";
  button.dataset.tip = t(
    `既読にする（アプリは開きません。${READ_KEY} を押しながらセッションをクリックしても同じです）`,
    `Mark as read without opening the app (same as ${READ_KEY}-clicking the session)`,
  );
  button.setAttribute("aria-label", t("既読にする", "Mark as read"));
  button.addEventListener("click", (e) => {
    e.stopPropagation();
    actions.markRead(s);
  });
  return button;
}

function renderAge(updatedAt: number, now: number): HTMLElement {
  const age = el("span", "row-age", formatAge(updatedAt, now));
  age.dataset.tip = formatUpdated(updatedAt);
  return age;
}

function providerMarker(provider: Provider, icons: AppIcons): HTMLElement {
  const src = icons[provider] ?? BUNDLED_ICON[provider];
  if (!src) {
    const badge = el("span", "provider provider-badge", PROVIDER_BADGE[provider]);
    badge.setAttribute("aria-label", PROVIDER_NAME[provider]);
    return badge;
  }
  const icon = el("img", "provider provider-icon");
  icon.src = src;
  icon.alt = PROVIDER_NAME[provider];
  icon.draggable = false;
  return icon;
}

// % が分かるときはバー、上限が分からずトークン数だけのときは数値だけを出し、見分けられるようにする。
// % の数字はバーと重複するので、numbers を選んだときだけバーの横に出し、それ以外はツールチップに任せる。
function renderContext(s: SessionState, numbers: boolean): HTMLElement {
  const ctx = s.context;
  if (ctx?.used_percentage != null) {
    const pct = Math.max(0, Math.min(100, ctx.used_percentage));
    const wrap = el("span", "ctx");
    wrap.dataset.tip = contextParts(ctx).join("\n");
    const bar = el("span", "ctx-bar");
    const fill = el("i", pct >= 80 ? "high" : "");
    fill.style.width = `${pct}%`;
    bar.append(fill);
    wrap.append(bar);
    if (numbers) wrap.append(el("span", "ctx-label", `${Math.round(pct)}%`));
    return wrap;
  }
  if (ctx?.total_input_tokens != null) {
    const tokens = el("span", "ctx-tokens", formatTokens(ctx.total_input_tokens));
    const count = ctx.total_input_tokens.toLocaleString();
    tokens.dataset.tip = t(
      `コンテキスト ${count} トークン（上限が不明なため % は表示していません）`,
      `Context ${count} tokens (limit unknown, so no %)`,
    );
    return tokens;
  }
  return el("span", "ctx-none");
}

/** ツールチップに出すコンテキスト使用率。% とトークン数のうち分かるものを、% を先にして返す。 */
function contextParts(ctx: ContextUsage): string[] {
  const parts: string[] = [];
  if (ctx.used_percentage != null) {
    const pct = Math.round(Math.max(0, Math.min(100, ctx.used_percentage)));
    parts.push(t(`コンテキスト ${pct}%`, `Context ${pct}%`));
  }
  if (ctx.total_input_tokens != null) {
    const used = ctx.total_input_tokens.toLocaleString();
    const size = ctx.context_window_size?.toLocaleString();
    const count = size ? `${used} / ${size}` : used;
    const label = t(`${count} トークン`, `${count} tokens`);
    parts.push(parts.length > 0 ? label : t(`コンテキスト ${label}`, `Context ${label}`));
  }
  return parts;
}

// 各ツールの値は、ウィンドウごとの細いバーを上から 5h、7d の順に積む。80% を超えたバーはコンテキスト使用率と
// 同じく色を変え、文字を読まなくても残りの少なさに気づけるようにする。リセット時の見込みはバーの中の縦線で示し、
// 100% に届く見込みのときは右端の線を警告の色にする。数字、5h や 7d の見出し、リセットと
// 更新の時刻は、各グループのツールチップに任せる。numbers を選んだときは、各バーの数字をバーと同じ順に縦に積んで
// 横に添える。横に並べると、三つのツールの値がパネルの幅に収まらず折り返す。
// 古さはグループごとに示す。全部のグループが古いときは、以前のバージョンと同じく行全体を薄くする。
function renderLimits(container: HTMLElement, line: LimitLine, icons: AppIcons, now: number, numbers: boolean): void {
  const allStale = line.groups.every((g) => g.stale);
  const values = el("span", "limit-values");
  for (const g of line.groups) {
    const group = el("span", !allStale && g.stale ? "limit-group stale" : "limit-group");
    group.dataset.tip = limitTooltip(g, PROVIDER_NAME[g.provider], now);
    // Claude Code の値しか無いときは、どのツールの値か迷わないのでアイコンを付けない。
    if (line.marked) group.append(providerMarker(g.provider, icons));
    const stack = el("span", "limit-stack");
    g.used.forEach((used, i) => {
      const pct = Math.max(0, Math.min(100, used));
      const bar = el("span", "ctx-bar");
      const fill = el("i", pct >= 80 ? "high" : "");
      fill.style.width = `${pct}%`;
      bar.append(fill);
      const projected = g.projections[i]?.percent;
      if (projected != null) {
        const mark = el("b", projected >= 100 ? "limit-proj over" : "limit-proj");
        mark.style.left = `${Math.min(100, projected)}%`;
        bar.append(mark);
      }
      stack.append(bar);
    });
    group.append(stack);
    if (numbers) {
      const nums = el("span", "limit-nums");
      nums.append(...g.used.map((u) => el("span", "", `${Math.round(u)}%`)));
      group.append(nums);
    }
    values.append(group);
  }
  // 歯車のボタンは作り直さない。押している途中で DOM から外れると click が届かず、hover の印も消える。
  const oldValues = container.querySelector(".limit-values");
  let settings = container.querySelector<HTMLButtonElement>(".limit-settings");
  if (oldValues && settings) oldValues.replaceWith(values);
  else {
    settings = el("button", "limit-settings");
    settings.type = "button";
    settings.innerHTML = GEAR_SVG;
    container.replaceChildren(values, settings);
  }
  settings.dataset.tip = t("設定…", "Settings…");
  container.classList.toggle("stale", allStale);
}

// 歯車の字（⚙）は絵文字として描くフォントがあり、パネルの文字色に揃わないので、currentColor の SVG で描く。
const GEAR_SVG =
  '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" fill-rule="evenodd" d="M10.03 4.66L10.44 2.12L13.56 2.12L13.97 4.66L15.8 5.42L17.88 3.91L20.09 6.12L18.58 8.2L19.34 10.03L21.88 10.44L21.88 13.56L19.34 13.97L18.58 15.8L20.09 17.88L17.88 20.09L15.8 18.58L13.97 19.34L13.56 21.88L10.44 21.88L10.03 19.34L8.2 18.58L6.12 20.09L3.91 17.88L5.42 15.8L4.66 13.97L2.12 13.56L2.12 10.44L4.66 10.03L5.42 8.2L3.91 6.12L6.12 3.91L8.2 5.42ZM12 8.8a3.2 3.2 0 1 0 0 6.4 3.2 3.2 0 0 0 0-6.4z"/></svg>';

function el<K extends keyof HTMLElementTagNameMap>(
  tag: K,
  className: string,
  text?: string,
): HTMLElementTagNameMap[K] {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (text !== undefined) node.textContent = text;
  return node;
}
