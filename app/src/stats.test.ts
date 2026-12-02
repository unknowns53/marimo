import { describe, expect, it } from "vitest";

import { activeTotal, rangeStart, summarize, totalFrom, type StatEvent } from "./stats";
import type { Status } from "./types";

const MIN = 60_000;
// 地方時の 2026-11-30 10:00。時間帯の集計を地方時で確かめられるよう、Date で作る。
const T0 = new Date(2026, 10, 30, 10, 0).getTime();

const status = (s: string, t: number, from: Status, to: Status, p: StatEvent["p"] = "claude"): StatEvent => ({
  t,
  p,
  s,
  e: "status",
  from,
  to,
  r: p === "codex" ? "enrai" : "marimo",
});

describe("summarize", () => {
  it("counts turns, waits and time from the records", () => {
    const events: StatEvent[] = [
      // 前日から続いたターンは、範囲の中の分だけ数える。
      status("old", rangeStart("today", T0) - 20 * MIN, "idle", "working"),
      status("old", rangeStart("today", T0) + 10 * MIN, "working", "done"),
      { t: T0, p: "claude", s: "a", e: "prompt", r: "marimo" },
      status("a", T0, "idle", "working"),
      // シェルのコマンドはコマンドの名前ごとに数える。名前の無い記録は Bash のまま数える。
      { t: T0 + MIN, p: "claude", s: "a", e: "tool", name: "Bash", cmd: "git" },
      { t: T0 + 2 * MIN, p: "claude", s: "a", e: "tool", name: "Bash", cmd: "git" },
      { t: T0 + 2 * MIN, p: "claude", s: "a", e: "tool", name: "Bash" },
      { t: T0 + 2 * MIN, p: "claude", s: "a", e: "tool", name: "Read" },
      // 確認待ちの間は時間に数えず、確認待ちを挟んだ前後の作業は一つのターンとして足す。
      status("a", T0 + 10 * MIN, "working", "waiting"),
      status("a", T0 + 15 * MIN, "waiting", "working"),
      status("a", T0 + 40 * MIN, "working", "done"),
      // 並行したセッション。動いていた時間には重なった分を一度だけ数える。
      { t: T0 + 30 * MIN, p: "codex", s: "b", e: "prompt", r: "enrai" },
      status("b", T0 + 30 * MIN, "idle", "working", "codex"),
      status("b", T0 + 50 * MIN, "working", "error", "codex"),
      { t: T0 + 31 * MIN, p: "codex", s: "b", e: "agent" },
      // 終わりの記録が無く、今は動いていないセッションは、最後の記録で閉じる。
      status("c", T0 + 60 * MIN, "idle", "working"),
      { t: T0 + 65 * MIN, p: "claude", s: "c", e: "tool", name: "Edit" },
      // 今も確認待ちのセッションは今まで数える。
      status("d", T0 + 80 * MIN, "idle", "waiting"),
      // 記録を始める前から作業中だったセッションは、最初の記録から数える。
      { t: T0 + 70 * MIN, p: "claude", s: "e", e: "tool", name: "Read" },
      { t: T0 + 75 * MIN, p: "claude", s: "e", e: "tool", name: "Read" },
      // 完了から PreToolUse で作業中に戻るときは、ツールの記録が状態の記録より先に並ぶ。完了していた間は数えない。
      status("f", T0 + 5 * MIN, "idle", "working"),
      status("f", T0 + 6 * MIN, "working", "done"),
      { t: T0 + 85 * MIN, p: "claude", s: "f", e: "tool", name: "Edit" },
      status("f", T0 + 85 * MIN, "done", "working"),
      status("f", T0 + 87 * MIN, "working", "done"),
    ];
    const now = T0 + 90 * MIN;
    const s = summarize(events, rangeStart("today", T0), now, new Set(["claude:d", "claude:e"]));

    expect(s).toMatchObject({
      sessions: 7,
      turns: 2,
      busyMs: (10 + 35 + 20 + 5 + 20 + 1 + 2) * MIN,
      activeMs: (10 + 10 + 35 + 5 + 20) * MIN,
      longestMs: 35 * MIN,
      waits: 2,
      waitMs: (5 + 10) * MIN,
      errors: 1,
      agents: 1,
      compactions: 0,
      tools: [
        ["Read", 3],
        ["Bash: git", 2],
        ["Edit", 2],
        ["Bash", 1],
      ],
      providers: [
        ["claude", 73 * MIN],
        ["codex", 20 * MIN],
      ],
      repos: [
        ["marimo", 53 * MIN],
        ["enrai", 20 * MIN],
      ],
    });
    expect(s.hours[0]).toBe(10 * MIN);
    expect(s.hours[10]).toBe(45 * MIN);
    expect(s.hours[11]).toBe(25 * MIN);
    expect(s.days).toEqual([{ start: rangeStart("today", T0), ms: 80 * MIN }]);
  });
});

describe("active total", () => {
  // 地方時の 2026-12-10 15:00。一昨日の 12/8 までが確定する。
  const now = new Date(2026, 11, 10, 15, 0).getTime();
  const day = (d: number, ms: number) => ({ start: new Date(2026, 11, d).getTime(), ms });

  it("keeps saved days, settles the days before yesterday and counts the rest without saving them", () => {
    const saved = { "2026-11-01": 100, "2026-12-06": 200 };
    expect(new Date(totalFrom(saved, now))).toEqual(new Date(2026, 11, 7));
    const { totalMs, fresh } = activeTotal(saved, [day(6, 999), day(7, 10), day(8, 20), day(9, 40), day(10, 80)], now);
    expect(fresh).toEqual({ "2026-12-07": 10, "2026-12-08": 20 });
    expect(totalMs).toBe(100 + 200 + 10 + 20 + 40 + 80);
  });

  it("starts from the oldest kept records when nothing is saved or the last saved day is too old", () => {
    for (const saved of [{}, { "2026-10-01": 5 }] as Record<string, number>[]) {
      expect(new Date(totalFrom(saved, now))).toEqual(new Date(2026, 10, 10));
    }
  });
});
