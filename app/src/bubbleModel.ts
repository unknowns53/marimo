import { sessionKey, triggerKey, type Acknowledged } from "./acknowledged";
import { categoryFor, fillTemplate, linesFor } from "./dialogue";
import type { Dialogue, SessionState, Snapshot, Status } from "./types";

const SPEAKING: ReadonlySet<Status> = new Set(["waiting", "done", "error"]);

export interface BubbleView {
  key: string;
  sessionKey: string;
  status: Status;
  text: string;
  /** 同じ優先度で他に未対応のセッションが何件あるか。0 ならバッジを出さない。 */
  others: number;
}

type Pick = (lines: string[]) => string | undefined;

const randomPick: Pick = (lines) => lines[Math.floor(Math.random() * lines.length)];

/**
 * 集約状態の変化から、吹き出しを出す・保つ・消すを決める。DOM に触れないので単体で試せる。
 * 承認待ち、エラー、完了は別の作業から戻ったときに気づくためのものなので、トリガーの状態が
 * 集約状態として続く間は出したままにする。
 */
export class BubbleModel {
  private current: BubbleView | null = null;
  // 時間が来て折りたたんだトリガー。見たとは限らないので既読にはせず、トリガーが続く間だけ出さずにおく。
  private readonly expiredKeys = new Set<string>();
  // 最後にセリフを選ぼうとしたトリガー。その分類にセリフが無くても、同じトリガーの間は読み直しを求めない。
  private triedKey: string | null = null;

  constructor(
    private readonly ack: Acknowledged,
    private readonly pick: Pick = randomPick,
    // 吹き出しを出さない設定の状態では、トリガーがあっても出さない。
    private readonly enabled: (status: Status) => boolean = () => true,
  ) {}

  get view(): BubbleView | null {
    return this.current;
  }

  // 新しいトリガーに切り替わるときだけ、呼び出し側がセリフを読み直せばよい。
  needsText(snapshot: Snapshot | null): boolean {
    const next = this.candidate(snapshot);
    return next !== null && triggerKey(next) !== this.triedKey;
  }

  update(snapshot: Snapshot | null, dialogue: Dialogue): BubbleView | null {
    if (this.expiredKeys.size > 0) {
      const live = new Set(snapshot?.sessions.map(triggerKey));
      for (const key of this.expiredKeys) if (!live.has(key)) this.expiredKeys.delete(key);
    }
    const { chosen: next, others } = this.pickCandidate(snapshot);
    if (!next) {
      this.current = null;
      return null;
    }
    const key = triggerKey(next);
    if (this.current?.key === key) {
      if (this.current.others !== others) this.current = { ...this.current, others };
      return this.current;
    }
    this.triedKey = key;
    const template = this.pick(linesFor(dialogue, categoryFor(next)));
    this.current = template
      ? { key, sessionKey: sessionKey(next), status: next.status, text: fillTemplate(template, next), others }
      : null;
    return this.current;
  }

  /**
   * 言語を変えたときに、出している吹き出しのトリガーはそのままで、新しいセリフから選び直す。
   * 表示時間はトリガーごとに数えるので、選び直しても延びない。
   */
  reword(snapshot: Snapshot | null, dialogue: Dialogue): BubbleView | null {
    const current = this.current;
    const session = current && snapshot?.sessions.find((s) => triggerKey(s) === current.key);
    if (!current || !session) return current;
    const template = this.pick(linesFor(dialogue, categoryFor(session)));
    if (template) this.current = { ...current, text: fillTemplate(template, session) };
    return this.current;
  }

  /** 時間が来て吹き出しを折りたたむ。同じトリガーの間は出し直さず、別のトリガーに切り替わったら出す。 */
  expire(key: string): void {
    if (this.current?.key !== key) return;
    this.expiredKeys.add(key);
    this.current = null;
  }

  dismiss(): void {
    if (this.current) this.ack.add(this.current.key);
    this.current = null;
  }

  // 出している吹き出しのトリガーが続いていればそれを保つ。同じ状態のセッションが複数あると、
  // 更新の新しい順は通知などで入れ替わり、吹き出しが行き来してしまうからである。
  // それ以外は集約で選ばれる順（優先度、同じなら新しい順）に、閉じられていない最初のものを選ぶ。
  private candidate(snapshot: Snapshot | null): SessionState | null {
    return this.pickCandidate(snapshot).chosen;
  }

  private pickCandidate(snapshot: Snapshot | null): { chosen: SessionState | null; others: number } {
    if (!snapshot || !SPEAKING.has(snapshot.aggregate) || !this.enabled(snapshot.aggregate)) {
      return { chosen: null, others: 0 };
    }
    const eligible = snapshot.sessions.filter(
      (s) => s.status === snapshot.aggregate && !this.ack.has(s) && !this.expiredKeys.has(triggerKey(s)),
    );
    const chosen = eligible.find((s) => triggerKey(s) === this.current?.key) ?? eligible[0] ?? null;
    return { chosen, others: chosen ? Math.max(0, eligible.length - 1) : 0 };
  }
}
