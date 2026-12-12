use std::env;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

use crate::paths::user_home;
use crate::state::{CodexRateLimits, CodexRateWindow, CodexTokenUsage, clean_title};
use crate::time::parse_rfc3339_utc_ms;
use crate::transcript::{complete_lines, contains, search_tail};

/// Codex の設定とデータを置くフォルダ。Codex と同じく CODEX_HOME があればそれを、なければ ~/.codex を使う。
pub fn codex_home() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("CODEX_HOME").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    user_home().map(|h| h.join(".codex"))
}

/// rollout の末尾から読み取れたもの。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RolloutTail {
    pub usage: Option<CodexTokenUsage>,
    pub rate_limits: Option<CodexRateLimits>,
}

// 項目名は codex-rs/protocol/src/protocol.rs の TokenCountEvent、TokenUsageInfo、
// RateLimitSnapshot、RateLimitWindow に従う。rollout の各行はこれを payload に入れ、
// type を event_msg、payload.type を token_count として書く。
#[derive(Deserialize)]
struct Line {
    timestamp: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    payload: Option<Payload>,
}

#[derive(Deserialize)]
struct Payload {
    #[serde(rename = "type")]
    kind: Option<String>,
    info: Option<Info>,
    rate_limits: Option<Limits>,
}

#[derive(Deserialize)]
struct Info {
    last_token_usage: Option<Usage>,
    model_context_window: Option<i64>,
}

#[derive(Deserialize)]
struct Usage {
    #[serde(default)]
    total_tokens: i64,
}

#[derive(Deserialize)]
struct Limits {
    primary: Option<Window>,
    secondary: Option<Window>,
    plan_type: Option<Value>,
}

#[derive(Deserialize)]
struct Window {
    used_percent: f64,
    window_minutes: Option<i64>,
    resets_at: Option<i64>,
}

/// rollout の末尾から、最後の token_count の使用量と利用制限を探す。token_count は info か
/// rate_limits の片方だけを持つことがあるので、それぞれ最後に値を持つ行から取る。
pub fn read_rollout_tail(path: &Path, now_ms: u64) -> io::Result<RolloutTail> {
    search_tail(path, |buf, head| {
        let tail = scan(buf, head, now_ms);
        let found = tail.usage.is_some();
        (tail, found)
    })
}

/// 承認を求める操作を、利用者ではなく自動レビュー（approvals_reviewer が auto_review）が判断するかを、
/// rollout の最後の turn_context から読む。読む範囲に turn_context が無ければ None を返す。画像生成の画像は
/// rollout に埋め込まれるので、ターンの途中では turn_context が末尾から数 MB 離れることがある。Codex は自動レビューへ回す承認でも、その前に PermissionRequest の
/// フックを呼ぶ（codex-cli 0.177 で、PermissionRequest の直後に自動レビューの会話が始まり、数秒で終わると
/// ツールが動くことを確認した）。turn_context はターンごとに書かれ、その時点の会話全体の設定を持つので、
/// アプリやツールごとの上書きと、自動レビューから利用者へ回した承認は見分けられない。
pub fn auto_review(path: &Path) -> Option<bool> {
    #[derive(Deserialize)]
    struct Context {
        #[serde(rename = "type")]
        kind: String,
        payload: ContextPayload,
    }
    #[derive(Deserialize)]
    struct ContextPayload {
        approvals_reviewer: Option<String>,
    }
    let reviewer = search_tail(path, |buf, head| {
        let reviewer = complete_lines(buf, head)
            .into_iter()
            .rev()
            .filter(|l| contains(l, b"\"turn_context\""))
            .filter_map(|l| serde_json::from_slice::<Context>(l).ok())
            .find(|c| c.kind == "turn_context")
            .map(|c| c.payload.approvals_reviewer);
        let found = reviewer.is_some();
        (reviewer.map(|r| r.as_deref() == Some("auto_review")), found)
    });
    reviewer.ok().flatten()
}

fn scan(buf: &[u8], starts_at_file_head: bool, now_ms: u64) -> RolloutTail {
    let mut tail = RolloutTail::default();
    let token_counts = complete_lines(buf, starts_at_file_head)
        .into_iter()
        .rev()
        .filter(|l| contains(l, b"\"token_count\""))
        .filter_map(parse_token_count);
    for (timestamp, payload) in token_counts {
        if tail.usage.is_none() {
            tail.usage = payload.info.as_ref().and_then(|info| {
                Some(CodexTokenUsage {
                    last_total_tokens: info.last_token_usage.as_ref()?.total_tokens,
                    model_context_window: info.model_context_window.filter(|w| *w > 0),
                })
            });
        }
        if tail.rate_limits.is_none() {
            tail.rate_limits = payload
                .rate_limits
                .and_then(|l| rate_limits(l, timestamp?, now_ms));
        }
        if tail.usage.is_some() && tail.rate_limits.is_some() {
            break;
        }
    }
    tail
}

fn parse_token_count(bytes: &[u8]) -> Option<(Option<u64>, Payload)> {
    let line: Line = serde_json::from_slice(bytes).ok()?;
    let payload = line.payload?;
    if line.kind.as_deref() != Some("event_msg") || payload.kind.as_deref() != Some("token_count") {
        return None;
    }
    let timestamp = line.timestamp.as_deref().and_then(parse_rfc3339_utc_ms);
    Some((timestamp, payload))
}

// primary が 5 時間のウィンドウとは限らない（プランによっては primary が 7 日で secondary が null になる）ので、
// primary と secondary の区別は捨てて、値のあるウィンドウだけを並べる。
fn rate_limits(limits: Limits, observed_at: u64, now_ms: u64) -> Option<CodexRateLimits> {
    let windows: Vec<CodexRateWindow> = [limits.primary, limits.secondary]
        .into_iter()
        .flatten()
        .map(|w| CodexRateWindow {
            window_minutes: w.window_minutes.and_then(|m| u64::try_from(m).ok()),
            used_percentage: w.used_percent,
            resets_at: w.resets_at,
        })
        .collect();
    (!windows.is_empty()).then(|| CodexRateLimits {
        windows,
        plan_type: limits
            .plan_type
            .as_ref()
            .and_then(Value::as_str)
            .map(str::to_owned),
        observed_at,
        updated_at: now_ms,
    })
}

// 項目名は `codex app-server` の account/rateLimits/read の応答に従う。rollout の token_count と
// 同じ値を camelCase の名前で持つ。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountRateLimits {
    rate_limits: Option<AccountLimits>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountLimits {
    primary: Option<AccountWindow>,
    secondary: Option<AccountWindow>,
    plan_type: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountWindow {
    used_percent: f64,
    window_duration_mins: Option<i64>,
    resets_at: Option<i64>,
}

/// `codex app-server` の account/rateLimits/read の result を読む。値はその場で問い合わせたものなので、
/// 読んだ時刻を観測の時刻にする。
pub fn rate_limits_from_account(result: &Value, now_ms: u64) -> Option<CodexRateLimits> {
    let limits = AccountRateLimits::deserialize(result).ok()?.rate_limits?;
    let window = |w: AccountWindow| Window {
        used_percent: w.used_percent,
        window_minutes: w.window_duration_mins,
        resets_at: w.resets_at,
    };
    let limits = Limits {
        primary: limits.primary.map(window),
        secondary: limits.secondary.map(window),
        plan_type: limits.plan_type,
    };
    rate_limits(limits, now_ms, now_ms)
}

/// rollout の先頭の session_meta のうち、誰が会話を始めたかを表す値。
pub struct SessionMeta {
    /// 会話を始めたクライアントの名前。値は Codex のドキュメントに無く、app-server を通して始めた会話では、
    /// クライアントが initialize で名乗った clientInfo.name が入る。
    pub originator: String,
    /// 会話ができた経緯。codex-cli 0.177 のローカルの rollout で、利用者が始めた会話の "user" のほか、
    /// サイドチャットの "tui_side_chat"、サブエージェントの "subagent"、自動レビューの "guardian_review" を
    /// 確認した。サブエージェントや自動レビューも、親の会話と同じ originator を書く。codex-cli 0.159.3 の rollout には無かった。
    pub thread_source: Option<String>,
    /// サイドチャットの元の会話の id。
    pub forked_from_id: Option<String>,
}

impl SessionMeta {
    /// サイドチャットなら、元の会話の id を返す。
    pub fn side_chat_of(&self) -> Option<&str> {
        (self.thread_source.as_deref() == Some("tui_side_chat"))
            .then_some(self.forked_from_id.as_deref())
            .flatten()
            .filter(|id| !id.is_empty())
    }

    /// 利用者が自分で開いたクライアントで、自分で始めた会話かを判断する。macOS と Windows のローカルの rollout で、
    /// デスクトップアプリが "Codex Desktop" を、端末の Codex CLI が "codex-tui" を、VS Code の拡張機能が
    /// "codex_vscode" を書くことを確認した。`codex exec`（"codex_exec"）や、Claude Code から作業を任された
    /// codex-async（"codex-async-bridge"）と Codex プラグイン（"Claude Code"）のように、プログラムから始めた
    /// 会話はここに入らない。サイドチャットは利用者が開くが、元の会話の画面の中で動くので、行を分けない。
    pub fn started_by_hand(&self) -> bool {
        matches!(
            self.originator.as_str(),
            "Codex Desktop" | "codex-tui" | "codex_vscode"
        ) && self.thread_source.as_deref().is_none_or(|s| s == "user")
    }
}

/// rollout の先頭の session_meta を読む。先頭の行は基本の指示を含んで 20 KB ほどになるので、
/// 64 KB まで読んで行が終わらなければ諦める。
pub fn session_meta(path: &Path) -> Option<SessionMeta> {
    #[derive(Deserialize)]
    struct Meta {
        #[serde(rename = "type")]
        kind: String,
        payload: MetaPayload,
    }
    #[derive(Deserialize)]
    struct MetaPayload {
        originator: Option<String>,
        thread_source: Option<String>,
        forked_from_id: Option<String>,
    }
    const HEAD_LIMIT: u64 = 64 * 1024;
    let mut head = Vec::new();
    let read = File::open(path).and_then(|f| f.take(HEAD_LIMIT).read_to_end(&mut head));
    let end = read.ok().and(head.iter().position(|b| *b == b'\n'))?;
    let meta = serde_json::from_slice::<Meta>(&head[..end])
        .ok()
        .filter(|m| m.kind == "session_meta")?;
    Some(SessionMeta {
        originator: meta.payload.originator?,
        thread_source: meta.payload.thread_source,
        forked_from_id: meta.payload.forked_from_id,
    })
}

pub fn started_by_desktop_app(originator: &str) -> bool {
    originator == "Codex Desktop"
}

/// `$CODEX_HOME/session_index.jsonl` の末尾から、この会話の最後の thread_name を探す。
/// 名前を付け直すたびに行が書き足され、最後の行が有効になる（codex-rs/rollout/src/session_index.rs）。
/// タイトルのために大きく読むことはせず、末尾の一回分の範囲に無ければ諦める。
pub fn thread_name(codex_home: &Path, session_id: &str) -> Option<String> {
    if session_id.is_empty() {
        return None;
    }
    #[derive(Deserialize)]
    struct Entry {
        id: String,
        thread_name: String,
    }
    let path = codex_home.join("session_index.jsonl");
    search_tail(&path, |buf, head| {
        let name = complete_lines(buf, head)
            .into_iter()
            .rev()
            .filter(|l| contains(l, session_id.as_bytes()))
            .filter_map(|l| serde_json::from_slice::<Entry>(l).ok())
            .find(|e| e.id == session_id)
            .and_then(|e| clean_title(&e.thread_name));
        (name, true)
    })
    .ok()
    .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn write(lines: &[String]) -> tempfile::NamedTempFile {
        let mut f = tempfile::NamedTempFile::new().unwrap();
        for l in lines {
            writeln!(f, "{l}").unwrap();
        }
        f.flush().unwrap();
        f
    }

    fn token_count(ts: &str, info: Value, rate_limits: Value) -> String {
        json!({"timestamp": ts, "type": "event_msg",
               "payload": {"type": "token_count", "info": info, "rate_limits": rate_limits}})
        .to_string()
    }

    fn info(total: i64, window: i64) -> Value {
        let usage = json!({"input_tokens": total - 10, "cached_input_tokens": 0,
                           "output_tokens": 10, "reasoning_output_tokens": 0, "total_tokens": total});
        json!({"total_token_usage": usage, "last_token_usage": usage, "model_context_window": window})
    }

    fn limits(primary: Value, secondary: Value) -> Value {
        json!({"limit_id": "codex", "primary": primary, "secondary": secondary,
               "credits": null, "plan_type": "plus"})
    }

    #[test]
    fn takes_usage_and_limits_from_the_last_token_counts() {
        let week =
            json!({"used_percent": 42.5, "window_minutes": 10080, "resets_at": 1_800_000_000});
        let lines = vec![
            token_count(
                "2026-09-27T00:00:00.000Z",
                info(1000, 200_000),
                limits(week.clone(), json!(null)),
            ),
            token_count(
                "2026-09-27T00:00:05.000Z",
                info(50_000, 272_000),
                limits(
                    json!({"used_percent": 7.0, "window_minutes": 300, "resets_at": null}),
                    week,
                ),
            ),
            json!({"timestamp": "2026-09-27T00:00:06.000Z", "type": "response_item",
                   "payload": {"type": "message", "content": "\"token_count\""}})
            .to_string(),
            token_count("2026-09-27T00:00:07.000Z", json!(null), json!(null)),
        ];
        let tail = read_rollout_tail(write(&lines).path(), 99).unwrap();
        assert_eq!(
            tail.usage,
            Some(CodexTokenUsage {
                last_total_tokens: 50_000,
                model_context_window: Some(272_000)
            })
        );
        let rl = tail.rate_limits.unwrap();
        assert_eq!(rl.observed_at, 1_790_467_205_000);
        assert_eq!((rl.updated_at, rl.plan_type.as_deref()), (99, Some("plus")));
        assert_eq!(rl.windows.len(), 2);
        assert_eq!(
            (rl.windows[0].window_minutes, rl.windows[0].resets_at),
            (Some(300), None)
        );
        assert_eq!(rl.windows[1].used_percentage, 42.5);

        // ウィンドウがどれも null の利用制限と、timestamp の読めない行の利用制限は使わない。
        let lines = vec![
            token_count(
                "bad",
                info(1, 2),
                limits(json!({"used_percent": 1.0}), json!(null)),
            ),
            token_count(
                "2026-09-27T00:00:00Z",
                info(3000, 128_000),
                limits(json!(null), json!(null)),
            ),
        ];
        let tail = read_rollout_tail(write(&lines).path(), 1).unwrap();
        assert_eq!(tail.usage.unwrap().last_total_tokens, 3000);
        assert_eq!(tail.rate_limits, None);
    }

    #[test]
    fn reads_the_app_server_rate_limits() {
        let result = json!({"rateLimits": {
            "limitId": "codex",
            "primary": {"usedPercent": 7, "windowDurationMins": 300, "resetsAt": 1_793_607_567},
            "secondary": null,
            "planType": "plus"}});
        let rl = rate_limits_from_account(&result, 99).unwrap();
        assert_eq!((rl.observed_at, rl.updated_at), (99, 99));
        assert_eq!(rl.plan_type.as_deref(), Some("plus"));
        assert_eq!(
            rl.windows,
            vec![CodexRateWindow {
                window_minutes: Some(300),
                used_percentage: 7.0,
                resets_at: Some(1_793_607_567)
            }]
        );
        assert_eq!(
            rate_limits_from_account(&json!({"rateLimits": null}), 1),
            None
        );
    }

    #[test]
    fn thread_name_takes_the_last_row_for_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let row = |id: &str, name: &str| {
            json!({"id": id, "thread_name": name, "updated_at": "2026-09-27T00:00:00Z"}).to_string()
        };
        let rows = [
            row("t1", "最初の名前"),
            row("t2", "別の会話"),
            row("t1", "  付け直した名前  "),
            row("t10", "似た id の会話"),
            "{broken t1".to_owned(),
        ];
        std::fs::write(
            dir.path().join("session_index.jsonl"),
            rows.join("\n") + "\n",
        )
        .unwrap();
        assert_eq!(
            thread_name(dir.path(), "t1").as_deref(),
            Some("付け直した名前")
        );
        assert_eq!(thread_name(dir.path(), "t3"), None);
        assert_eq!(thread_name(&dir.path().join("missing"), "t1"), None);
    }

    #[test]
    fn auto_review_reads_the_last_turn_context() {
        let context = |reviewer: Option<&str>| {
            json!({"timestamp": "2026-12-12T06:16:45.000Z", "type": "turn_context",
                   "payload": {"turn_id": "u1", "approval_policy": "on-request",
                               "approvals_reviewer": reviewer}})
            .to_string()
        };
        let event = json!({"timestamp": "2026-12-12T06:16:46.000Z", "type": "event_msg",
                           "payload": {"type": "task_started"}})
        .to_string();
        let cases = [
            (
                vec![context(Some("auto_review")), event.clone()],
                Some(true),
            ),
            (
                vec![context(Some("auto_review")), context(Some("user"))],
                Some(false),
            ),
            (vec![context(None)], Some(false)),
            (vec![event], None),
        ];
        for (i, (lines, want)) in cases.iter().enumerate() {
            assert_eq!(auto_review(write(lines).path()), *want, "case {i}");
        }
    }

    #[test]
    fn session_meta_tells_conversations_started_by_hand() {
        let meta = |originator: &str, source: Option<&str>, instructions: usize| {
            json!({"timestamp": "2026-09-20T01:00:00.000Z", "type": "session_meta",
                   "payload": {"id": "t1", "originator": originator, "thread_source": source,
                               "cli_version": "0.130.0",
                               "base_instructions": {"text": "x".repeat(instructions)}}})
            .to_string()
        };
        let event = json!({"timestamp": "2026-09-20T01:00:00.000Z", "type": "event_msg",
                           "payload": {"type": "user_message", "originator": "Codex Desktop"}})
        .to_string();
        // (rollout の行, 読めた originator, 手で始めた会話か)
        let cases = [
            (
                vec![meta("Codex Desktop", Some("user"), 20_000)],
                Some(("Codex Desktop", true)),
            ),
            (
                vec![meta("codex-tui", None, 20_000)],
                Some(("codex-tui", true)),
            ),
            (
                vec![meta("codex-tui", Some("tui_side_chat"), 10)],
                Some(("codex-tui", false)),
            ),
            (
                vec![meta("codex-tui", Some("subagent"), 10)],
                Some(("codex-tui", false)),
            ),
            (
                vec![meta("codex-async-bridge", None, 20_000)],
                Some(("codex-async-bridge", false)),
            ),
            (vec![meta("Codex Desktop", Some("user"), 70_000)], None),
            (vec![event, meta("Codex Desktop", Some("user"), 10)], None),
        ];
        for (i, (lines, want)) in cases.iter().enumerate() {
            let got = session_meta(write(lines).path());
            assert_eq!(
                got.as_ref()
                    .map(|m| (m.originator.as_str(), m.started_by_hand())),
                *want,
                "case {i}"
            );
        }
    }
}
