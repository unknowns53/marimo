import { expect, test } from "@playwright/test";

import { mockTauri } from "./tauriMock";

const MIN = 60_000;
// 0 時の直後に走らせても今日の記録が未来にならないよう、ページの時計を午後に止める。
const NOW = new Date(2026, 10, 30, 15, 0);

// 今日の 0 時から数時間ぶんの記録と、前の日の記録を作る。前の日の分は 7 日間に切り替えたときだけ数える。
function events() {
  const midnight = new Date(2026, 10, 30).getTime();
  const at = (h: number, m = 0) => midnight + h * 60 * MIN + m * MIN;
  const turn = (p: string, s: string, r: string, start: number, end: number, tools: string[]) => [
    { t: start, p, s, e: "prompt", r },
    { t: start, p, s, e: "status", from: "idle", to: "working", r },
    ...tools.map((name, i) => ({ t: start + (i + 1) * 1000, p, s, e: "tool", name })),
    { t: end, p, s, e: "status", from: "working", to: "done", r },
  ];
  return [
    ...turn("claude", "yesterday", "enrai", at(-20), at(-18), ["Read", "Edit"]),
    // ツールの一覧が枠の中でスクロールするだけの種類を入れる。
    ...turn("claude", "a", "marimo", at(0, 10), at(0, 40), [
      "Read", "Read", "Bash", "Edit", "Read",
      "Write", "Grep", "Glob", "WebFetch", "WebSearch", "Agent", "Skill", "ToolSearch", "TaskStop",
    ]),
    { t: at(0, 20), p: "claude", s: "a", e: "status", from: "working", to: "waiting", r: "marimo" },
    { t: at(0, 25), p: "claude", s: "a", e: "status", from: "waiting", to: "working", r: "marimo" },
    { t: at(0, 22), p: "claude", s: "a", e: "agent" },
    ...turn("codex", "b", "mashu", at(0, 30), at(1, 5), ["exec_command", "apply_patch", "exec_command"]),
  ];
}

test("the statistics section shows today's numbers and switches to seven days", async ({ page }, info) => {
  await page.setViewportSize({ width: 640, height: 1500 });
  await page.clock.setFixedTime(NOW);
  await mockTauri(page, {
    get_language: { setting: "ja", lang: "ja" },
    get_stats: events(),
    get_active_days: {},
    save_active_days: null,
    get_snapshot: { aggregate: "idle", sessions: [], rate_limits: null },
    update_status: { current: "0.1.14", latest: null, newer: false, checked_at: null, error: null, release_url: null },
    get_usage_status: null,
    get_shortcuts: { focus_urgent: null, toggle_visible: null },
  });
  await page.goto("/settings.html#stats");

  const numbers = page.locator("#stats-numbers");
  await expect(numbers.locator("dd").nth(0)).toHaveText("2");
  await expect(numbers.locator("dd").nth(1)).toHaveText("2");
  await expect(numbers.locator("dd").nth(2)).toHaveText("50分");
  await expect(page.locator("#stats-days-group")).toBeHidden();
  await expect(page.locator("#stats-tools .name").first()).toHaveText("Read");
  await expect(page.locator("#stats-tools .row")).toHaveCount(14);
  await expect(page.locator("#stats-marimo-total")).toHaveText("累計 2時間");
  await page.screenshot({ path: info.outputPath("stats-today.png"), fullPage: true });

  await page.getByText("7 日間").click();
  await expect(numbers.locator("dd").nth(0)).toHaveText("3");
  await expect(page.locator("#stats-days .col")).toHaveCount(7);
  await page.screenshot({ path: info.outputPath("stats-week.png"), fullPage: true });

  await page.getByText("30 日間").click();
  await expect(page.locator("#stats-days .col")).toHaveCount(30);
  await page.emulateMedia({ colorScheme: "dark" });
  await page.screenshot({ path: info.outputPath("stats-month-dark.png"), fullPage: true });
});
