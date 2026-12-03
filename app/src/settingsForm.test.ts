import { afterEach, describe, expect, it } from "vitest";

import { DEFAULT_BUBBLE_SETTINGS } from "./bubbleSettings";
import { setLang } from "./i18n";
import { DEFAULT_PANEL_DISPLAY } from "./panelModel";
import {
  bubbleSecondsLabel,
  bubbleSecondsOptions,
  formatShortcut,
  formValues,
  opacityPercent,
  requestFor,
  shortcutFromKeyEvent,
  type FormControl,
  type ShortcutKeyInput,
} from "./settingsForm";
import type { SettingsRequest, SettingsState } from "./settingsProtocol";

const STATE: SettingsState = {
  display: { ...DEFAULT_PANEL_DISPLAY, panel_style: "collapsed", row_order: "status", panel_opacity: 0.35000000000000003, panel_scale: 1.15 },
  bubble: { ...DEFAULT_BUBBLE_SETTINGS, bubble_done: false, bubble_seconds: 30 },
  characters: [
    { id: "koharu", name: "小春" },
    { id: "clawd", name: "Clawd" },
  ],
  character: "clawd",
  scale: 1.5,
  autostart: false,
  usage_refresh_minutes: 10,
  usage_tools: { claude: true, codex: false, antigravity: true },
  language: "en",
  error: null,
};

afterEach(() => setLang("ja"));

describe("opacityPercent", () => {
  it("rounds to a whole percent and keeps it in range", () => {
    const cases: [number, number][] = [
      [0.8, 80],
      [0.35000000000000003, 35],
      [1, 100],
      [0.05, 20],
      [-1, 20],
      [3, 100],
      [Number.NaN, 80],
      [Number.POSITIVE_INFINITY, 80],
    ];
    for (const [opacity, percent] of cases) {
      expect(opacityPercent(opacity), String(opacity)).toBe(percent);
    }
  });
});

describe("bubble seconds choices", () => {
  it("labels each choice and adds a saved value that is not one of them", () => {
    const cases: [number, string[]][] = [
      [30, ["閉じるまで", "10 秒", "30 秒", "1 分", "5 分"]],
      [45, ["閉じるまで", "10 秒", "30 秒", "45 秒", "1 分", "5 分"]],
      [600, ["閉じるまで", "10 秒", "30 秒", "1 分", "5 分", "10 分"]],
    ];
    for (const [current, labels] of cases) {
      expect(bubbleSecondsOptions(current).map(bubbleSecondsLabel), String(current)).toEqual(labels);
    }
  });
});

describe("formValues", () => {
  it("maps the state onto the form controls by name", () => {
    expect(formValues(STATE)).toEqual({
      language: "en",
      show_character: true,
      panel_collapsed: true,
      hide_keeps_limits: false,
      show_numbers: false,
      show_projection: true,
      row_order: "status",
      panel_opacity: "35",
      panel_scale: "1.15",
      tint_strength: "100",
      bubble_waiting: true,
      bubble_done: false,
      bubble_error: true,
      bubble_seconds: "30",
      character: "clawd",
      scale: "1.5",
      autostart: false,
      usage_refresh_minutes: "10",
      usage_claude: true,
      usage_codex: false,
      usage_antigravity: true,
    });
  });
});

describe("requestFor", () => {
  it("turns a control change into the request for the main window", () => {
    const control = (name: string, value = "on", checked = false): FormControl => ({ name, value, checked });
    const cases: [string, FormControl, "input" | "change", SettingsRequest | null][] = [
      ["checkbox", control("show_character", "on", true), "change", { kind: "display", patch: { show_character: true } }],
      ["checkbox input", control("show_character", "on", true), "input", null],
      ["hide list", control("panel_collapsed", "on", true), "change", { kind: "display", patch: { panel_style: "collapsed" } }],
      ["show list", control("panel_collapsed", "on", false), "change", { kind: "display", patch: { panel_style: "detail" } }],
      ["order", control("row_order", "updated", true), "change", { kind: "display", patch: { row_order: "updated" } }],
      ["opacity drag", control("panel_opacity", "35"), "input", { kind: "display-preview", patch: { panel_opacity: 0.35 } }],
      ["opacity release", control("panel_opacity", "35"), "change", { kind: "display", patch: { panel_opacity: 0.35 } }],
      ["tint drag", control("tint_strength", "150"), "input", { kind: "display-preview", patch: { tint_strength: 1.5 } }],
      ["tint release", control("tint_strength", "150"), "change", { kind: "display", patch: { tint_strength: 1.5 } }],
      ["panel size drag", control("panel_scale", "1.05"), "input", { kind: "display", patch: { panel_scale: 1.05 } }],
      ["panel size release", control("panel_scale", "1.05"), "change", null],
      ["bubble kind", control("bubble_error"), "change", { kind: "bubble", patch: { bubble_error: false } }],
      ["bubble seconds", control("bubble_seconds", "300"), "change", { kind: "bubble", patch: { bubble_seconds: 300 } }],
      ["bad seconds", control("bubble_seconds", "1.5"), "change", null],
      ["character", control("character", "clawd"), "change", { kind: "character", id: "clawd" }],
      ["scale drag", control("scale", "1.7"), "input", { kind: "scale", scale: 1.7 }],
      ["scale release", control("scale", "1.7"), "change", null],
      ["autostart", control("autostart", "on", true), "change", { kind: "autostart", enabled: true }],
      [
        "usage refresh",
        control("usage_refresh_minutes", "15"),
        "change",
        { kind: "usage-refresh", minutes: 15 },
      ],
      ["bad usage refresh", control("usage_refresh_minutes", "-1"), "change", null],
      ["usage tool", control("usage_antigravity"), "change", { kind: "usage-tools", patch: { antigravity: false } }],
      ["language", control("language", "ja"), "change", { kind: "language", setting: "ja" }],
      ["language input", control("language", "ja"), "input", null],
      ["unknown language", control("language", "fr"), "change", null],
      ["unknown control", control("other"), "change", null],
    ];
    for (const [label, c, phase, expected] of cases) {
      expect(requestFor(c, phase), label).toEqual(expected);
    }
  });
});

describe("shortcuts", () => {
  it("builds shortcut strings from modified key events and formats them per OS", () => {
    const key = (code: string, mods: Partial<ShortcutKeyInput> = {}): ShortcutKeyInput => ({
      code,
      metaKey: false,
      ctrlKey: false,
      altKey: false,
      shiftKey: false,
      ...mods,
    });
    const cases: [string, ShortcutKeyInput, boolean, string | null][] = [
      ["mac cmd+shift+m", key("KeyM", { metaKey: true, shiftKey: true }), true, "Shift+Command+M"],
      ["win ctrl+alt+space", key("Space", { ctrlKey: true, altKey: true }), false, "Control+Alt+Space"],
      ["no modifier rejected", key("KeyM"), true, null],
      ["shift alone rejected", key("KeyA", { shiftKey: true }), false, null],
      ["modifier alone rejected", key("MetaLeft", { metaKey: true }), true, null],
      ["function key", key("F12", { ctrlKey: true }), false, "Control+F12"],
      ["unknown code", key("Unidentified", { ctrlKey: true }), false, null],
    ];
    for (const [label, input, isMac, expected] of cases) {
      expect(shortcutFromKeyEvent(input, isMac), label).toBe(expected);
    }
    expect(formatShortcut("Shift+Command+M", true)).toBe("⇧ ⌘ M");
    expect(formatShortcut("Control+Alt+Space", false)).toBe("Ctrl+Alt+Space");
    expect(formatShortcut(null, true)).toBe("未設定");
    setLang("en");
    expect(formatShortcut(null, false)).toBe("Not set");
  });
});
