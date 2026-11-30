//! 設定のウィンドウの「統計」に出す数値の元になる記録。セッションのファイルは上書きで持つだけで、
//! 終わったセッションは消すので、状態の移り変わりとツールの呼び出しを時刻付きで一行ずつ追記して残す。
//! 日ごとの集計は地方時の日付で区切るので、ここでは区切らずにアプリの画面（stats.ts）に任せる。

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::paths::MarimoHome;
use crate::state::{HookInput, Provider, SessionState, Status};
use crate::store::{create_private_dir_all, private_file_options};
use crate::time::utc_date;

/// 統計の画面が遡るのは 30 日までなので、地方時との差を見込んで UTC の日付で少し長めに残す。
pub const RETENTION_DAYS: u64 = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StatEvent {
    /// 記録した時刻（UNIX 時刻のミリ秒）。
    pub t: u64,
    pub p: Provider,
    pub s: String,
    #[serde(flatten)]
    pub kind: StatKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "e", rename_all = "snake_case")]
pub enum StatKind {
    /// 利用者がプロンプトを送った。r はリポジトリかフォルダの名前。
    Prompt {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        r: Option<String>,
    },
    /// パネルに出す状態が変わった。行が無いセッションは待機として扱う。
    Status {
        from: Status,
        to: Status,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        r: Option<String>,
    },
    /// ツールを呼んだ。サブエージェントの呼び出しも数える。
    Tool { name: String },
    /// サブエージェントが動き始めた。
    Agent,
    /// 会話を compaction した。
    Compact,
}

/// 一回の書き込みで起きたことを記録の行にする。before と after はセッションの書き込み前後の状態で、
/// 行を消したときは after を None にする。input は書き込みのきっかけになったフックで、アプリの見回りが
/// 書いたときは None にする。
pub fn events(
    before: Option<&SessionState>,
    after: Option<&SessionState>,
    input: Option<&HookInput>,
    now_ms: u64,
) -> Vec<StatEvent> {
    let Some(session) = after.or(before) else {
        return Vec::new();
    };
    let event = |kind| StatEvent {
        t: now_ms,
        p: session.provider,
        s: session.session_id.clone(),
        kind,
    };
    let label = || label(session);
    let mut out = Vec::new();
    if let Some(input) = input {
        let main = input.subagent().is_none();
        match input.hook_event_name.as_str() {
            "UserPromptSubmit" if main => out.push(event(StatKind::Prompt { r: label() })),
            "SessionStart" if main && input.source.as_deref() == Some("compact") => {
                out.push(event(StatKind::Compact));
            }
            "PreToolUse" => {
                if let Some(name) = input.tool_name.as_deref().filter(|n| !n.is_empty()) {
                    out.push(event(StatKind::Tool {
                        name: name.to_owned(),
                    }));
                }
            }
            _ => {}
        }
    }
    if let Some(after) = after {
        let started = after
            .agents
            .keys()
            .filter(|k| before.is_none_or(|b| !b.agents.contains_key(*k)))
            .count();
        out.extend((0..started).map(|_| event(StatKind::Agent)));
    }
    let from = before.map_or(Status::Idle, |s| s.status);
    let to = after.map_or(Status::Idle, |s| s.status);
    if from != to {
        out.push(event(StatKind::Status {
            from,
            to,
            r: label(),
        }));
    }
    out
}

fn label(session: &SessionState) -> Option<String> {
    session.repo.clone().or_else(|| {
        let cwd = session.cwd.as_deref()?;
        let name = Path::new(cwd).file_name()?.to_str()?;
        Some(name.to_owned())
    })
}

/// 記録を追記する。統計は表示のおまけなので、呼び出し側は失敗してもセッションの書き込みを失敗にしない。
pub fn append(home: &MarimoHome, events: &[StatEvent], now_ms: u64) -> io::Result<()> {
    if events.is_empty() {
        return Ok(());
    }
    let mut bytes = Vec::new();
    for e in events {
        serde_json::to_writer(&mut bytes, e).map_err(io::Error::other)?;
        bytes.push(b'\n');
    }
    let dir = home.stats_dir();
    create_private_dir_all(&dir)?;
    let path = home.stats_file(&utc_date(now_ms));
    let new_file = !path.exists();
    // 全部の行を一回の write で追記し、並行するフックの記録と行の途中で混ざらないようにする。
    // 追記だけなので、ロックを取れずに進んだフックがあっても数が落ちない。
    private_file_options()
        .append(true)
        .open(&path)?
        .write_all(&bytes)?;
    if new_file {
        prune(home, now_ms);
    }
    Ok(())
}

fn prune(home: &MarimoHome, now_ms: u64) {
    let Ok(entries) = fs::read_dir(home.stats_dir()) else {
        return;
    };
    let retention = Duration::from_secs(RETENTION_DAYS * 24 * 60 * 60);
    let oldest_kept = utc_date(now_ms.saturating_sub(retention.as_millis() as u64));
    for entry in entries.flatten() {
        let name = entry.file_name();
        // 日付は固定長の数字なので、文字列の大小がそのまま日付の前後になる。
        if file_date(&name.to_string_lossy()).is_some_and(|d| d < oldest_kept.as_str()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn file_date(name: &str) -> Option<&str> {
    let date = name.strip_suffix(".jsonl")?;
    let shaped = date.len() == 10
        && date.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            _ => b.is_ascii_digit(),
        });
    shaped.then_some(date)
}

/// since_ms 以降の記録を読む。UTC の日付のファイル単位で読むので、少し前の記録も混ざる。読めない行は飛ばす。
pub fn read_since(home: &MarimoHome, since_ms: u64) -> Vec<StatEvent> {
    let Ok(entries) = fs::read_dir(home.stats_dir()) else {
        return Vec::new();
    };
    let first = utc_date(since_ms);
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let keep = file_date(&name).is_some_and(|d| d >= first.as_str());
            keep.then(|| e.path())
        })
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|path| fs::read(path).ok())
        .flat_map(|bytes| {
            bytes
                .split(|b| *b == b'\n')
                .filter_map(|line| serde_json::from_slice::<StatEvent>(line).ok())
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AgentRun;

    fn session(status: Status) -> SessionState {
        SessionState {
            status,
            cwd: Some("/w/proj".to_owned()),
            ..SessionState::new("s1")
        }
    }

    fn input(event: &str) -> HookInput {
        HookInput {
            session_id: "s1".to_owned(),
            hook_event_name: event.to_owned(),
            ..HookInput::default()
        }
    }

    fn kinds(events: Vec<StatEvent>) -> Vec<StatKind> {
        events.into_iter().map(|e| e.kind).collect()
    }

    #[test]
    fn events_from_a_write() {
        let r = || Some("proj".to_owned());
        let mut with_agent = session(Status::Working);
        with_agent.agents.insert(
            "a1".to_owned(),
            AgentRun {
                agent_type: None,
                started_at: 0,
                last_seen: 0,
                pending: None,
            },
        );
        let tool = HookInput {
            tool_name: Some("Bash".to_owned()),
            ..input("PreToolUse")
        };
        let compact = HookInput {
            source: Some("compact".to_owned()),
            ..input("SessionStart")
        };
        let sub_prompt = HookInput {
            agent_id: Some("a1".to_owned()),
            ..input("UserPromptSubmit")
        };
        let prompt = input("UserPromptSubmit");
        let start = input("SessionStart");
        let idle = session(Status::Idle);
        let working = session(Status::Working);
        let done = session(Status::Done);
        type Case<'a> = (
            &'a str,
            Option<&'a SessionState>,
            Option<&'a SessionState>,
            Option<&'a HookInput>,
            Vec<StatKind>,
        );
        let cases: Vec<Case> = vec![
            (
                "prompt starts work",
                Some(&idle),
                Some(&working),
                Some(&prompt),
                vec![
                    StatKind::Prompt { r: r() },
                    StatKind::Status {
                        from: Status::Idle,
                        to: Status::Working,
                        r: r(),
                    },
                ],
            ),
            (
                "new row counts from idle",
                None,
                Some(&idle),
                Some(&start),
                vec![],
            ),
            (
                "tool call keeps the status",
                Some(&working),
                Some(&working),
                Some(&tool),
                vec![StatKind::Tool {
                    name: "Bash".to_owned(),
                }],
            ),
            (
                "compaction",
                Some(&working),
                Some(&working),
                Some(&compact),
                vec![StatKind::Compact],
            ),
            (
                "subagent prompt is not a turn",
                Some(&working),
                Some(&working),
                Some(&sub_prompt),
                vec![],
            ),
            (
                "new subagent",
                Some(&working),
                Some(&with_agent),
                None,
                vec![StatKind::Agent],
            ),
            (
                "deleted row ends as idle",
                Some(&done),
                None,
                None,
                vec![StatKind::Status {
                    from: Status::Done,
                    to: Status::Idle,
                    r: r(),
                }],
            ),
        ];
        for (name, before, after, input, want) in cases {
            assert_eq!(kinds(events(before, after, input, 1)), want, "{name}");
        }
    }

    #[test]
    fn appends_and_reads_back_from_the_day_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = MarimoHome::at(dir.path());
        let day = 24 * 60 * 60 * 1000;
        let at = |t: u64| StatEvent {
            t,
            p: Provider::Codex,
            s: "s".to_owned(),
            kind: StatKind::Agent,
        };
        let old = 1_000 * day;
        append(&home, &[at(old)], old).unwrap();
        append(
            &home,
            &[at(old + 40 * day), at(old + 40 * day + 1)],
            old + 40 * day,
        )
        .unwrap();
        fs::write(home.stats_dir().join("notes.txt"), "x").unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(home.stats_file(&utc_date(old + 40 * day)))
            .unwrap()
            .write_all(b"{broken\n")
            .unwrap();

        let got: Vec<u64> = read_since(&home, 0).iter().map(|e| e.t).collect();
        assert_eq!(
            got,
            vec![old + 40 * day, old + 40 * day + 1],
            "the 40-day-old file is pruned"
        );
        assert!(home.stats_dir().join("notes.txt").exists());
    }
}
