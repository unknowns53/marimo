use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::activity::{self, Activity};
use crate::lang::Lang;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    #[default]
    Idle,
    Working,
    Waiting,
    Done,
    Error,
}

impl Status {
    /// 承認待ち、エラー、作業中、完了、待機の順に高い。完了を作業中より下に置くのは、作業を見ている間に
    /// 他のセッションが終わるたびに表情が切り替わらないようにするためで、完了はパネルの行の色で知らせる。
    pub fn priority(self) -> u8 {
        match self {
            Status::Idle => 0,
            Status::Done => 1,
            Status::Working => 2,
            Status::Error => 3,
            Status::Waiting => 4,
        }
    }
}

/// フックを送ってきたツール。この項目を持たない以前のバージョンのファイルは Claude Code のものとして読む。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Claude,
    Codex,
    Hermes,
    Opencode,
    Antigravity,
}

pub fn aggregate<I: IntoIterator<Item = Status>>(statuses: I) -> Status {
    statuses
        .into_iter()
        .max_by_key(|s| s.priority())
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ContextUsage {
    #[serde(default)]
    pub used_percentage: Option<f64>,
    #[serde(default)]
    pub total_input_tokens: Option<u64>,
    #[serde(default)]
    pub context_window_size: Option<u64>,
    pub updated_at: u64,
    /// 値の出どころ。statusLine のほかに会話ログから計算した値も入りうるので、
    /// 読む側が新しさや確からしさを比べられるようにしておく。
    #[serde(default)]
    pub source: Option<String>,
}

/// セッションを起動したアプリの手がかり。行を押したときに、そのアプリやタブへ移動するのに使う。
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// macOS がアプリから起動したプロセスに渡す `__CFBundleIdentifier`。無ければ、祖先のプロセスを収めた
    /// アプリの Info.plist にある CFBundleIdentifier か、Codex のデスクトップアプリの bundle id を入れる。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub term_program: Option<String>,
    /// `/dev/ttys003` の形。フックは制御端末を持たずに動くので、祖先のプロセスから得る。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tty: Option<String>,
    /// デスクトップアプリの Code タブが CLI の環境に入れる `CLAUDE_CODE_HOST_SESSION_ID`。アプリの中の
    /// 会話の id（`local_` で始まる）で、`claude://code/continue?session=` に渡すとその会話を開ける。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desktop_session: Option<String>,
    /// 会話ログの各行にある `entrypoint`。値の意味が確認できるまでは、移動の判断には使わず記録だけする。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entrypoint: Option<String>,
    /// デスクトップアプリの Code タブのプロジェクトのスレッドを、利用者のコンピュータで動かしている会話か。
    /// 会話ログの `projectsSession` から取る。一度分かったら、その会話の間は消さない。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub projects_session: bool,
    /// Windows で、フックの親のコンソールからたどった最上位のウィンドウ。Windows でだけ記録する。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowRef>,
    /// Windows で、フックの祖先のプロセスを近い順に最大 8 個。フック自身は含めない。Windows でだけ記録する。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ancestors: Vec<ProcessRef>,
}

/// Windows のウィンドウと、それを持つプロセス。ウィンドウのハンドルとプロセス ID はどちらも使い回されるので、
/// プロセスの作成時刻とペアにして、移動するときに同じものかを確認する。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowRef {
    pub hwnd: u64,
    pub pid: u32,
    /// GetProcessTimes の作成時刻（FILETIME）を 64 ビットの整数にしたもの。
    pub created: u64,
}

/// フックを起動したプロセス。プロセス ID は使い回されるので、作成時刻とペアにして同じものかを確認する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostProcess {
    pub pid: u32,
    /// 作成時刻。Windows では GetProcessTimes の FILETIME を 64 ビットの整数にしたもの、macOS では
    /// proc_bsdinfo の開始時刻をマイクロ秒にしたもの。同じ機械の上で比べるだけなので、単位は揃えない。
    pub created: u64,
}

/// Windows のプロセス。プロセス ID は使い回されるので、作成時刻とペアにして同じものかを確認する。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessRef {
    pub pid: u32,
    /// GetProcessTimes の作成時刻（FILETIME）を 64 ビットの整数にしたもの。
    pub created: u64,
    /// 実行ファイルの完全なパス。
    pub exe: String,
}

impl Origin {
    pub fn is_empty(&self) -> bool {
        !self.has_env_clues()
            && !self.has_window_clues()
            && self.entrypoint.is_none()
            && !self.projects_session
    }

    fn has_env_clues(&self) -> bool {
        self.bundle_id.is_some()
            || self.term_program.is_some()
            || self.tty.is_some()
            || self.desktop_session.is_some()
    }

    fn has_window_clues(&self) -> bool {
        self.window.is_some() || !self.ancestors.is_empty()
    }

    // CLI で --resume すると、デスクトップアプリの会話と同じ session_id のまま別のアプリへ移る。
    // 環境変数と端末の手がかりは毎回の実行から取り直し、得られたときだけ置き換える。
    // 祖先のアプリから読む bundle id は一部のイベントでしか取らないので、端末が前と同じ実行では前の値を残す。
    // Windows のウィンドウと祖先のプロセスは、調べるのに時間がかかるので一部のイベントでしか取らない。
    // それを含む実行からは全体を置き換え、環境変数だけの実行ではウィンドウと祖先を前の値のまま残す。
    // 会話ログの entrypoint は読める契機が限られるので、新しい値がなければ前の値を残す。
    pub fn merge(
        existing: Option<&Origin>,
        process: Option<&Origin>,
        entrypoint: Option<&str>,
    ) -> Option<Origin> {
        let previous = existing.cloned().unwrap_or_default();
        let mut next = match process {
            Some(p) if p.has_window_clues() => Origin {
                entrypoint: previous.entrypoint,
                projects_session: previous.projects_session,
                ..p.clone()
            },
            Some(p) if p.has_env_clues() => Origin {
                bundle_id: p.bundle_id.clone().or_else(|| {
                    let same_terminal =
                        p.term_program == previous.term_program && p.tty == previous.tty;
                    previous.bundle_id.clone().filter(|_| same_terminal)
                }),
                term_program: p.term_program.clone(),
                tty: p.tty.clone(),
                desktop_session: p.desktop_session.clone(),
                ..previous
            },
            _ => previous,
        };
        if let Some(e) = entrypoint {
            next.entrypoint = Some(e.to_owned());
        }
        (!next.is_empty()).then_some(next)
    }
}

/// SubagentStop は、サブエージェントが失敗したときや取り消されたときに届くとは hooks のドキュメントに
/// 書かれていない。届かないまま作業中に見え続けないよう、最後のイベントからこれだけ経ったサブエージェントは外す。
pub const AGENT_STALE_MS: u64 = 30 * 60 * 1000;

// statusLine は応答ごとに走るので、この時間より新しい値があれば会話ログからの計算より優先する。
const STATUSLINE_FRESH_MS: u64 = 5 * 60 * 1000;

/// Codex の rollout の token_count から読んだ値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodexTokenUsage {
    /// 最後の API 呼び出しの total_tokens。
    pub last_total_tokens: i64,
    pub model_context_window: Option<i64>,
}

// codex-rs/protocol/src/protocol.rs の BASELINE_TOKENS。システムプロンプトやツールの説明のように
// 常にコンテキストにある分として、Codex が % の分子と分母の両方から引く。
const CODEX_BASELINE_TOKENS: i64 = 12000;

/// Codex の TUI の表示と同じ % にする。TUI は codex-rs/tui/src/chatwidget.rs の
/// context_remaining_percent で last_token_usage の percent_of_context_window_remaining
/// （codex-rs/protocol/src/protocol.rs）を残りの % として出すので、同じ式で残りを求め、
/// 100 から引いて使用中の % にする。
pub fn context_from_codex(usage: &CodexTokenUsage, now_ms: u64) -> ContextUsage {
    let used_percentage = usage.model_context_window.map(|window| {
        let remaining = if window <= CODEX_BASELINE_TOKENS {
            0
        } else {
            let effective = window - CODEX_BASELINE_TOKENS;
            let used = (usage.last_total_tokens - CODEX_BASELINE_TOKENS).max(0);
            let left = (effective - used).max(0);
            ((left as f64 / effective as f64) * 100.0)
                .clamp(0.0, 100.0)
                .round() as i64
        };
        (100 - remaining) as f64
    });
    ContextUsage {
        used_percentage,
        total_input_tokens: u64::try_from(usage.last_total_tokens).ok(),
        context_window_size: usage
            .model_context_window
            .and_then(|w| u64::try_from(w).ok()),
        updated_at: now_ms,
        source: Some("codex-rollout".to_owned()),
    }
}

/// 会話ログから数えたトークン数で、保存済みのコンテキスト使用量を更新する。上限は statusLine から
/// 得た値だけを使い、無ければ % を出さない。モデル名から上限を推し量ると、1M のバージョンかどうかが
/// 分からず誤った % を出すからである。
pub fn context_from_transcript(
    existing: Option<&ContextUsage>,
    tokens: u64,
    now_ms: u64,
) -> Option<ContextUsage> {
    if let Some(e) = existing
        && e.source.as_deref() == Some("statusline")
        && e.used_percentage.is_some()
        && now_ms.saturating_sub(e.updated_at) < STATUSLINE_FRESH_MS
    {
        return None;
    }
    let window = existing
        .and_then(|e| e.context_window_size)
        .filter(|w| *w > 0);
    Some(ContextUsage {
        used_percentage: window.map(|w| tokens as f64 / w as f64 * 100.0),
        total_input_tokens: Some(tokens),
        context_window_size: window,
        updated_at: now_ms,
        source: Some("transcript".to_owned()),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionState {
    pub session_id: String,
    /// セッションは (provider, session_id) で一意になる。二つのツールの session_id は別々に振られる。
    #[serde(default)]
    pub provider: Provider,
    #[serde(default)]
    pub cwd: Option<String>,
    /// cwd を含む git リポジトリの名前。linked worktree では元のリポジトリの名前になる。
    /// パネルの行を worktree のフォルダ名ではなくリポジトリで見分けられるようにする。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    /// repo を最後に調べたときの cwd。git の外のフォルダでは repo が None のままなので、これと cwd が
    /// 同じ間は調べ直さない。この項目を持たない古いファイルでは、次のフックで一度だけ調べる。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo_checked_cwd: Option<String>,
    /// 会話のタイトル。statusLine の session_name か、会話ログの custom-title の行から取る。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Codex の端末の画面で、この会話から最後に開いたサイドチャットのタイトル。サイドチャットを開いている間は
    /// 端末のタイトルがそちらに変わるので、行を押したときにこの名前でもターミナルを探す。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_chat_title: Option<String>,
    #[serde(default)]
    pub status: Status,
    /// 今の status になった時刻。吹き出しが「同じ状態が続いている間」を見分けるのに使う。
    #[serde(default)]
    pub status_since: u64,
    /// marimo が最初にこのセッションのファイルを書いた時刻。状態が変わっても動かないので、パネルの行を
    /// セッションごとに同じ位置へ並べ続けるのに使う。この項目を持たない古いファイルでは 0 で、次に書き直すときに埋める。
    #[serde(default)]
    pub started_at: u64,
    /// 状態になった理由の手がかり。承認待ちでは permission、question、plan のどれか、エラーでは
    /// StopFailure の error の値（hooks のドキュメントの StopFailure input に列挙がある）を入れる。
    /// 吹き出しのセリフを状況に合わせて選ぶのに使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status_reason: Option<String>,
    /// 今のターンが始まった時刻（UserPromptSubmit を受けた時刻）。完了までにかかった時間を出すのに使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_started_at: Option<u64>,
    /// 今のターンの ID。Hermes だけがフックの入力に持たせてくる。Hermes は応答の後に同じ session_id のまま
    /// 記憶やスキルの見直しをバックグラウンドで走らせるので、そのツールの実行で完了の行が作業中へ戻らないよう見分けに使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    /// 行を押したときに開く URL。チャットアプリの中で動く Hermes のセッションだけが持つ。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(
        default,
        alias = "line",
        deserialize_with = "activity::deserialize_compat"
    )]
    pub activity: Option<Activity>,
    #[serde(default)]
    pub last_event: Option<String>,
    #[serde(default)]
    pub updated_at: u64,
    #[serde(default)]
    pub context: Option<ContextUsage>,
    #[serde(default)]
    pub origin: Option<Origin>,
    /// ターンを動かしているプロセス。プロセスが異常な終わり方をすると、Claude Code も Codex も Hermes も
    /// セッションの終わりをフックで知らせない。Hermes は cron のセッションの終わりも知らせない。そこで、
    /// このプロセスが消えた作業中の行を待機へ戻すのに使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostProcess>,
    /// Claude Code と Antigravity の会話ログ。会話をバックグラウンドへ移すと、Claude Code は元のセッションに
    /// SessionEnd も Stop も送らず、プロセスも残ったまま新しい session_id で続けるので、ログに残るマーカーから
    /// それを見分けるのに使う。Antigravity では、会話の DB の場所を求めるのに使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript_path: Option<String>,
    /// Codex の承認を自動レビューが判断するか。rollout の turn_context を読めたときの値を覚えておき、
    /// PermissionRequest のときに turn_context が読む範囲の外にあれば、この値で判断する。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_review: Option<bool>,
    /// 親の会話だけで決まる状態。status、activity、status_reason は、これに動いているサブエージェントを
    /// 重ねて表示用に組み立てた値である。サブエージェントのフックは親と同じ session_id で届くので、
    /// 分けて持たないと親が終えた後もサブエージェントのイベントで作業中へ戻ってしまう。
    /// この項目を持たない古いファイルでは、表示用の値を親の会話の状態として読む。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_activity: Option<Activity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_status_reason: Option<String>,
    /// 動いているサブエージェント。キーは agent_id。
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agents: BTreeMap<String, AgentRun>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentRun {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_type: Option<String>,
    pub started_at: u64,
    /// このサブエージェントのイベントを最後に受けた時刻。SubagentStop が届かなかったものを外すのに使う。
    pub last_seen: u64,
    /// 利用者の承認を待っているツールの要約。PermissionRequest で入れ、このサブエージェントのツールの結果か拒否が届いたら消す。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Activity>,
}

impl SessionState {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            provider: Provider::Claude,
            cwd: None,
            repo: None,
            repo_checked_cwd: None,
            title: None,
            side_chat_title: None,
            status: Status::Idle,
            status_since: 0,
            started_at: 0,
            status_reason: None,
            turn_started_at: None,
            turn_id: None,
            link: None,
            activity: None,
            last_event: None,
            updated_at: 0,
            context: None,
            origin: None,
            host: None,
            transcript_path: None,
            auto_review: None,
            own_status: None,
            own_activity: None,
            own_status_reason: None,
            agents: BTreeMap::new(),
        }
    }

    // own_status を持たない古いファイルの表示用の値を、親の会話の状態として引き継ぐ。
    fn fill_own(&mut self) {
        if self.own_status.is_none() {
            self.own_status = Some(self.status);
            self.own_activity = self.activity.clone();
            self.own_status_reason = self.status_reason.clone();
        }
    }

    fn own(&self) -> Status {
        self.own_status.unwrap_or(self.status)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateWindow {
    pub used_percentage: f64,
    /// statusLine の `resets_at` と同じく Unix 秒で持つ。
    #[serde(default)]
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateLimits {
    #[serde(default)]
    pub five_hour: Option<RateWindow>,
    #[serde(default)]
    pub seven_day: Option<RateWindow>,
    pub updated_at: u64,
}

/// Codex の利用制限のウィンドウ。Codex はウィンドウの長さを値として送ってくるので、5 時間や 7 日に決め打ちせず、
/// 送られてきた長さのまま持つ。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodexRateWindow {
    #[serde(default)]
    pub window_minutes: Option<u64>,
    pub used_percentage: f64,
    /// Unix 秒。
    #[serde(default)]
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CodexRateLimits {
    pub windows: Vec<CodexRateWindow>,
    #[serde(default)]
    pub plan_type: Option<String>,
    /// 値を読んだ rollout の行の timestamp（Unix ミリ秒）。複数のセッションの rollout の
    /// 末尾はそれぞれ別の時点の値を持つので、これで新しさを比べる。
    pub observed_at: u64,
    pub updated_at: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub aggregate: Status,
    /// 優先度の高い順に並べ、同じ優先度では更新の新しい順に並べる。
    pub sessions: Vec<SessionState>,
    pub rate_limits: Option<RateLimits>,
    #[serde(default)]
    pub codex_rate_limits: Option<CodexRateLimits>,
    #[serde(default)]
    pub antigravity_rate_limits: Option<RateLimits>,
}

/// 項目名は https://code.claude.com/docs/en/hooks の Common input fields と、
/// 各イベントの input の節に従う。Codex のフックの入力も同じ名前の項目を持つ
/// （codex-rs/hooks/src/schema.rs の各 CommandInput）。Hermes、OpenCode、Antigravity の入力は
/// hermes.rs、opencode.rs、antigravity.rs がこの形に読み替える。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct HookInput {
    /// 入力には含まれず、どのサブコマンドで受けたかで決まる。
    #[serde(skip)]
    pub provider: Provider,
    /// 要約を書く言語。入力には含まれず、store が display.json と OS の言語から決めて入れる。
    #[serde(skip)]
    pub lang: Lang,
    /// PermissionRequest の承認を、利用者ではなく自動レビューが判断するか。入力には含まれず、Codex のフックが
    /// rollout から読んで入れる。request_permissions も自動レビューへ回るかは確認できていないので、そちらには使わない。
    #[serde(skip)]
    pub reviewed_automatically: bool,
    /// PreToolUse が引数の決まる前の予告で、同じ呼び出しの PreToolUse が後から届くか。統計はツールの呼び出しを
    /// 後の方だけで数える。入力には含まれず、OpenCode の session.tool.input.started を読み替えたときだけ立てる。
    #[serde(skip)]
    pub tool_announced: bool,
    pub session_id: String,
    pub hook_event_name: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// SessionEnd の理由。値は hooks のドキュメントの SessionEnd の matcher に列挙がある。
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_input: Option<Value>,
    #[serde(default)]
    pub last_assistant_message: Option<String>,
    #[serde(default)]
    pub notification_type: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub delta: Option<String>,
    #[serde(default)]
    pub transcript_path: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub agent_type: Option<String>,
    /// 形の分からない項目が混ざっても入力全体を捨てないよう、内容は使う時に読む。
    #[serde(default)]
    pub background_tasks: Option<Value>,
    /// ターンの ID。Claude Code と Codex の入力には無く、Hermes の入力を読み替えたときだけ入る。
    #[serde(default)]
    pub turn_id: Option<String>,
    /// UserPromptSubmit で送られたプロンプトの本文。
    #[serde(default)]
    pub prompt: Option<String>,
}

/// Claude Code が利用者の入力の代わりに会話へ届けるメッセージの書き出し。バックグラウンドの作業の完了通知と、
/// サブエージェントや別のセッションからのメッセージも UserPromptSubmit を発火させる。hooks のドキュメントには
/// 書かれておらず、会話の記録（transcript）に残った本文から取った。
const AUTOMATED_PROMPTS: [&str; 6] = [
    "<task-notification>",
    "Another Claude session sent a message",
    "<agent-message",
    "<cross-session-message",
    "<side-sessions-event>",
    "<ci-monitor-event>",
];

impl HookInput {
    /// UserPromptSubmit が利用者の入力で発火したかを返す。本文の無い入力（Claude Code 以外のツール）は利用者の入力とみなす。
    pub fn from_user(&self) -> bool {
        let text = self.prompt.as_deref().unwrap_or_default().trim_start();
        !AUTOMATED_PROMPTS.iter().any(|p| text.starts_with(p))
    }

    /// サブエージェントの中で発火したフックなら、その agent_id を返す。hooks のドキュメントの
    /// Common input fields によると、agent_id はサブエージェントの中で発火したときだけ入る。
    /// agent_type は `--agent` で起動した親の会話にも入るので、見分けには使わない。
    pub fn subagent(&self) -> Option<&str> {
        self.agent_id.as_deref().filter(|a| !a.is_empty())
    }

    /// 親の会話の Stop の background_tasks から、ターンの後も動き続けるサブエージェントの ID を返す。
    /// hooks のドキュメントの Stop input によると、この配列はバックグラウンドで動いている作業の一覧で、サブエージェントは
    /// type が subagent、エージェントチームの仲間は teammate として載る。配列が無ければ None を返す。
    pub fn running_agents(&self) -> Option<Vec<&str>> {
        let tasks = self.background_tasks.as_ref()?.as_array()?;
        Some(
            tasks
                .iter()
                .filter(|t| matches!(t["type"].as_str(), Some("subagent" | "teammate")))
                .filter_map(|t| t["id"].as_str())
                .collect(),
        )
    }

    /// Codex の会話のタイトルを session_index.jsonl から取り直す契機。タイトルは利用者が付け直すか、
    /// Codex が最初のやりとりの後に付けるので、ターンの始まりと終わりで見れば足りる。
    pub fn wants_codex_title(&self) -> bool {
        self.provider == Provider::Codex
            && self.subagent().is_none()
            && matches!(
                self.hook_event_name.as_str(),
                "SessionStart" | "UserPromptSubmit" | "Stop"
            )
    }

    // ツールの実行ごとに API の呼び出しが一回挟まるので、PostToolUse と Stop で数え直せば
    // 使用量の変化に追いつける。サブエージェントのツールの実行は親のコンテキストの使用量を変えないので数えない。
    // Codex では resume した会話の使用量と利用制限をすぐ出せるよう、SessionStart でも読む。
    pub fn wants_transcript_usage(&self) -> bool {
        let events: &[&str] = match self.provider {
            Provider::Claude => &["PostToolUse", "Stop"],
            Provider::Codex => &["PostToolUse", "Stop", "SessionStart"],
            // Hermes の使用量は、モデルの呼び出しごとのフックが直接知らせてくる。
            Provider::Hermes => &[],
            // OpenCode の使用量は、プラグインがステップの終わりごとに知らせてくる。
            Provider::Opencode => &[],
            // Antigravity の使用量は、marimo-hook が transcript から読んで別に書く。
            Provider::Antigravity => &[],
        };
        self.subagent().is_none()
            && events.contains(&self.hook_event_name.as_str())
            && self
                .transcript_path
                .as_deref()
                .is_some_and(|p| !p.is_empty())
    }
}

/// 保存するタイトルの長さの上限。パネルでは一行に切り詰めて見せるので、これを超える部分は使わない。
pub const TITLE_MAX_CHARS: usize = 200;

/// 前後の空白を除き、長すぎるタイトルを文字の境界で切る。空なら None を返す。
pub fn clean_title(raw: &str) -> Option<String> {
    let t = raw.trim();
    (!t.is_empty()).then(|| t.chars().take(TITLE_MAX_CHARS).collect())
}

/// 親の会話のイベントで、cwd が前回リポジトリ名を調べたときの cwd と違うときだけ `lookup` で調べ直し、
/// next.repo を置き換える。git の外のフォルダでは上の階層を最上位までたどるので、フックのたびに調べないためである。
/// サブエージェントのイベントは cwd を変えないので、リポジトリ名も変えない。
pub fn refresh_repo(
    input: &HookInput,
    next: &mut SessionState,
    lookup: impl FnOnce(&str) -> Option<String>,
) {
    if input.subagent().is_some() {
        return;
    }
    let Some(cwd) = next.cwd.clone().filter(|c| !c.is_empty()) else {
        return;
    };
    if next.repo_checked_cwd.as_deref() != Some(cwd.as_str()) {
        next.repo = lookup(&cwd);
        next.repo_checked_cwd = Some(cwd);
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Transition {
    Write(Box<SessionState>),
    Delete,
    Nothing,
}

enum Act {
    Keep,
    Clear,
    Set(Activity),
}

pub fn transition(input: &HookInput, current: Option<&SessionState>, now_ms: u64) -> Transition {
    let next = match input.subagent() {
        Some(agent) => subagent_update(input, agent, current, now_ms),
        None => match main_update(input, current, now_ms) {
            Ok(next) => Some(next),
            Err(t) => return t,
        },
    };
    let Some(mut next) = next else {
        return Transition::Nothing;
    };
    next.provider = input.provider;
    if next.started_at == 0 {
        next.started_at = now_ms;
    }
    settle(
        &mut next,
        current.map(|c| c.status),
        input.lang,
        now_ms,
        now_ms,
    );
    next.updated_at = now_ms;
    Transition::Write(Box::new(next))
}

// 親の会話のイベントで own_status と own_activity を決める。表示用の値は settle が組み立てる。
fn main_update(
    input: &HookInput,
    current: Option<&SessionState>,
    now_ms: u64,
) -> Result<SessionState, Transition> {
    let cur_status = current.map(SessionState::own);
    let cwd = input
        .cwd
        .as_deref()
        .or_else(|| current.and_then(|c| c.cwd.as_deref()));
    let tool = || {
        let name = input.tool_name.as_deref().unwrap_or("");
        (
            name,
            activity::tool_activity(input.lang, name, input.tool_input.as_ref(), cwd),
        )
    };
    let agent_pending = current.is_some_and(|c| c.agents.values().any(|a| a.pending.is_some()));
    // 完了とエラーは、利用者がまだ読んでいないかもしれない結果である。デスクトップアプリはメモリが
    // 逼迫すると何もしていないセッションの CLI を止め（reason が other の SessionEnd）、会話をバックグラウンドで
    // 開き直す（source が resume の SessionStart）ので、利用者がその会話の画面で操作したと分かる
    // 理由のときだけ消す。残したファイルは見回りが 24 時間で消す。
    let holds_result = matches!(cur_status, Some(Status::Done | Status::Error));
    let ended_by_user = matches!(
        input.reason.as_deref(),
        Some("clear" | "resume" | "logout" | "prompt_input_exit")
    );
    let (status, act) = match input.hook_event_name.as_str() {
        "SessionEnd" if holds_result && !ended_by_user => {
            (cur_status.unwrap_or_default(), Act::Keep)
        }
        "SessionEnd" => return Err(Transition::Delete),
        // compaction が作業の途中で起きても状態を戻さないよう、compact だけは現状を保つ。
        "SessionStart" if input.source.as_deref() == Some("compact") || holds_result => {
            (cur_status.unwrap_or_default(), Act::Keep)
        }
        "SessionStart" => (Status::Idle, Act::Clear),
        "UserPromptSubmit" => (Status::Working, Act::Clear),
        "PreToolUse" => {
            let (name, a) = tool();
            // これらのツールは、呼ばれた時点でユーザーの回答や承認を待つ。request_user_input は
            // Codex の質問のツールである。Codex の request_permissions は承認を求めても PermissionRequest を
            // 通らない（codex-rs/core/src/session/mod.rs の request_permissions_for_environment が
            // request_guardian_approval を直接呼ぶ）ので、呼ばれた時点で承認待ちにする。
            if matches!(
                name,
                "AskUserQuestion" | "ExitPlanMode" | "request_user_input" | "request_permissions"
            ) {
                (Status::Waiting, Act::Set(a))
            } else {
                (Status::Working, Act::Set(a))
            }
        }
        // 自動レビューの間は利用者が何もしなくてよいので、作業中のままにする。却下されたときは Codex が
        // 理由を会話に返して作業を続ける。
        "PermissionRequest" if input.reviewed_automatically => {
            (Status::Working, Act::Set(tool().1))
        }
        "PermissionRequest" => (Status::Waiting, Act::Set(tool().1)),
        "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" | "ElicitationResult" => {
            (Status::Working, Act::Keep)
        }
        "Elicitation" => (Status::Waiting, Act::Keep),
        "Notification" => match input.notification_type.as_deref() {
            // Notification の入力に agent_id が入るとはドキュメントに書かれていない。親の会話が承認を
            // 待っていないのにサブエージェントが承認を待っているなら、この通知はサブエージェントの承認の
            // 画面のものなので、親の会話の状態にしない。
            Some("permission_prompt") if agent_pending && cur_status != Some(Status::Waiting) => {
                return Err(Transition::Nothing);
            }
            Some("permission_prompt" | "elicitation_dialog" | "elicitation_url_dialog") => {
                (Status::Waiting, Act::Keep)
            }
            Some("quota_auto_resume_fired") => (Status::Working, Act::Keep),
            // idle_prompt は応答を終えて 60 秒ほど経ったときに届く。Claude Code はターンを動かしておらず、
            // 承認や質問の画面も出ておらず、バックグラウンドで動くサブエージェントも無いときにだけ送る。利用者が Esc で
            // 止めたり承認を断ったりすると Stop が発火しないので、作業中や承認待ちのまま残った状態をここで
            // 待機へ戻す。止めた前景のサブエージェントも SubagentStop を送らないので、ここで外す。
            // 完了とエラーは、まだ読んでいない結果なのでそのまま残す。
            Some("idle_prompt") => {
                let status = match cur_status {
                    Some(Status::Working | Status::Waiting) => Status::Idle,
                    Some(s) => s,
                    None => return Err(Transition::Nothing),
                };
                if cur_status == Some(status) && current.is_none_or(|c| c.agents.is_empty()) {
                    return Err(Transition::Nothing);
                }
                (status, Act::Keep)
            }
            _ => return Err(Transition::Nothing),
        },
        // 応答の文章が流れるたびに届く。状態は変えず、いま表示された最後の行を一行表示に使う。
        "MessageDisplay" => {
            let last = input
                .delta
                .as_deref()
                .and_then(|d| d.lines().rev().find(|l| !l.trim().is_empty()))
                .and_then(Activity::message);
            match last {
                Some(a) => (cur_status.unwrap_or_default(), Act::Set(a)),
                None => return Err(Transition::Nothing),
            }
        }
        "Stop" => {
            let act = match input
                .last_assistant_message
                .as_deref()
                .and_then(Activity::message)
            {
                Some(a) => Act::Set(a),
                None => Act::Keep,
            };
            (Status::Done, act)
        }
        // 利用者がターンを中断したときに届く（Codex のほか、Hermes、OpenCode、Antigravity の入力を読み替えたもの）。
        // 中断では Stop が発火しないので、作業中と承認待ちをここで待機へ戻す。完了とエラーは、まだ読んでいない
        // 結果なのでそのまま残す。
        "Interrupt" if holds_result => (cur_status.unwrap_or_default(), Act::Keep),
        "Interrupt" => (Status::Idle, Act::Keep),
        // Antigravity の作業中のモデルの呼び出しの前に届く。状態は変えず、最後のフックとその時刻だけを書く。
        "PreInvocation" if cur_status == Some(Status::Working) => (Status::Working, Act::Keep),
        "StopFailure" => {
            let text = input
                .last_assistant_message
                .as_deref()
                .or(input.error.as_deref())
                .unwrap_or_default();
            (Status::Error, Act::Set(Activity::error(text)))
        }
        _ => return Err(Transition::Nothing),
    };

    let reason: Option<String> = match input.hook_event_name.as_str() {
        "PermissionRequest" if input.reviewed_automatically => None,
        "PermissionRequest" => Some("permission".to_owned()),
        "PreToolUse" => match input.tool_name.as_deref() {
            Some("AskUserQuestion" | "request_user_input") => Some("question".to_owned()),
            Some("ExitPlanMode") => Some("plan".to_owned()),
            Some("request_permissions") => Some("permission".to_owned()),
            _ => None,
        },
        "StopFailure" => input.error.clone().filter(|e| !e.is_empty()),
        _ => None,
    };

    let mut next = current
        .cloned()
        .unwrap_or_else(|| SessionState::new(&input.session_id));
    next.fill_own();
    // 同じ状態のまま理由を持たないイベント（承認待ちの Notification など）が来ても、先に分かった理由を残す。
    if cur_status != Some(status) || reason.is_some() {
        next.own_status_reason = reason;
    }
    match input.hook_event_name.as_str() {
        "UserPromptSubmit" => {
            next.turn_started_at = Some(now_ms);
            next.turn_id = input.turn_id.clone();
        }
        // startup、resume、clear では Claude Code のプロセスか会話が新しくなり、前のサブエージェントは続かない。
        // 終わったプロセスのサブエージェントは SubagentStop を送らない。
        "SessionEnd" => next.agents.clear(),
        "SessionStart" if input.source.as_deref() != Some("compact") => {
            // 残した完了の吹き出しは、かかった時間でセリフを選ぶのでターンの始まりを残す。
            if !holds_result {
                next.turn_started_at = None;
            }
            next.agents.clear();
        }
        // 前景のサブエージェントを利用者が止めると SubagentStop が届かないが、前景のものは親のターンが
        // 終わる前に必ず終わる。そこでターンの終わりにバックグラウンドで動いている一覧に無いものを外す。一覧の ID が
        // agent_id と同じ値だとは文書に書かれていないので、一つも一致しないときは見分けられないとみなして
        // 何も外さず、AGENT_STALE_MS での期限切れに任せる。
        "Notification" if input.notification_type.as_deref() == Some("idle_prompt") => {
            next.agents.clear();
        }
        "Stop" => {
            if let Some(running) = input.running_agents() {
                let matched = next.agents.keys().any(|k| running.contains(&k.as_str()));
                if running.is_empty() || matched {
                    next.agents.retain(|k, _| running.contains(&k.as_str()));
                }
            }
        }
        // 中断したターンのサブエージェントは SubagentStop を送らないまま止まるので、ここで外す。
        // 外さないと、AGENT_STALE_MS が過ぎるまで行が作業中に見え続ける。
        "Interrupt" => next.agents.clear(),
        _ => {}
    }
    next.own_status = Some(status);
    match act {
        Act::Keep => {}
        Act::Clear => next.own_activity = None,
        Act::Set(a) if a.summary.is_empty() => next.own_activity = None,
        Act::Set(a) => next.own_activity = Some(a),
    }
    if let Some(cwd) = input.cwd.as_ref().filter(|c| !c.is_empty()) {
        next.cwd = Some(cwd.clone());
    }
    next.last_event = Some(input.hook_event_name.clone());
    Ok(next)
}

// サブエージェントのイベントは、動いているサブエージェントの一覧と承認待ちだけを変える。
// worktree で隔離されたサブエージェントの cwd を行の名前にしないよう、cwd も親の会話の状態も触らない。
fn subagent_update(
    input: &HookInput,
    agent: &str,
    current: Option<&SessionState>,
    now_ms: u64,
) -> Option<SessionState> {
    if input.hook_event_name == "SubagentStop" {
        let mut next = current.filter(|c| c.agents.contains_key(agent))?.clone();
        next.fill_own();
        next.agents.remove(agent);
        return Some(next);
    }
    // フックは別々のプロセスで動くので、SubagentStop の後に同じサブエージェントのツールの終わりが届くことがある。
    // 終わった後のイベントで一覧へ戻すと、終わったサブエージェントが AGENT_STALE_MS のあいだ作業中に見える。
    let known = current.is_some_and(|c| c.agents.contains_key(agent));
    if !known
        && matches!(
            input.hook_event_name.as_str(),
            "PostToolUse" | "PostToolUseFailure" | "PermissionDenied"
        )
    {
        return None;
    }
    // ファイルがまだ無くても作る。サブエージェントが動いている間は行を作業中として出すので、
    // フックを入れる前から動いていた会話でも、ここで行が現れる。行の名前は親の会話の次の
    // イベントが cwd を持ってくるまで出せない。
    let mut next = current
        .cloned()
        .unwrap_or_else(|| SessionState::new(&input.session_id));
    next.fill_own();
    let cwd = next.cwd.clone();
    let run = next.agents.entry(agent.to_owned()).or_insert(AgentRun {
        agent_type: None,
        started_at: now_ms,
        last_seen: now_ms,
        pending: None,
    });
    run.last_seen = now_ms;
    if run.agent_type.is_none() {
        run.agent_type = input.agent_type.clone().filter(|t| !t.is_empty());
    }
    // 親の会話と同じく、質問や計画の承認のツールも呼ばれた時点で利用者の答えを待つ。
    let asks_permission = match input.hook_event_name.as_str() {
        "PermissionRequest" => !input.reviewed_automatically,
        "PreToolUse" => matches!(
            input.tool_name.as_deref(),
            Some("request_permissions" | "AskUserQuestion" | "ExitPlanMode" | "request_user_input")
        ),
        _ => false,
    };
    match input.hook_event_name.as_str() {
        _ if asks_permission => {
            let name = input.tool_name.as_deref().unwrap_or("");
            run.pending = Some(activity::tool_activity(
                input.lang,
                name,
                input.tool_input.as_ref(),
                cwd.as_deref(),
            ));
        }
        "PostToolUse" | "PostToolUseFailure" | "PermissionDenied" => run.pending = None,
        _ => {}
    }
    Some(next)
}

/// `keep` が false を返すサブエージェントを外し、親の会話の状態はそのままに表示用の値を組み立て直す。
pub fn without_agents(
    state: &SessionState,
    keep: impl Fn(&AgentRun) -> bool,
    lang: Lang,
    now_ms: u64,
) -> SessionState {
    let mut next = state.clone();
    next.fill_own();
    next.agents.retain(|_, a| keep(a));
    settle(&mut next, Some(state.status), lang, now_ms, now_ms);
    next
}

/// `AGENT_STALE_MS` のあいだイベントのないサブエージェントを外す。表示が変わるなら新しい状態を返す。
/// updated_at は変えない。セッションを消すまでの 24 時間を、最後のフックから数え続けるためである。
pub fn expire_agents(state: &SessionState, lang: Lang, now_ms: u64) -> Option<SessionState> {
    let last_stale = state
        .agents
        .values()
        .filter(|a| is_stale(a, now_ms))
        .map(|a| a.last_seen)
        .max()?;
    let mut next = state.clone();
    next.fill_own();
    // 表示が変わる時刻は、外したサブエージェントが最後に動いた時刻にする。外した時刻にすると、
    // 完了までにかかった時間に AGENT_STALE_MS と見回りの間隔ぶんが足されてしまう。
    settle(
        &mut next,
        Some(state.status),
        lang,
        now_ms,
        last_stale.max(state.status_since),
    );
    Some(next)
}

fn is_stale(agent: &AgentRun, now_ms: u64) -> bool {
    now_ms.saturating_sub(agent.last_seen) >= AGENT_STALE_MS
}

// 期限切れのサブエージェントを外してから、親の会話の状態とサブエージェントを重ねて表示用の値を決める。
// 承認待ちをいちばん優先し、親の会話の承認待ちを先に見せる。親が完了や待機でも、サブエージェントが
// 動いていれば作業中として見せる。
fn settle(
    next: &mut SessionState,
    before: Option<Status>,
    lang: Lang,
    now_ms: u64,
    changed_at: u64,
) {
    next.agents.retain(|_, a| !is_stale(a, now_ms));
    let own = next.own();
    let pending = next
        .agents
        .values()
        .filter_map(|a| a.pending.as_ref().map(|p| (a.last_seen, p)))
        .max_by_key(|(seen, _)| *seen)
        .map(|(_, p)| p.clone());
    let (status, activity, reason) = match pending {
        Some(p) if own != Status::Waiting => {
            (Status::Waiting, Some(p), Some("permission".to_owned()))
        }
        _ if matches!(own, Status::Idle | Status::Done) => {
            match agents_activity(lang, &next.agents) {
                Some(a) => (Status::Working, Some(a), None),
                None => (
                    own,
                    next.own_activity.clone(),
                    next.own_status_reason.clone(),
                ),
            }
        }
        _ => (
            own,
            next.own_activity.clone(),
            next.own_status_reason.clone(),
        ),
    };
    if before != Some(status) {
        next.status_since = changed_at;
    }
    next.status = status;
    next.activity = activity;
    next.status_reason = reason;
}

// 親の会話の Agent ツールの一行表示と同じ形で、動いているサブエージェントの種類を並べる。
fn agents_activity(lang: Lang, agents: &BTreeMap<String, AgentRun>) -> Option<Activity> {
    if agents.is_empty() {
        return None;
    }
    let mut runs: Vec<&AgentRun> = agents.values().collect();
    runs.sort_by_key(|a| a.started_at);
    let mut types: Vec<&str> = Vec::new();
    for t in runs.iter().filter_map(|a| a.agent_type.as_deref()) {
        if !types.contains(&t) {
            types.push(t);
        }
    }
    let input = (!types.is_empty()).then(|| json!({ "description": types.join(", ") }));
    Some(activity::tool_activity(lang, "Agent", input.as_ref(), None))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{ActivityKind, TEXT_MAX_CHARS};
    use serde_json::json;

    fn input(v: Value) -> HookInput {
        serde_json::from_value(v).unwrap()
    }

    fn status_after(event: Value, current: Option<Status>) -> Option<Status> {
        let cur = current.map(|s| SessionState {
            status: s,
            ..SessionState::new("s1")
        });
        match transition(&input(event), cur.as_ref(), 1) {
            Transition::Write(s) => Some(s.status),
            Transition::Delete | Transition::Nothing => None,
        }
    }

    fn ev(name: &str) -> Value {
        json!({ "session_id": "s1", "hook_event_name": name, "cwd": "/w/proj" })
    }

    fn write(t: Transition) -> SessionState {
        match t {
            Transition::Write(s) => *s,
            other => panic!("expected write, got {other:?}"),
        }
    }

    #[test]
    fn event_to_status_table() {
        use Status::*;
        let cases: Vec<(Value, Option<Status>, Option<Status>)> = vec![
            (ev("SessionStart"), None, Some(Idle)),
            (
                json!({"session_id":"s1","hook_event_name":"SessionStart","source":"resume"}),
                Some(Done),
                Some(Done),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"SessionStart","source":"resume"}),
                Some(Working),
                Some(Idle),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"SessionEnd","reason":"other"}),
                Some(Done),
                Some(Done),
            ),
            (ev("SessionEnd"), Some(Error), Some(Error)),
            (
                json!({"session_id":"s1","hook_event_name":"SessionEnd","reason":"prompt_input_exit"}),
                Some(Done),
                None,
            ),
            (
                json!({"session_id":"s1","hook_event_name":"SessionEnd","reason":"other"}),
                Some(Working),
                None,
            ),
            (ev("UserPromptSubmit"), Some(Done), Some(Working)),
            (
                json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}),
                Some(Working),
                Some(Working),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":"Which?"}]}}),
                Some(Working),
                Some(Waiting),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"ExitPlanMode","tool_input":{}}),
                Some(Working),
                Some(Waiting),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm x"}}),
                Some(Working),
                Some(Waiting),
            ),
            (ev("PostToolUse"), Some(Waiting), Some(Working)),
            (ev("PostToolUseFailure"), Some(Working), Some(Working)),
            (ev("PermissionDenied"), Some(Working), Some(Working)),
            (ev("Elicitation"), Some(Working), Some(Waiting)),
            (ev("ElicitationResult"), Some(Waiting), Some(Working)),
            (
                json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"permission_prompt"}),
                Some(Working),
                Some(Waiting),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"idle_prompt"}),
                Some(Working),
                Some(Idle),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"idle_prompt"}),
                Some(Waiting),
                Some(Idle),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"idle_prompt"}),
                Some(Done),
                None,
            ),
            (
                json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"idle_prompt"}),
                Some(Error),
                None,
            ),
            (
                json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"idle_prompt"}),
                None,
                None,
            ),
            (
                json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"auth_success"}),
                Some(Working),
                None,
            ),
            (
                json!({"session_id":"s1","hook_event_name":"Stop","last_assistant_message":"Finished."}),
                Some(Working),
                Some(Done),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"StopFailure","error":"rate_limit"}),
                Some(Working),
                Some(Error),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"SessionStart","source":"compact"}),
                Some(Working),
                Some(Working),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"MessageDisplay","delta":"a\nb\n","final":false}),
                Some(Working),
                Some(Working),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"MessageDisplay","delta":"","final":true}),
                Some(Working),
                None,
            ),
            (
                json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"request_user_input","tool_input":{"questions":[]}}),
                Some(Working),
                Some(Waiting),
            ),
            (
                json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"request_permissions","tool_input":{"permissions":{}}}),
                Some(Working),
                Some(Waiting),
            ),
            (ev("Interrupt"), Some(Working), Some(Idle)),
            (ev("Interrupt"), Some(Waiting), Some(Idle)),
            (ev("Interrupt"), Some(Done), Some(Done)),
            (ev("Interrupt"), Some(Error), Some(Error)),
            (ev("PreInvocation"), Some(Working), Some(Working)),
            (ev("PreInvocation"), Some(Idle), None),
            (ev("SubagentStop"), Some(Working), None),
            (ev("SomeFutureEvent"), Some(Working), None),
        ];
        for (event, current, expected) in cases {
            assert_eq!(
                status_after(event.clone(), current),
                expected,
                "event {event} from {current:?}"
            );
        }
    }

    #[test]
    fn approvals_for_the_automatic_reviewer_keep_working() {
        let cases = [
            json!({"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"ls"}}),
            json!({"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","agent_id":"a1"}),
        ];
        let cur = SessionState {
            status: Status::Working,
            ..SessionState::new("s1")
        };
        for event in cases {
            let reviewed = HookInput {
                reviewed_automatically: true,
                ..input(event.clone())
            };
            let Transition::Write(next) = transition(&reviewed, Some(&cur), 1) else {
                panic!("event {event} wrote nothing");
            };
            assert_eq!(next.status, Status::Working, "event {event}");
            assert_eq!(next.own_status_reason, None, "event {event}");
        }
    }

    #[test]
    fn started_at_is_set_once_and_kept() {
        let s = write(transition(&input(ev("SessionStart")), None, 10));
        assert_eq!(s.started_at, 10);
        let s = write(transition(&input(ev("UserPromptSubmit")), Some(&s), 20));
        let perm = json!({"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm"}});
        let s = write(transition(&input(perm), Some(&s), 30));
        let stop =
            json!({"session_id":"s1","hook_event_name":"Stop","last_assistant_message":"ok"});
        let s = write(transition(&input(stop), Some(&s), 40));
        assert_eq!(
            (s.status, s.started_at, s.updated_at),
            (Status::Done, 10, 40)
        );

        // started_at を持たない古いファイルは、次のイベントの時刻で埋める。
        let legacy: SessionState = serde_json::from_value(
            json!({"session_id": "s1", "status": "working", "updated_at": 5}),
        )
        .unwrap();
        assert_eq!(legacy.started_at, 0);
        let s = write(transition(&input(ev("PostToolUse")), Some(&legacy), 60));
        assert_eq!(s.started_at, 60);
    }

    #[test]
    fn activity_follows_events() {
        let pre = input(json!({
            "session_id": "s1", "hook_event_name": "PreToolUse", "cwd": "/w/proj",
            "tool_name": "Bash",
            "tool_input": {"command": "cargo test --workspace", "description": "Run tests"}
        }));
        let s = write(transition(&pre, None, 5));
        let a = s.activity.clone().unwrap();
        assert_eq!(
            (a.kind, a.summary.as_str(), a.detail.as_deref()),
            (
                ActivityKind::Tool,
                "Run tests",
                Some("cargo test --workspace")
            )
        );
        assert_eq!(s.cwd.as_deref(), Some("/w/proj"));

        let s = write(transition(&input(ev("PostToolUse")), Some(&s), 6));
        assert_eq!(s.activity.as_ref().unwrap().summary, "Run tests");

        // cwd を持たないイベントでも、保存済みの cwd からの相対パスで要約を作る。
        let edit = input(json!({
            "session_id": "s1", "hook_event_name": "PreToolUse",
            "tool_name": "Edit", "tool_input": {"file_path": "/w/proj/src/a.rs"}
        }));
        let s = write(transition(&edit, Some(&s), 7));
        assert_eq!(s.activity.as_ref().unwrap().summary, "編集: src/a.rs");

        let stop = input(json!({
            "session_id": "s1", "hook_event_name": "Stop",
            "last_assistant_message": "リファクタリングが終わりました。\n\n## 変更点\n- a"
        }));
        let s = write(transition(&stop, Some(&s), 8));
        let a = s.activity.clone().unwrap();
        assert_eq!(a.kind, ActivityKind::Message);
        assert_eq!(a.summary, "リファクタリングが終わりました。 ## 変更点 - a");

        let s = write(transition(&input(ev("UserPromptSubmit")), Some(&s), 9));
        assert_eq!(s.activity, None);
    }

    #[test]
    fn status_since_changes_only_with_status() {
        let s = write(transition(&input(ev("UserPromptSubmit")), None, 10));
        assert_eq!(s.status_since, 10);
        let pre = json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls"}});
        let s = write(transition(&input(pre), Some(&s), 20));
        assert_eq!(s.status_since, 10);
        let perm = json!({"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm"}});
        let s = write(transition(&input(perm.clone()), Some(&s), 30));
        assert_eq!((s.status, s.status_since), (Status::Waiting, 30));
        let s = write(transition(&input(perm), Some(&s), 40));
        assert_eq!(s.status_since, 30);
    }

    #[test]
    fn reasons_and_turn_start_follow_events() {
        let s = write(transition(&input(ev("UserPromptSubmit")), None, 100));
        assert_eq!(
            (s.turn_started_at, s.status_reason.as_deref()),
            (Some(100), None)
        );
        let perm = json!({"session_id":"s1","hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"rm"}});
        let s = write(transition(&input(perm), Some(&s), 200));
        assert_eq!(s.status_reason.as_deref(), Some("permission"));
        let note = json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"permission_prompt"});
        let s = write(transition(&input(note), Some(&s), 250));
        assert_eq!(s.status_reason.as_deref(), Some("permission"));
        let s = write(transition(&input(ev("PostToolUse")), Some(&s), 300));
        assert_eq!(s.status_reason, None);
        for tool in ["AskUserQuestion", "request_user_input"] {
            let ask = json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":tool,"tool_input":{}});
            assert_eq!(
                write(transition(&input(ask), Some(&s), 310))
                    .status_reason
                    .as_deref(),
                Some("question"),
                "{tool}"
            );
        }
        let plan = json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"ExitPlanMode","tool_input":{}});
        assert_eq!(
            write(transition(&input(plan), Some(&s), 320))
                .status_reason
                .as_deref(),
            Some("plan")
        );
        let perm = json!({"session_id":"s1","hook_event_name":"PreToolUse","tool_name":"request_permissions","tool_input":{}});
        assert_eq!(
            write(transition(&input(perm), Some(&s), 330))
                .status_reason
                .as_deref(),
            Some("permission")
        );
        let stop =
            json!({"session_id":"s1","hook_event_name":"Stop","last_assistant_message":"ok"});
        let s = write(transition(&input(stop), Some(&s), 900));
        assert_eq!((s.turn_started_at, s.status_since), (Some(100), 900));
        let fail = json!({"session_id":"s1","hook_event_name":"StopFailure","error":"rate_limit"});
        assert_eq!(
            write(transition(&input(fail), Some(&s), 950))
                .status_reason
                .as_deref(),
            Some("rate_limit")
        );
        let start = json!({"session_id":"s1","hook_event_name":"SessionStart","source":"compact"});
        assert_eq!(
            write(transition(&input(start), Some(&s), 960)).turn_started_at,
            Some(100)
        );
        let start = json!({"session_id":"s1","hook_event_name":"SessionStart","source":"startup"});
        assert_eq!(
            write(transition(&input(start.clone()), Some(&s), 970)).turn_started_at,
            Some(100)
        );
        let working = write(transition(&input(ev("UserPromptSubmit")), Some(&s), 980));
        assert_eq!(
            write(transition(&input(start), Some(&working), 990)).turn_started_at,
            None
        );
    }

    #[test]
    fn message_display_shows_last_non_empty_line() {
        let cur = SessionState {
            status: Status::Waiting,
            ..SessionState::new("s1")
        };
        let md = input(json!({
            "session_id": "s1", "hook_event_name": "MessageDisplay",
            "turn_id": "t", "message_id": "m", "index": 0, "final": false,
            "delta": "Here is the plan:\n\n1. 手順を   確認する\n\n"
        }));
        let s = write(transition(&md, Some(&cur), 2));
        assert_eq!(s.status, Status::Waiting);
        assert_eq!(s.activity.unwrap().summary, "1. 手順を 確認する");
        let long = input(json!({
            "session_id": "s1", "hook_event_name": "MessageDisplay", "delta": "x".repeat(900)
        }));
        let s = write(transition(&long, Some(&cur), 3));
        assert_eq!(s.activity.unwrap().summary.chars().count(), TEXT_MAX_CHARS);
    }

    #[test]
    fn older_state_files_are_read_and_carried_forward() {
        let legacy = json!({
            "session_id": "s1", "cwd": "/w/p", "status": "working",
            "line": "Bash: cargo test", "last_event": "PreToolUse",
            "updated_at": 5, "context": null
        });
        let s: SessionState = serde_json::from_value(legacy).unwrap();
        let a = s.activity.unwrap();
        assert_eq!(
            (a.kind, a.summary.as_str()),
            (ActivityKind::Text, "Bash: cargo test")
        );
        assert_eq!(
            (s.status_since, s.origin, s.provider),
            (0, None, Provider::Claude)
        );

        for line in [json!(null), json!(""), json!(42)] {
            let v = json!({"session_id": "s1", "status": "done", "line": line});
            let s: SessionState = serde_json::from_value(v).unwrap();
            assert_eq!(s.activity, None);
        }
        let minimal: SessionState = serde_json::from_value(json!({"session_id": "s1"})).unwrap();
        assert_eq!(minimal, SessionState::new("s1"));

        // own_status を持たない古いファイルは、表示用の値を親の会話の状態として引き継ぐ。
        let legacy: SessionState = serde_json::from_value(json!({
            "session_id": "s1", "cwd": "/w/p", "status": "done", "status_since": 7,
            "activity": {"kind": "message", "summary": "前の応答"}, "updated_at": 7
        }))
        .unwrap();
        assert_eq!((legacy.own_status, legacy.agents.len()), (None, 0));
        let s = write(transition(&sub("SubagentStart", "a1"), Some(&legacy), 20));
        assert_eq!(
            (
                s.status,
                s.own_status,
                s.own_activity.as_ref().unwrap().summary.as_str()
            ),
            (Status::Working, Some(Status::Done), "前の応答")
        );
        let s = write(transition(&sub("SubagentStop", "a1"), Some(&s), 30));
        assert_eq!((s.status, s.status_since), (Status::Done, 30));
        assert_eq!(s.activity.unwrap().summary, "前の応答");

        // 親の会話のイベントでも、古いファイルの状態を引き継いで判断する。
        let idle = json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"idle_prompt"});
        let working: SessionState =
            serde_json::from_value(json!({"session_id": "s1", "status": "working"})).unwrap();
        assert_eq!(
            write(transition(&input(idle), Some(&working), 5)).status,
            Status::Idle
        );
    }

    #[test]
    fn state_files_round_trip() {
        let mut s = write(transition(
            &input(
                json!({"session_id":"s1","hook_event_name":"PreToolUse","cwd":"/w","tool_name":"Grep","tool_input":{"pattern":"x"}}),
            ),
            None,
            1,
        ));
        s.origin = Some(Origin {
            bundle_id: Some("com.apple.Terminal".into()),
            term_program: Some("Apple_Terminal".into()),
            tty: Some("/dev/ttys002".into()),
            ..Origin::default()
        });
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.contains("\"activity\""));
        assert!(!text.contains("\"line\""));
        assert!(!text.contains("window") && !text.contains("ancestors"));
        assert!(!text.contains("\"agents\""));
        assert_eq!(serde_json::from_str::<SessionState>(&text).unwrap(), s);

        let origin = windows_terminal();
        let text = serde_json::to_string(&origin).unwrap();
        assert!(text.contains("\"hwnd\"") && text.contains("\"ancestors\""));
        assert_eq!(serde_json::from_str::<Origin>(&text).unwrap(), origin);
        let older: Origin = serde_json::from_value(
            json!({"term_program": "Apple_Terminal", "tty": "/dev/ttys002"}),
        )
        .unwrap();
        assert_eq!((older.window, older.ancestors), (None, Vec::new()));

        let s = write(transition(
            &sub("PermissionRequest", "a1"),
            Some(&working_parent()),
            20,
        ));
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.contains("\"agents\"") && text.contains("\"own_status\""));
        assert_eq!(serde_json::from_str::<SessionState>(&text).unwrap(), s);
        let plain = serde_json::to_string(&working_parent()).unwrap();
        assert!(!plain.contains("\"agents\""));
    }

    #[test]
    fn origin_merge_cases() {
        let terminal = Origin {
            bundle_id: Some("com.apple.Terminal".into()),
            term_program: Some("Apple_Terminal".into()),
            tty: Some("/dev/ttys002".into()),
            ..Origin::default()
        };
        let merged = Origin::merge(None, Some(&terminal), Some("cli")).unwrap();
        assert_eq!(merged.entrypoint.as_deref(), Some("cli"));
        let desktop = Origin {
            bundle_id: Some("com.anthropic.claudefordesktop".into()),
            ..Origin::default()
        };
        let merged = Origin::merge(Some(&merged), Some(&desktop), None).unwrap();
        assert_eq!(
            merged.bundle_id.as_deref(),
            Some("com.anthropic.claudefordesktop")
        );
        assert_eq!(
            (merged.tty, merged.entrypoint.as_deref()),
            (None, Some("cli"))
        );
        assert_eq!(Origin::merge(None, Some(&Origin::default()), None), None);
        let kept = Origin::merge(Some(&terminal), Some(&Origin::default()), None).unwrap();
        assert_eq!(kept, terminal);

        // 祖先のアプリから読んだ bundle id は、同じ端末からの環境変数だけの実行では消さない。
        let tmux = Origin {
            term_program: Some("tmux".into()),
            tty: Some("/dev/ttys004".into()),
            ..Origin::default()
        };
        let found = Origin {
            bundle_id: Some("com.example.app".into()),
            ..tmux.clone()
        };
        let kept = Origin::merge(Some(&found), Some(&tmux), None).unwrap();
        assert_eq!(kept.bundle_id.as_deref(), Some("com.example.app"));
        let moved = Origin {
            tty: Some("/dev/ttys005".into()),
            ..tmux
        };
        assert_eq!(
            Origin::merge(Some(&found), Some(&moved), None).unwrap(),
            moved
        );

        let first = windows_terminal();
        let merged = Origin::merge(None, Some(&first), Some("cli")).unwrap();
        // SessionStart と UserPromptSubmit 以外のイベントでは環境変数しか取らないので、
        // それで Windows の手がかりが消えてはいけない。
        let env_only = Origin {
            term_program: Some("vscode".into()),
            ..Origin::default()
        };
        let kept = Origin::merge(Some(&merged), Some(&env_only), None).unwrap();
        assert_eq!(kept.term_program.as_deref(), Some("vscode"));
        assert_eq!(
            (&kept.window, &kept.ancestors, kept.entrypoint.as_deref()),
            (&first.window, &first.ancestors, Some("cli"))
        );
        assert_eq!(
            Origin::merge(Some(&kept), Some(&Origin::default()), None).unwrap(),
            kept
        );

        // 新しい Windows の検出は、環境変数も含めて全体を置き換える。
        let conhost = Origin {
            window: Some(WindowRef {
                hwnd: 0x2_0b3d,
                pid: 7300,
                created: 133_800_000_000_000_000,
            }),
            ..Origin::default()
        };
        let replaced = Origin::merge(Some(&kept), Some(&conhost), None).unwrap();
        assert_eq!(replaced.window, conhost.window);
        assert_eq!(replaced.ancestors, Vec::new());
        assert_eq!(
            (replaced.term_program, replaced.entrypoint.as_deref()),
            (None, Some("cli"))
        );
    }

    fn windows_terminal() -> Origin {
        Origin {
            window: Some(WindowRef {
                hwnd: 0x1_0a2c,
                pid: 4120,
                created: 133_700_000_000_000_000,
            }),
            ancestors: vec![ProcessRef {
                pid: 5008,
                created: 133_700_000_100_000_000,
                exe: r"C:\Users\user\.local\bin\claude.exe".into(),
            }],
            ..Origin::default()
        }
    }

    #[test]
    fn transcript_context_respects_statusline() {
        let fresh = ContextUsage {
            used_percentage: Some(40.0),
            total_input_tokens: Some(80_000),
            context_window_size: Some(200_000),
            updated_at: 1_000_000,
            source: Some("statusline".into()),
        };
        assert_eq!(
            context_from_transcript(Some(&fresh), 90_000, 1_000_000 + 60_000),
            None
        );
        let later = context_from_transcript(Some(&fresh), 90_000, 1_000_000 + 10 * 60_000).unwrap();
        assert_eq!(later.used_percentage, Some(45.0));
        assert_eq!(later.context_window_size, Some(200_000));
        assert_eq!(later.source.as_deref(), Some("transcript"));
        // 上限が分からなければトークン数だけにする。
        let bare = context_from_transcript(None, 142_000, 5).unwrap();
        assert_eq!(
            (bare.used_percentage, bare.total_input_tokens),
            (None, Some(142_000))
        );
        let again =
            context_from_transcript(Some(&later), 100_000, 1_000_000 + 11 * 60_000).unwrap();
        assert_eq!(again.used_percentage, Some(50.0));
    }

    const WORKTREE: &str = "/w/proj/.claude/worktrees/agent-a1";

    fn sub(name: &str, agent: &str) -> HookInput {
        input(json!({
            "session_id": "s1", "hook_event_name": name, "agent_id": agent,
            "agent_type": "Explore", "cwd": WORKTREE,
            "tool_name": "Bash", "tool_input": {"command": "rm x"}
        }))
    }

    fn working_parent() -> SessionState {
        let s = write(transition(&input(ev("UserPromptSubmit")), None, 5));
        let pre = json!({
            "session_id": "s1", "hook_event_name": "PreToolUse", "cwd": "/w/proj",
            "tool_name": "Agent", "tool_input": {"description": "調べる", "run_in_background": true}
        });
        write(transition(&input(pre), Some(&s), 10))
    }

    fn stop() -> HookInput {
        input(
            json!({"session_id":"s1","hook_event_name":"Stop","last_assistant_message":"終わりました。"}),
        )
    }

    #[test]
    fn background_agent_keeps_a_stopped_parent_working() {
        let s = write(transition(
            &sub("SubagentStart", "a1"),
            Some(&working_parent()),
            20,
        ));
        let s = write(transition(&stop(), Some(&s), 30));
        assert_eq!(
            (s.status, s.own_status, s.status_since),
            (Status::Working, Some(Status::Done), 5)
        );
        assert_eq!(
            s.activity.as_ref().unwrap().summary,
            "サブエージェント: Explore"
        );
        assert_eq!(s.own_activity.as_ref().unwrap().summary, "終わりました。");

        let s = write(transition(&sub("PostToolUse", "a1"), Some(&s), 40));
        assert_eq!((s.status, s.status_since), (Status::Working, 5));
        let s = write(transition(&sub("SubagentStop", "a1"), Some(&s), 50));
        assert_eq!((s.status, s.status_since), (Status::Done, 50));
        assert_eq!(s.activity.unwrap().summary, "終わりました。");
        assert!(s.agents.is_empty());
        assert_eq!(s.turn_started_at, Some(5));
    }

    #[test]
    fn subagent_events_leave_parent_state_and_cwd() {
        let parent = working_parent();
        let mut s = parent.clone();
        for (i, name) in [
            "SubagentStart",
            "PreToolUse",
            "PostToolUse",
            "MessageDisplay",
        ]
        .into_iter()
        .enumerate()
        {
            s = write(transition(&sub(name, "a1"), Some(&s), 20 + i as u64));
            assert_eq!(
                (s.own_status, &s.own_activity, s.cwd.as_deref()),
                (Some(Status::Working), &parent.activity, Some("/w/proj")),
                "{name}"
            );
            assert_eq!((s.status, &s.activity), (Status::Working, &parent.activity));
        }
        assert_eq!(s.agents["a1"].last_seen, 23);
        assert_eq!(s.agents["a1"].started_at, 20);

        // 承認待ちと終了のイベントも、worktree の cwd で行の名前を変えない。
        for name in ["PermissionRequest", "PostToolUse", "SubagentStop"] {
            s = write(transition(&sub(name, "a1"), Some(&s), 30));
            assert_eq!(s.cwd.as_deref(), Some("/w/proj"), "{name}");
        }
    }

    #[test]
    fn subagent_approval_waits_until_that_agent_answers() {
        let s = write(transition(
            &sub("SubagentStart", "a1"),
            Some(&working_parent()),
            20,
        ));
        let done = write(transition(&stop(), Some(&s), 30));
        let s = write(transition(&sub("PermissionRequest", "a1"), Some(&done), 40));
        assert_eq!(
            (s.status, s.status_since, s.status_reason.as_deref()),
            (Status::Waiting, 40, Some("permission"))
        );
        assert_eq!(s.activity.as_ref().unwrap().summary, "rm x");
        assert_eq!(s.own_status, Some(Status::Done));

        // 別のサブエージェントのツールの結果では、a1 の承認待ちは消えない。
        let other = write(transition(&sub("PreToolUse", "a2"), Some(&s), 44));
        let other = write(transition(&sub("PostToolUse", "a2"), Some(&other), 45));
        assert_eq!(other.status, Status::Waiting);
        assert!(other.agents["a1"].pending.is_some());
        // 一覧に無いサブエージェントのツールの結果では、一覧へ戻さない。
        assert_eq!(
            transition(&sub("PostToolUse", "a2"), Some(&s), 45),
            Transition::Nothing
        );

        for end in ["PostToolUse", "PostToolUseFailure", "PermissionDenied"] {
            let after = write(transition(&sub(end, "a1"), Some(&s), 50));
            assert_eq!(
                (after.status, after.status_since, after.status_reason),
                (Status::Working, 50, None),
                "{end}"
            );
        }
        // Codex のサブエージェントが request_permissions で承認を求めた場合と、質問した場合も同じく待つ。
        for tool in ["request_permissions", "AskUserQuestion"] {
            let mut ask = sub("PreToolUse", "a3");
            ask.tool_name = Some(tool.to_owned());
            let asked = write(transition(&ask, Some(&done), 55));
            assert_eq!(
                (asked.status, asked.status_reason.as_deref()),
                (Status::Waiting, Some("permission")),
                "{tool}"
            );
        }
        let s = write(transition(&sub("PostToolUse", "a1"), Some(&s), 50));
        let s = write(transition(&sub("SubagentStop", "a1"), Some(&s), 60));
        assert_eq!((s.status, s.status_since), (Status::Done, 60));
        assert_eq!(s.activity.unwrap().summary, "終わりました。");
    }

    #[test]
    fn main_thread_waiting_takes_precedence() {
        let ask = input(json!({
            "session_id": "s1", "hook_event_name": "PreToolUse", "tool_name": "AskUserQuestion",
            "tool_input": {"questions": [{"question": "どちら？"}]}
        }));
        let s = write(transition(
            &sub("PermissionRequest", "a1"),
            Some(&working_parent()),
            20,
        ));
        let s = write(transition(&ask, Some(&s), 30));
        assert_eq!(
            (s.status, s.status_since, s.status_reason.as_deref()),
            (Status::Waiting, 20, Some("question"))
        );
        assert_eq!(s.activity.as_ref().unwrap().summary, "質問: どちら？");

        // 親の会話の回答が済めば、まだ残っているサブエージェントの承認待ちを見せる。
        let s = write(transition(&input(ev("PostToolUse")), Some(&s), 40));
        assert_eq!(
            (s.status, s.status_reason.as_deref(), s.own_status),
            (Status::Waiting, Some("permission"), Some(Status::Working))
        );
        assert_eq!(s.activity.unwrap().summary, "rm x");
    }

    #[test]
    fn permission_notification_for_a_subagent_does_not_stick() {
        let s = write(transition(
            &sub("SubagentStart", "a1"),
            Some(&working_parent()),
            20,
        ));
        let done = write(transition(&stop(), Some(&s), 30));
        let s = write(transition(&sub("PermissionRequest", "a1"), Some(&done), 40));
        let note = input(
            json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"permission_prompt"}),
        );
        assert_eq!(transition(&note, Some(&s), 45), Transition::Nothing);
        let s = write(transition(&sub("PostToolUse", "a1"), Some(&s), 50));
        let s = write(transition(&sub("SubagentStop", "a1"), Some(&s), 60));
        assert_eq!(s.status, Status::Done);

        // サブエージェントが承認を待っていなければ、今までどおり親の会話の承認待ちにする。
        let s = write(transition(&note, Some(&done), 70));
        assert_eq!(s.own_status, Some(Status::Waiting));
    }

    #[test]
    fn stale_agents_expire() {
        let s = write(transition(
            &sub("SubagentStart", "a1"),
            Some(&working_parent()),
            20,
        ));
        let s = write(transition(&sub("SubagentStart", "a2"), Some(&s), 1_000));
        let done = write(transition(&stop(), Some(&s), 2_000));
        assert_eq!(done.agents.len(), 2);

        // a1 は 30 分イベントがないので、次に書くときに外す。
        let t = 20 + AGENT_STALE_MS;
        let s = write(transition(&sub("PostToolUse", "a2"), Some(&done), t));
        assert_eq!(s.agents.keys().collect::<Vec<_>>(), ["a2"]);
        assert_eq!(s.status, Status::Working);

        // 見回りからも外す。表示が変わる時刻は最後に動いた時刻にし、updated_at は変えない。
        assert_eq!(expire_agents(&s, Lang::Ja, t + 1), None);
        let later = t + AGENT_STALE_MS + 60_000;
        let e = expire_agents(&s, Lang::Ja, later).unwrap();
        assert!(e.agents.is_empty());
        assert_eq!(
            (e.status, e.status_since, e.updated_at),
            (Status::Done, t, s.updated_at)
        );
        assert_eq!(e.activity.unwrap().summary, "終わりました。");
    }

    #[test]
    fn subagent_events_without_a_session_file() {
        assert_eq!(
            transition(&sub("SubagentStop", "a1"), None, 10),
            Transition::Nothing
        );
        assert_eq!(
            transition(&sub("SubagentStop", "a1"), Some(&working_parent()), 10),
            Transition::Nothing
        );
        let s = write(transition(&sub("SubagentStart", "a1"), None, 10));
        assert_eq!(
            (s.status, s.own_status, s.cwd.as_deref(), s.started_at),
            (Status::Working, Some(Status::Idle), None, 10)
        );
        let s = write(transition(&sub("SubagentStop", "a1"), Some(&s), 20));
        assert_eq!(s.status, Status::Idle);
    }

    #[test]
    fn stop_keeps_only_agents_listed_as_running() {
        let s = write(transition(
            &sub("SubagentStart", "a1"),
            Some(&working_parent()),
            20,
        ));
        let s = write(transition(&sub("SubagentStart", "a2"), Some(&s), 21));
        let task = |id: &str, kind: &str| json!({"id": id, "type": kind, "status": "running"});
        let cases = [
            (None, vec!["a1", "a2"]),
            (Some(json!([])), vec![]),
            (Some(json!([task("sh1", "shell")])), vec![]),
            (Some(json!([task("a2", "subagent")])), vec!["a2"]),
            (Some(json!([task("a1", "teammate")])), vec!["a1"]),
            (Some(json!([task("other", "subagent")])), vec!["a1", "a2"]),
            (Some(json!({"unexpected": true})), vec!["a1", "a2"]),
        ];
        for (tasks, expected) in cases {
            let mut event = json!({"session_id":"s1","hook_event_name":"Stop"});
            if let Some(t) = tasks.clone() {
                event["background_tasks"] = t;
            }
            let after = write(transition(&input(event), Some(&s), 30));
            assert_eq!(
                after.agents.keys().collect::<Vec<_>>(),
                expected,
                "{tasks:?}"
            );
            assert_eq!(
                after.status == Status::Working,
                !expected.is_empty(),
                "{tasks:?}"
            );
        }
    }

    #[test]
    fn idle_prompt_drops_agents_and_keeps_unread_results() {
        let idle = input(
            json!({"session_id":"s1","hook_event_name":"Notification","notification_type":"idle_prompt"}),
        );
        let fail = input(json!({"session_id":"s1","hook_event_name":"StopFailure","error":"x"}));
        let with_agent = write(transition(
            &sub("PermissionRequest", "a1"),
            Some(&working_parent()),
            20,
        ));
        // (親の会話の最後のイベント, idle_prompt の後に表示する状態)
        let cases = [
            (None, Status::Idle),
            (Some(stop()), Status::Done),
            (Some(fail), Status::Error),
        ];
        for (last, expected) in cases {
            let s = match &last {
                Some(e) => write(transition(e, Some(&with_agent), 30)),
                None => with_agent.clone(),
            };
            let after = write(transition(&idle, Some(&s), 40));
            assert_eq!(
                (after.status, after.agents.len()),
                (expected, 0),
                "{expected:?}"
            );
        }
    }

    #[test]
    fn interrupt_drops_agents_and_keeps_unread_results() {
        let interrupt = input(ev("Interrupt"));
        let fail = input(json!({"session_id":"s1","hook_event_name":"StopFailure","error":"x"}));
        let with_agent = write(transition(
            &sub("SubagentStart", "a1"),
            Some(&working_parent()),
            20,
        ));
        // (親の会話の最後のイベント, Interrupt の後に表示する状態)
        let cases = [
            (None, Status::Idle),
            (Some(stop()), Status::Done),
            (Some(fail), Status::Error),
        ];
        for (last, expected) in cases {
            let s = match &last {
                Some(e) => write(transition(e, Some(&with_agent), 30)),
                None => with_agent.clone(),
            };
            assert_eq!(s.agents.len(), 1, "{expected:?}");
            let after = write(transition(&interrupt, Some(&s), 40));
            assert_eq!(
                (after.status, after.own_status, after.agents.len()),
                (expected, Some(expected), 0),
                "{expected:?}"
            );
        }
    }

    #[test]
    fn session_start_clears_agents_except_on_compact() {
        let s = write(transition(
            &sub("SubagentStart", "a1"),
            Some(&working_parent()),
            20,
        ));
        let compact =
            input(json!({"session_id":"s1","hook_event_name":"SessionStart","source":"compact"}));
        assert_eq!(write(transition(&compact, Some(&s), 40)).agents.len(), 1);
        let resume =
            input(json!({"session_id":"s1","hook_event_name":"SessionStart","source":"resume"}));
        let s = write(transition(&resume, Some(&s), 50));
        assert_eq!((s.status, s.agents.len()), (Status::Idle, 0));
    }

    #[test]
    fn only_agent_id_marks_a_subagent() {
        // `--agent` で起動したセッションでは、親の会話のフックにも agent_type が入る。
        let pre = json!({
            "session_id": "s1", "hook_event_name": "PreToolUse", "agent_type": "reviewer",
            "cwd": "/w/other", "tool_name": "Bash", "tool_input": {"command": "ls"}
        });
        let mut plain = pre.clone();
        plain.as_object_mut().unwrap().remove("agent_type");
        let parent = working_parent();
        let typed = write(transition(&input(pre), Some(&parent), 20));
        assert_eq!(typed, write(transition(&input(plain), Some(&parent), 20)));
        assert_eq!(typed.cwd.as_deref(), Some("/w/other"));
        assert!(typed.agents.is_empty());
        let empty_id = json!({"session_id":"s1","hook_event_name":"Stop","agent_id":""});
        assert_eq!(
            write(transition(&input(empty_id), Some(&parent), 30)).own_status,
            Some(Status::Done)
        );

        // サブエージェントのツールの実行は、親のコンテキストの使用量を数え直さない。
        let main = input(
            json!({"session_id":"s1","hook_event_name":"PostToolUse","transcript_path":"/t.jsonl"}),
        );
        assert!(main.wants_transcript_usage());
        let sub = input(
            json!({"session_id":"s1","hook_event_name":"PostToolUse","transcript_path":"/t.jsonl","agent_id":"a1"}),
        );
        assert!(!sub.wants_transcript_usage());
        let typed = input(
            json!({"session_id":"s1","hook_event_name":"PostToolUse","transcript_path":"/t.jsonl","agent_type":"reviewer"}),
        );
        assert!(typed.wants_transcript_usage());
    }

    #[test]
    fn repo_is_looked_up_only_when_needed() {
        let lookup_count = std::cell::Cell::new(0);
        let lookup = |cwd: &str| {
            lookup_count.set(lookup_count.get() + 1);
            Some(format!("repo-of-{cwd}"))
        };
        let ev =
            input(json!({"session_id":"s1","hook_event_name":"UserPromptSubmit","cwd":"/w/a"}));
        let mut next = write(transition(&ev, None, 1));
        refresh_repo(&ev, &mut next, lookup);
        assert_eq!(next.repo.as_deref(), Some("repo-of-/w/a"));

        let cur = next.clone();
        let mut again = write(transition(&ev, Some(&cur), 2));
        refresh_repo(&ev, &mut again, lookup);
        assert_eq!(lookup_count.get(), 1);

        // git の外のフォルダでは repo が None のままだが、cwd が同じ間は調べ直さない。
        let moved = input(
            json!({"session_id":"s1","hook_event_name":"PreToolUse","cwd":"/w/b","tool_name":"Bash"}),
        );
        let plain_count = std::cell::Cell::new(0);
        let plain = |_: &str| {
            plain_count.set(plain_count.get() + 1);
            None
        };
        let mut plain_next = write(transition(&moved, Some(&cur), 3));
        refresh_repo(&moved, &mut plain_next, plain);
        assert_eq!(plain_next.repo, None);
        let plain_cur = plain_next.clone();
        let mut plain_again = write(transition(&moved, Some(&plain_cur), 4));
        refresh_repo(&moved, &mut plain_again, plain);
        let no_cwd = input(json!({"session_id":"s1","hook_event_name":"Stop"}));
        let mut plain_stop = write(transition(&no_cwd, Some(&plain_again), 5));
        refresh_repo(&no_cwd, &mut plain_stop, plain);
        assert_eq!(plain_count.get(), 1);

        let sub = input(
            json!({"session_id":"s1","hook_event_name":"PreToolUse","agent_id":"a1","cwd":"/w/b"}),
        );
        let mut next = write(transition(&sub, Some(&cur), 4));
        refresh_repo(&sub, &mut next, lookup);
        assert_eq!(next.repo.as_deref(), Some("repo-of-/w/a"));
        assert_eq!(lookup_count.get(), 1);

        // repo_checked_cwd を持たない古いファイルでは一度だけ調べ、項目を足して書いても読み戻せる。
        let old: SessionState = serde_json::from_value(
            json!({"session_id":"s1","cwd":"/w/a","repo":"old-name","status":"idle"}),
        )
        .unwrap();
        assert_eq!(old.repo_checked_cwd, None);
        let mut next = write(transition(&ev, Some(&old), 6));
        refresh_repo(&ev, &mut next, lookup);
        assert_eq!(
            (next.repo.as_deref(), next.repo_checked_cwd.as_deref()),
            (Some("repo-of-/w/a"), Some("/w/a"))
        );
        let round: SessionState =
            serde_json::from_slice(&serde_json::to_vec(&next).unwrap()).unwrap();
        assert_eq!(round, next);
    }

    #[test]
    fn provider_follows_the_input() {
        let mut codex = input(ev("UserPromptSubmit"));
        codex.provider = Provider::Codex;
        let s = write(transition(&codex, None, 1));
        assert_eq!(s.provider, Provider::Codex);
        let text = serde_json::to_string(&s).unwrap();
        assert!(text.contains("\"provider\":\"codex\""));
        assert_eq!(serde_json::from_str::<SessionState>(&text).unwrap(), s);

        let mut sub_event = sub("SubagentStart", "a1");
        sub_event.provider = Provider::Codex;
        assert_eq!(
            write(transition(&sub_event, None, 2)).provider,
            Provider::Codex
        );
        assert_eq!(
            write(transition(&input(ev("UserPromptSubmit")), None, 3)).provider,
            Provider::Claude
        );
    }

    #[test]
    fn logs_are_read_only_on_their_events() {
        // (provider, event, agent_id, rollout か会話ログを読むか, Codex のタイトルを読むか)
        let cases = [
            (Provider::Claude, "PostToolUse", None, true, false),
            (Provider::Claude, "SessionStart", None, false, false),
            (Provider::Claude, "UserPromptSubmit", None, false, false),
            (Provider::Codex, "PostToolUse", None, true, false),
            (Provider::Codex, "Stop", None, true, true),
            (Provider::Codex, "SessionStart", None, true, true),
            (Provider::Codex, "UserPromptSubmit", None, false, true),
            (Provider::Codex, "PreToolUse", None, false, false),
            (
                Provider::Codex,
                "UserPromptSubmit",
                Some("a1"),
                false,
                false,
            ),
            (Provider::Codex, "PostToolUse", Some("a1"), false, false),
        ];
        for (provider, event, agent, usage, title) in cases {
            let mut i = input(json!({
                "session_id": "s1", "hook_event_name": event,
                "transcript_path": "/t.jsonl", "agent_id": agent
            }));
            i.provider = provider;
            assert_eq!(
                (i.wants_transcript_usage(), i.wants_codex_title()),
                (usage, title),
                "{provider:?} {event} {agent:?}"
            );
        }
    }

    #[test]
    fn codex_context_matches_the_tui_indicator() {
        // (last total_tokens, model_context_window, 使用中の %)
        let cases = [
            (12_000, Some(272_000), Some(0.0)),
            (5_000, Some(272_000), Some(0.0)),
            (142_000, Some(272_000), Some(50.0)),
            (70_000, Some(272_000), Some(22.0)),
            (400_000, Some(272_000), Some(100.0)),
            (100, Some(12_000), Some(100.0)),
            (70_000, None, None),
        ];
        for (tokens, window, expected) in cases {
            let usage = CodexTokenUsage {
                last_total_tokens: tokens,
                model_context_window: window,
            };
            let c = context_from_codex(&usage, 7);
            assert_eq!(c.used_percentage, expected, "{tokens} / {window:?}");
            assert_eq!(c.total_input_tokens, Some(tokens as u64));
            assert_eq!(c.context_window_size, window.map(|w| w as u64));
            assert_eq!(
                (c.updated_at, c.source.as_deref()),
                (7, Some("codex-rollout"))
            );
        }
    }
}
