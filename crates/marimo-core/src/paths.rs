use std::env;
use std::path::{Path, PathBuf};

use crate::state::Provider;

pub const HOME_ENV: &str = "MARIMO_HOME";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarimoHome {
    root: PathBuf,
}

impl MarimoHome {
    pub fn resolve() -> Option<Self> {
        if let Some(dir) = env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
            return Some(Self::at(dir));
        }
        user_home().map(|home| Self::at(home.join(".marimo")))
    }

    pub fn at(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.root.join("sessions")
    }

    /// session_id はフックの入力をそのまま使うので、`sessions/` の外を指しうる値や
    /// ファイル名にできない値には `None` を返す。ツールごとに session_id は別々に振られるので、
    /// Claude Code 以外のファイルには接頭辞を付けて同じ値でもぶつからないようにする。
    /// Claude Code のファイル名は以前のバージョンと同じままにする。
    pub fn session_file(&self, provider: Provider, session_id: &str) -> Option<PathBuf> {
        let prefix = match provider {
            Provider::Claude => "",
            Provider::Codex => "codex-",
            Provider::Hermes => "hermes-",
            Provider::Opencode => "opencode-",
            Provider::Antigravity => "antigravity-",
        };
        is_safe_id(session_id).then(|| {
            self.sessions_dir()
                .join(format!("{prefix}{session_id}.json"))
        })
    }

    pub fn rate_limits_file(&self) -> PathBuf {
        self.root.join("rate_limits.json")
    }

    pub fn codex_rate_limits_file(&self) -> PathBuf {
        self.root.join("codex_rate_limits.json")
    }

    pub fn antigravity_rate_limits_file(&self) -> PathBuf {
        self.root.join("antigravity_rate_limits.json")
    }

    pub fn statusline_responses_file(&self) -> PathBuf {
        self.root.join("statusline_responses.json")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// 地方時の日付ごとの動いていた時間。記録のファイルと違って消さない。
    pub fn active_days_file(&self) -> PathBuf {
        self.stats_dir().join("active-days.json")
    }

    /// `date` は `YYYY-MM-DD` の形の UTC の日付。
    pub fn record_file(&self, date: &str) -> PathBuf {
        self.logs_dir().join(format!("record-{date}.jsonl"))
    }

    pub fn stats_dir(&self) -> PathBuf {
        self.root.join("stats")
    }

    /// `date` は `YYYY-MM-DD` の形の UTC の日付。
    pub fn stats_file(&self, date: &str) -> PathBuf {
        self.stats_dir().join(format!("{date}.jsonl"))
    }

    pub fn lock_file(&self) -> PathBuf {
        self.root.join(".lock")
    }

    pub fn window_file(&self) -> PathBuf {
        self.root.join("window.json")
    }

    pub fn dialogue_file(&self) -> PathBuf {
        self.root.join("dialogue.json")
    }

    /// 利用者が置くキャラクターの素材。`characters/<ID>/manifest.json` の形で置く。
    pub fn characters_dir(&self) -> PathBuf {
        self.root.join("characters")
    }

    pub fn display_file(&self) -> PathBuf {
        self.root.join("display.json")
    }

    pub fn acknowledged_file(&self) -> PathBuf {
        self.root.join("acknowledged.json")
    }

    pub fn bin_dir(&self) -> PathBuf {
        self.root.join("bin")
    }

    pub fn hook_executable(&self) -> PathBuf {
        self.bin_dir()
            .join(format!("marimo-hook{}", env::consts::EXE_SUFFIX))
    }
}

fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('.')
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub fn user_home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_file_rejects_path_tricks() {
        let home = MarimoHome::at("/tmp/m");
        for provider in [
            Provider::Claude,
            Provider::Codex,
            Provider::Hermes,
            Provider::Opencode,
            Provider::Antigravity,
        ] {
            assert!(home.session_file(provider, "abc-123_x").is_some());
            for bad in ["", "../evil", "a/b", "a\\b", ".hidden"] {
                assert!(home.session_file(provider, bad).is_none(), "{bad}");
            }
        }
        let name = |p| home.session_file(p, "s1").unwrap();
        assert_eq!(name(Provider::Claude), home.sessions_dir().join("s1.json"));
        assert_eq!(
            name(Provider::Codex),
            home.sessions_dir().join("codex-s1.json")
        );
        assert_eq!(
            name(Provider::Hermes),
            home.sessions_dir().join("hermes-s1.json")
        );
        assert_eq!(
            name(Provider::Opencode),
            home.sessions_dir().join("opencode-s1.json")
        );
        assert_eq!(
            name(Provider::Antigravity),
            home.sessions_dir().join("antigravity-s1.json")
        );
    }
}
