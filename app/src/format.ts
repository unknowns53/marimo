import { t } from "./i18n";
import type { Provider, SessionState, Status } from "./types";

export const PROVIDER_NAME: Record<Provider, string> = {
  claude: "Claude Code",
  codex: "Codex",
  hermes: "Hermes Agent",
  opencode: "OpenCode",
  antigravity: "Antigravity",
};

type Named = Pick<SessionState, "cwd" | "session_id" | "repo" | "title" | "provider">;

// Codex のデスクトップアプリは、プロジェクトを選ばずに始めた会話ごとに ~/Documents/Codex/<日付>/<名前> の
// 作業フォルダを作り、その名前を最初のプロンプトから付ける。フォルダ名はタイトルの言い換えでしかないので、
// 行の名前にはタイトルを使う。
const CODEX_SCRATCH = /[\\/]Documents[\\/]Codex[\\/]\d{4}-\d{2}-\d{2}[\\/][^\\/]+[\\/]?$/;

export function isCodexScratch(session: Pick<SessionState, "cwd" | "provider">): boolean {
  return session.provider === "codex" && CODEX_SCRATCH.test(session.cwd ?? "");
}

// Hermes の gateway の会話は作業フォルダを持たない（gateway の作業フォルダは marimo-hook が捨てる）ので、
// チャンネル名などのタイトルを行の名前にする。Gemini のデスクトップアプリで、ワークスペースを選ばずに始めた
// Antigravity の会話も同じく作業フォルダを持たない。CLI の会話は作業フォルダを持つので、ほかのツールと同じく扱う。
function isChatSession(session: Pick<SessionState, "cwd" | "provider">): boolean {
  return (session.provider === "hermes" || session.provider === "antigravity") && !session.cwd;
}

const CHAT_FALLBACK_NAME = { hermes: "Hermes", antigravity: "Antigravity" } as const;

// タイトルが行の名前の役をしているセッション。パネルは同じタイトルを名前の横に重ねて出さない。
export function titleIsName(session: Pick<SessionState, "cwd" | "provider">): boolean {
  return isCodexScratch(session) || isChatSession(session);
}

/** 件数の行やトレイのメニューで、状態を示す語。 */
export function statusLabel(status: Status): string {
  switch (status) {
    case "idle":
      return t("待機", "Idle");
    case "working":
      return t("作業中", "Working");
    case "waiting":
      return t("承認待ち", "Waiting");
    case "done":
      return t("完了", "Done");
    case "error":
      return t("エラー", "Error");
  }
}

// 名前の横に添える会話のタイトル。repo が名前のときはタイトルが名前の役をしていないので、添える。
export function chatTitle(session: Named): string | null {
  return session.title && (session.repo || !titleIsName(session)) ? session.title : null;
}

export function folderName(session: Named): string {
  if (session.repo) return session.repo;
  if (isCodexScratch(session)) return session.title || "Codex";
  if (isChatSession(session)) {
    return session.title || CHAT_FALLBACK_NAME[session.provider === "antigravity" ? "antigravity" : "hermes"];
  }
  const parts = (session.cwd ?? "").split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? session.session_id.slice(0, 8);
}

export function formatTokens(n: number): string {
  return n >= 1000 ? `${(n / 1000).toFixed(n >= 100_000 ? 0 : 1)}k` : String(n);
}

const EN_MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

export function formatClock(ms: number): string {
  const d = new Date(ms);
  return `${String(d.getHours()).padStart(2, "0")}:${String(d.getMinutes()).padStart(2, "0")}`;
}

/** 日時を同じ日なら時刻だけ、別の日なら月日付きで表す。利用制限のリセット時刻などに使う。 */
export function formatDateTime(ms: number, now: number): string {
  const d = new Date(ms);
  const base = new Date(now);
  const time = formatClock(ms);
  if (
    d.getFullYear() === base.getFullYear() &&
    d.getMonth() === base.getMonth() &&
    d.getDate() === base.getDate()
  ) {
    return time;
  }
  return t(`${d.getMonth() + 1}/${d.getDate()} ${time}`, `${EN_MONTHS[d.getMonth()]} ${d.getDate()}, ${time}`);
}

/** ツールチップや利用制限の行で、最後に値が届いた時刻を示す。 */
export function formatUpdated(ms: number): string {
  const clock = formatClock(ms);
  return t(`${clock} 更新`, `Updated ${clock}`);
}

// パネルは 30 秒ごとにしか描き直さないので、1 分より細かくは出さない。
export function formatAge(updatedAt: number, now: number): string {
  const minutes = Math.floor(Math.max(0, now - updatedAt) / 60_000);
  if (minutes < 1) return t("今", "now");
  if (minutes < 60) return t(`${minutes}分前`, `${minutes}m ago`);
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return t(`${hours}時間前`, `${hours}h ago`);
  const days = Math.floor(hours / 24);
  return t(`${days}日前`, `${days}d ago`);
}

/** 統計の時間の長さ。分より細かくは出さない。 */
export function formatDuration(ms: number): string {
  const minutes = Math.floor(Math.max(0, ms) / 60_000);
  if (minutes < 60) return t(`${minutes}分`, `${minutes}m`);
  const hours = Math.floor(minutes / 60);
  const rest = minutes % 60;
  return t(`${hours}時間${rest}分`, `${hours}h ${rest}m`);
}
