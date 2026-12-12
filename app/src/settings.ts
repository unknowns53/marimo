import { invoke } from "@tauri-apps/api/core";
import { emitTo, listen } from "@tauri-apps/api/event";

import {
  LANGUAGE_EVENT,
  setLang,
  t,
  translateDocument,
  type LanguageState,
} from "./i18n";
import {
  PANEL_OPACITY_MAX,
  PANEL_OPACITY_MIN,
  PANEL_SCALE_MAX,
  PANEL_SCALE_MIN,
  TINT_MAX,
  TINT_MIN,
  type PanelDisplay,
} from "./panelModel";
import { SCALE_MAX, SCALE_MIN } from "./scale";
import {
  bubbleSecondsLabel,
  bubbleSecondsOptions,
  formatShortcut,
  formValues,
  OPACITY_STEP_PERCENT,
  opacityPercent,
  requestFor,
  panelScaleLabel,
  scaleLabel,
  shortcutFromKeyEvent,
  TINT_STEP_PERCENT,
  tintPercent,
  usageRefreshLabel,
  usageRefreshOptions,
} from "./settingsForm";
import {
  MAIN_WINDOW,
  SECTION_EVENT,
  SETTINGS_REQUEST_EVENT,
  SETTINGS_STATE_EVENT,
  UPDATE_PROGRESS_EVENT,
  UPDATE_STATUS_EVENT,
  USAGE_STATUS_EVENT,
  type SettingsRequest,
  type SettingsState,
  type Shortcuts,
  type ToolUsageStatus,
  type UpdateProgress,
  type UpdateStatus,
  type UsageStatus,
} from "./settingsProtocol";
import { bindStats, renderStatsAgain, setStatsShown } from "./statsView";

const SCALE_STEP = 0.1;
const PANEL_SCALE_STEP = 0.05;
const IS_MAC = navigator.userAgent.includes("Mac");

const $ = <T extends HTMLElement>(id: string) => document.getElementById(id) as T;
const form = $<HTMLFormElement>("settings");
const opacityInput = $<HTMLInputElement>("panel-opacity");
const scaleInput = $<HTMLInputElement>("scale");
const panelScaleInput = $<HTMLInputElement>("panel-scale");
const tintInput = $<HTMLInputElement>("tint-strength");
// 動かしている間は見た目だけを変え、離したときに保存するスライダー。
const previewInputs = [opacityInput, tintInput];
const bubbleSecondsSelect = $<HTMLSelectElement>("bubble-seconds");
const characterSelect = $<HTMLSelectElement>("character-select");
const usageRefreshSelect = $<HTMLSelectElement>("usage-refresh");
const resetPositionButton = $<HTMLButtonElement>("reset-position");
const refreshUsageButton = $<HTMLButtonElement>("refresh-usage");
const usageMetaNodes = {
  claude: $("usage-status-claude"),
  codex: $("usage-status-codex"),
  antigravity: $("usage-status-antigravity"),
};
const shortcutButtons = [...document.querySelectorAll<HTMLButtonElement>("[data-shortcut]")];
const shortcutClearButtons = [...document.querySelectorAll<HTMLButtonElement>("[data-shortcut-clear]")];
const shortcutStatusNode = $("shortcut-status");
const sectionButtons = [...document.querySelectorAll<HTMLButtonElement>("#sections [data-section]")];
const versionNode = $("version");
const latestNode = $("latest");
const checkedAtNode = $("checked-at");
const checkedAtLabel = $("checked-at-label");
const updateSummary = $("update-summary");
const checkButton = $<HTMLButtonElement>("check-update");
const installButton = $<HTMLButtonElement>("install-update");
const releaseNotesButton = $<HTMLButtonElement>("open-release-notes");
const updateStatus = $("update-status");
const settingsErrorNode = $("settings-error");
const confirmDialog = $<HTMLDialogElement>("confirm-update");
const confirmTitle = $("confirm-update-title");

let state: SettingsState | null = null;
// つまみを動かしている間のスライダー。前の値の反映が遅れて届いても、つまみを引き戻さない。
const dragging = new Set<string>();
let update: UpdateStatus | null = null;
let usageStatus: UsageStatus | null = null;
let shortcuts: Shortcuts = { focus_urgent: null, toggle_visible: null };
let recording: keyof Shortcuts | null = null;
let installing = false;

function request(r: SettingsRequest): void {
  void emitTo(MAIN_WINDOW, SETTINGS_REQUEST_EVENT, r).catch((e) => console.error("settings request", e));
}

// 背景の不透明度と色の濃さは、動かしている間は見た目だけを変えている。動かし終えたら今の値を保存させ、手元の状態も
// 先に合わせておく。合わせないと、保存した値が届くまでの描き直しでつまみが前の値へ戻る。離したときと change の
// 両方から呼ばれるので、手元の状態と同じ値なら保存を求めない。
function commitPreview(input: HTMLInputElement): void {
  if (!state) return;
  const r = requestFor({ name: input.name, value: input.value, checked: false }, "change");
  if (r?.kind !== "display") return;
  const display = state.display;
  if (Object.entries(r.patch).every(([k, v]) => display[k as keyof PanelDisplay] === v)) return;
  request(r);
  state = { ...state, display: { ...display, ...r.patch } };
}

function render(next: SettingsState): void {
  state = next;
  fillSelect(
    bubbleSecondsSelect,
    bubbleSecondsOptions(next.bubble.bubble_seconds).map((s) => [String(s), bubbleSecondsLabel(s)]),
  );
  fillSelect(
    characterSelect,
    next.characters.map((c) => [c.id, c.name]),
  );
  fillSelect(
    usageRefreshSelect,
    usageRefreshOptions(next.usage_refresh_minutes).map((m) => [String(m), usageRefreshLabel(m)]),
  );
  const values = formValues(next);
  for (const el of form.elements) {
    if (!(el instanceof HTMLInputElement || el instanceof HTMLSelectElement)) continue;
    const value = values[el.name];
    if (value === undefined) continue;
    el.disabled = value === null;
    if (value === null || dragging.has(el.name)) continue;
    if (el instanceof HTMLInputElement && el.type === "checkbox") el.checked = value === true;
    else if (el instanceof HTMLInputElement && el.type === "radio") el.checked = el.value === value;
    else el.value = String(value);
  }
  showRangeValues();
  renderUsageStatus();
  settingsErrorNode.textContent = next.error ?? "";
  settingsErrorNode.hidden = next.error === null;
}

// 選択肢を作り直すと開いている一覧が閉じるので、内容が変わったときだけ作り直す。
function fillSelect(select: HTMLSelectElement, options: [string, string][]): void {
  const current = [...select.options].map((o) => [o.value, o.text]);
  if (JSON.stringify(current) === JSON.stringify(options)) return;
  select.replaceChildren(...options.map(([value, text]) => new Option(text, value)));
}

function showRangeValues(): void {
  for (const [input, text] of [
    [opacityInput, `${opacityInput.value}%`],
    [tintInput, `${tintInput.value}%`],
    [scaleInput, scaleLabel(Number(scaleInput.value))],
    [panelScaleInput, panelScaleLabel(Number(panelScaleInput.value))],
  ] as const) {
    const output = form.querySelector(`output[data-for="${input.name}"]`);
    if (output) output.textContent = text;
  }
}

function bindForm(): void {
  opacityInput.min = String(opacityPercent(PANEL_OPACITY_MIN));
  opacityInput.max = String(opacityPercent(PANEL_OPACITY_MAX));
  opacityInput.step = String(OPACITY_STEP_PERCENT);
  tintInput.min = String(tintPercent(TINT_MIN));
  tintInput.max = String(tintPercent(TINT_MAX));
  tintInput.step = String(TINT_STEP_PERCENT);
  scaleInput.min = String(SCALE_MIN);
  scaleInput.max = String(SCALE_MAX);
  scaleInput.step = String(SCALE_STEP);
  panelScaleInput.min = String(PANEL_SCALE_MIN);
  panelScaleInput.max = String(PANEL_SCALE_MAX);
  panelScaleInput.step = String(PANEL_SCALE_STEP);
  form.addEventListener("submit", (e) => e.preventDefault());
  for (const phase of ["input", "change"] as const) {
    form.addEventListener(phase, (e) => {
      const target = e.target;
      if (!(target instanceof HTMLInputElement || target instanceof HTMLSelectElement)) return;
      if (target.type === "range") showRangeValues();
      if (phase === "change" && target instanceof HTMLInputElement && previewInputs.includes(target)) {
        commitPreview(target);
        return;
      }
      const r = requestFor(
        { name: target.name, value: target.value, checked: target instanceof HTMLInputElement && target.checked },
        phase,
      );
      if (r) request(r);
    });
  }
  for (const input of [...previewInputs, scaleInput, panelScaleInput]) {
    input.addEventListener("pointerdown", () => dragging.add(input.name));
  }
  const release = (): void => {
    if (dragging.size === 0) return;
    for (const input of previewInputs) if (dragging.has(input.name)) commitPreview(input);
    dragging.clear();
    if (state) render(state);
  };
  // ウィンドウの外で離したときや、つまみの操作が取り消されたときは pointerup が届かないことがある。
  document.addEventListener("pointerup", release);
  window.addEventListener("pointercancel", release);
  window.addEventListener("blur", release);
  resetPositionButton.addEventListener("click", () => {
    void invoke("reset_window_position").catch((e) => console.error("reset position", e));
  });
  refreshUsageButton.addEventListener("click", () => {
    void invoke("refresh_usage_now").catch((e) => console.error("refresh usage", e));
  });
}

function showSection(id: string): void {
  if (recording) stopRecording();
  if (!sectionButtons.some((b) => b.dataset.section === id)) id = sectionButtons[0].dataset.section ?? "";
  for (const button of sectionButtons) {
    const current = button.dataset.section === id;
    button.setAttribute("aria-current", String(current));
    $(`section-${button.dataset.section ?? ""}`).hidden = !current;
  }
  setStatsShown(id === "stats");
}

function bindSections(): void {
  for (const button of sectionButtons) {
    button.addEventListener("click", () => showSection(button.dataset.section ?? ""));
  }
  // トレイの「X に更新できます」から開いたときは settings.html#update で開く。
  showSection(location.hash.slice(1));
}

function showStatus(text: string, error = false): void {
  updateStatus.textContent = text;
  updateStatus.classList.toggle("error", error);
}

const EN_MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

function clock(ms: number): string {
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, "0");
  const time = `${pad(d.getHours())}:${pad(d.getMinutes())}`;
  return t(`${d.getMonth() + 1}/${d.getDate()} ${time}`, `${EN_MONTHS[d.getMonth()]} ${d.getDate()}, ${time}`);
}

function formatToolUsage(status: ToolUsageStatus): { text: string; error: boolean } {
  if (status.refreshing) return { text: t("取得しています…", "Refreshing…"), error: false };
  if (status.error) return { text: status.error, error: true };
  if (status.updated_at !== null) {
    const when = clock(status.updated_at);
    return { text: t(`${when} 更新`, `Updated ${when}`), error: false };
  }
  return { text: "", error: false };
}

function renderUsageStatus(): void {
  const anyEnabled = state
    ? state.usage_tools.claude || state.usage_tools.codex || state.usage_tools.antigravity
    : true;
  const refreshing = usageStatus
    ? usageStatus.claude.refreshing || usageStatus.codex.refreshing || usageStatus.antigravity.refreshing
    : false;
  refreshUsageButton.disabled = !anyEnabled || refreshing;
  refreshUsageButton.textContent = refreshing ? t("再取得しています…", "Refreshing…") : t("今すぐ再取得", "Refresh Now");
  if (!usageStatus) return;
  for (const key of ["claude", "codex", "antigravity"] as const) {
    const node = usageMetaNodes[key];
    // チェックを外したツールは再取得しないので、前の時刻を出しても今の状態を表さない。
    const info = state && !state.usage_tools[key] ? { text: "", error: false } : formatToolUsage(usageStatus[key]);
    node.textContent = info.text;
    node.classList.toggle("error", info.error);
  }
}

function renderShortcuts(): void {
  for (const button of shortcutButtons) {
    const key = button.dataset.shortcut as keyof Shortcuts;
    const isRec = recording === key;
    const value = shortcuts[key];
    button.classList.toggle("recording", isRec);
    button.classList.toggle("empty", !isRec && !value);
    button.textContent = isRec
      ? t("キーを押してください…", "Press shortcut…")
      : formatShortcut(value, IS_MAC);
  }
  for (const button of shortcutClearButtons) {
    const key = button.dataset.shortcutClear as keyof Shortcuts;
    button.disabled = !shortcuts[key];
  }
}

function stopRecording(): void {
  recording = null;
  renderShortcuts();
}

async function saveShortcuts(next: Shortcuts): Promise<void> {
  shortcutStatusNode.textContent = "";
  try {
    shortcuts = await invoke<Shortcuts>("set_shortcuts", { shortcuts: next });
  } catch (e) {
    shortcutStatusNode.textContent = String(e);
  }
  renderShortcuts();
}

function bindShortcuts(): void {
  for (const button of shortcutButtons) {
    button.addEventListener("click", () => {
      const key = button.dataset.shortcut as keyof Shortcuts;
      shortcutStatusNode.textContent = "";
      recording = recording === key ? null : key;
      renderShortcuts();
    });
  }
  for (const button of shortcutClearButtons) {
    button.addEventListener("click", () => {
      const key = button.dataset.shortcutClear as keyof Shortcuts;
      if (recording === key) recording = null;
      void saveShortcuts({ ...shortcuts, [key]: null });
    });
  }
  document.addEventListener("keydown", (e) => {
    // Tab は記録せず、記録をやめて次の部品へ移れるようにする。
    if (recording && e.key === "Tab") {
      stopRecording();
      return;
    }
    if (recording) {
      e.preventDefault();
      e.stopPropagation();
      if (e.key === "Escape") {
        stopRecording();
        return;
      }
      if ((e.key === "Backspace" || e.key === "Delete") && !e.metaKey && !e.ctrlKey && !e.altKey && !e.shiftKey) {
        const key = recording;
        recording = null;
        void saveShortcuts({ ...shortcuts, [key]: null });
        return;
      }
      const next = shortcutFromKeyEvent(e, IS_MAC);
      if (!next) {
        // 修飾キーだけを押している途中は、組み合わせが揃うのを待つ。
        if (!["Shift", "Control", "Alt", "Meta", "OS"].includes(e.key)) {
          shortcutStatusNode.textContent = t(
            "この組み合わせは使えません。Ctrl、Alt、Cmd（Windows キー）のいずれかと、文字・数字・ファンクションキーなどを一緒に押してください。",
            "This combination cannot be used. Press a letter, digit, function key or similar together with Ctrl, Alt or Cmd (the Windows key).",
          );
        }
        return;
      }
      const key = recording;
      recording = null;
      void saveShortcuts({ ...shortcuts, [key]: next });
      return;
    }
    if (e.key === "Escape" && !confirmDialog.open) {
      e.preventDefault();
      void invoke("close_settings").catch((err) => console.error("close settings", err));
    }
  });
}

function renderUpdate(status: UpdateStatus): void {
  update = status;
  versionNode.textContent = status.current;
  latestNode.textContent =
    status.latest ?? (status.error ? t("不明", "Unknown") : t("確認していません", "Not checked yet"));
  checkedAtNode.textContent = status.checked_at === null ? "" : clock(status.checked_at);
  checkedAtNode.hidden = checkedAtLabel.hidden = status.checked_at === null;
  const target = status.newer ? status.latest : null;
  installButton.hidden = target === null;
  installButton.textContent = target ? t(`${target} に更新`, `Update to ${target}`) : "";
  releaseNotesButton.hidden = status.release_url === null;
  updateSummary.textContent = target
    ? t(`${target} に更新できます`, `Update Available: ${target}`)
    : t("現在のバージョンと確認", "Current version and checks");
  updateSummary.classList.toggle("note", target !== null);
  if (!installing) showStatus(status.error ?? "", status.error !== null);
}

async function checkUpdate(): Promise<void> {
  checkButton.disabled = true;
  checkButton.textContent = t("確認しています…", "Checking…");
  try {
    const status = await invoke<UpdateStatus>("check_update");
    // 確認の間に更新を始めていたら、更新のボタンを差し替えない。
    if (!installing) renderUpdate(status);
  } catch (e) {
    if (!installing) showStatus(String(e), true);
  } finally {
    checkButton.disabled = installing;
    checkButton.textContent = t("更新を確認", "Check for Updates");
  }
}

// 成功するとアプリが終了して起動し直すので、install_update は戻ってこないことがある。
async function installUpdate(version: string): Promise<void> {
  installing = true;
  checkButton.disabled = true;
  installButton.disabled = true;
  showStatus("");
  try {
    await invoke("install_update", { version });
  } catch (e) {
    showStatus(String(e), true);
    checkButton.disabled = false;
    installButton.disabled = false;
    installing = false;
  }
}

function bindUpdate(): void {
  checkButton.addEventListener("click", () => void checkUpdate());
  releaseNotesButton.addEventListener("click", () => {
    void invoke("open_release_notes").catch((e) => console.error("release notes", e));
  });
  installButton.addEventListener("click", () => {
    if (!update?.newer || !update.latest) return;
    confirmTitle.textContent = t(`${update.latest} に更新`, `Update to ${update.latest}`);
    confirmDialog.dataset.version = update.latest;
    confirmDialog.returnValue = "";
    confirmDialog.showModal();
  });
  confirmDialog.addEventListener("close", () => {
    const version = confirmDialog.dataset.version;
    if (confirmDialog.returnValue === "ok" && version) void installUpdate(version);
  });
}

// 地の文の日本語は最初の translateDocument で data-ja に写すので、コードが文言を書き換える前に一度呼ぶ。
function applyLanguage(language: LanguageState): void {
  setLang(language.lang);
  translateDocument();
  if (state) render(state);
  if (update) renderUpdate(update);
  renderUsageStatus();
  renderShortcuts();
  renderStatsAgain();
}

async function start(): Promise<void> {
  await listen<LanguageState>(LANGUAGE_EVENT, (e) => applyLanguage(e.payload));
  applyLanguage(await invoke<LanguageState>("get_language").catch((): LanguageState => ({ setting: "auto", lang: "ja" })));
  bindStats();
  bindSections();
  bindForm();
  bindShortcuts();
  bindUpdate();
  await listen<SettingsState>(SETTINGS_STATE_EVENT, (e) => render(e.payload));
  await listen<UpdateProgress>(UPDATE_PROGRESS_EVENT, (e) => showStatus(e.payload.message));
  // 更新を始めた後は、裏の定期の確認が届いても更新のボタンを差し替えない。
  await listen<UpdateStatus>(UPDATE_STATUS_EVENT, (e) => {
    if (!installing) renderUpdate(e.payload);
  });
  await listen<UsageStatus>(USAGE_STATUS_EVENT, (e) => {
    usageStatus = e.payload;
    renderUsageStatus();
  });
  await listen<string>(SECTION_EVENT, (e) => showSection(e.payload));
  // 聞き始めてから求めないと、返ってきた状態を取りこぼす。
  request({ kind: "sync" });
  const [upd, usage, sc] = await Promise.all([
    invoke<UpdateStatus>("update_status"),
    invoke<UsageStatus>("get_usage_status").catch(() => null),
    invoke<Shortcuts>("get_shortcuts").catch((): Shortcuts => ({ focus_urgent: null, toggle_visible: null })),
  ]);
  renderUpdate(upd);
  usageStatus = usage;
  renderUsageStatus();
  shortcuts = sc;
  renderShortcuts();
}

void start();
