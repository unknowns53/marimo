import { describe, expect, it } from "vitest";

import { rangeStart, summarize, type StatEvent } from "./stats";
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
      status("old", rangeStart("today", T0) - 30 * MIN, "idle", "working"),
      status("old", rangeStart("today", T0) + 10 * MIN, "working", "done"),
      { t: T0, p: "claude", s: "a", e: "prompt", r: "marimo" },
      status("a", T0, "idle", "working"),
      { t: T0 + MIN, p: "claude", s: "a", e: "tool", name: "Bash" },
      { t: T0 + 2 * MIN, p: "claude", s: "a", e: "tool", name: "Bash" },
      { t: T0 + 2 * MIN, p: "claude", s: "a", e: "tool", name: "Read" },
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
      // 今も動いているセッションは今まで数える。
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
      busyMs: (10 + 40 + 20 + 5 + 10 + 20 + 1 + 2) * MIN,
      activeMs: (10 + 50 + 5 + 20) * MIN,
      longestMs: 40 * MIN,
      waits: 2,
      waitMs: (5 + 10) * MIN,
      errors: 1,
      agents: 1,
      compactions: 0,
      tools: [
        ["Read", 3],
        ["Bash", 2],
        ["Edit", 2],
      ],
      providers: [
        ["claude", 88 * MIN],
        ["codex", 20 * MIN],
      ],
      repos: [
        ["marimo", 68 * MIN],
        ["enrai", 20 * MIN],
      ],
    });
    expect(s.hours[0]).toBe(10 * MIN);
    expect(s.hours[10]).toBe(50 * MIN);
    expect(s.hours[11]).toBe(25 * MIN);
    expect(s.days).toEqual([{ start: rangeStart("today", T0), ms: 85 * MIN }]);
  });
});
