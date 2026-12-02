import { invoke } from "@tauri-apps/api/core";

import { activeTotal, LOOKBACK_MS, summarize, totalFrom, type StatEvent } from "./stats";

/**
 * 終わった日の動いていた時間を active-days.json へ移し、記録を始めてからの累計を返す。
 * 記録のファイルは RETENTION_DAYS で消えるので、統計の欄を開かない間もウィジェットから定期的に呼ぶ。
 */
export async function syncActiveTotal(live: ReadonlySet<string>): Promise<number> {
  const now = Date.now();
  const saved = await invoke<Record<string, number>>("get_active_days");
  const from = totalFrom(saved, now);
  const events = await invoke<StatEvent[]>("get_stats", { sinceMs: from - LOOKBACK_MS });
  const { totalMs, fresh } = activeTotal(saved, summarize(events, from, now, live).days, now);
  if (Object.keys(fresh).length > 0) await invoke("save_active_days", { days: { ...saved, ...fresh } });
  return totalMs;
}
