use std::fs;
use std::path::{Component, Path, PathBuf};

use marimo_core::MarimoHome;
use serde::Serialize;
use tauri::http::{Request, Response, StatusCode, header};

// 組み込みのキャラクターの一覧。フロントエンドもビルド時にコピーされた同じファイルをメニューに使うので、
// ここへ埋め込めば、保存してよい名前の一覧が両者でずれない。先頭が既定のキャラクターになる。
const BUILTIN_INDEX: &str = include_str!("../../../assets/character/index.json");
const FALLBACK_CHARACTER: &str = "koharu";

/// 利用者のキャラクターの素材を画面部分へ渡す URL スキーム。アプリの更新で入れ替わらない
/// `$MARIMO_HOME/characters/` から読むので、組み込みと違い再ビルドなしで足せる。
pub const SCHEME: &str = "marimo-character";

#[derive(Debug, Serialize)]
pub struct UserCharacters {
    /// この URL に `<ID>/<ファイル>` を足すと素材を読める。
    pub root: String,
    pub ids: Vec<String>,
}

pub fn builtin() -> Vec<String> {
    serde_json::from_str(BUILTIN_INDEX).unwrap_or_default()
}

pub fn default_character() -> String {
    builtin()
        .into_iter()
        .next()
        .unwrap_or_else(|| FALLBACK_CHARACTER.to_owned())
}

/// 組み込みの後に、利用者のキャラクターを名前の順で並べる。
pub fn all(home: &MarimoHome) -> Vec<String> {
    let mut ids = builtin();
    ids.extend(user_ids(home, &ids));
    ids
}

pub fn user_characters(home: &MarimoHome) -> UserCharacters {
    UserCharacters {
        root: root_url(),
        ids: user_ids(home, &builtin()),
    }
}

// Windows の WebView2 は独自のスキームを http://<スキーム>.localhost の形でしか受け取らない。
fn root_url() -> String {
    if cfg!(windows) {
        format!("http://{SCHEME}.localhost/")
    } else {
        format!("{SCHEME}://localhost/")
    }
}

// ID は display.json と URL にそのまま入るので、区切りや大文字の揺れを生まない文字に限る。
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// manifest.json を持つフォルダだけを数える。組み込みと同じ名前は、組み込みを優先して除く。
fn user_ids(home: &MarimoHome, builtin: &[String]) -> Vec<String> {
    let dir = home.characters_dir();
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut ids: Vec<String> = entries
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|id| valid_id(id) && !builtin.contains(id))
        .filter(|id| dir.join(id).join("manifest.json").is_file())
        .collect();
    ids.sort();
    ids
}

/// URL のパス `/<ID>/<ファイル>` を素材のファイルへ直す。ID のフォルダの外を指すものは None にする。
fn asset_path(home: &MarimoHome, url_path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(url_path)?;
    let (id, rest) = decoded.trim_start_matches('/').split_once('/')?;
    let rel = Path::new(rest);
    let inside = rel.components().next().is_some()
        && rel.components().all(|c| matches!(c, Component::Normal(_)));
    (valid_id(id) && inside).then(|| home.characters_dir().join(id).join(rel))
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("json") => "application/json",
        _ => "application/octet-stream",
    }
}

/// 画面部分は立ち絵を canvas に描いてクリックを受け取る形を作るので、アプリの外の origin の画像でも
/// 画素を読めるよう、CORS で許可する。
pub fn respond(home: &MarimoHome, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    let found = asset_path(home, request.uri().path())
        .and_then(|p| fs::read(&p).ok().map(|bytes| (p, bytes)));
    let builder = Response::builder().header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*");
    let response = match found {
        Some((path, bytes)) => builder
            .header(header::CONTENT_TYPE, content_type(&path))
            .body(bytes),
        None => builder.status(StatusCode::NOT_FOUND).body(Vec::new()),
    };
    response.unwrap_or_else(|_| Response::new(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_characters_are_folders_with_a_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let home = MarimoHome::at(dir.path());
        assert!(user_ids(&home, &builtin()).is_empty());
        for (name, manifest) in [
            ("hiyori", true),
            ("aki-2", true),
            ("koharu", true),
            ("Upper", true),
            ("empty", false),
        ] {
            let d = home.characters_dir().join(name);
            fs::create_dir_all(&d).unwrap();
            if manifest {
                fs::write(d.join("manifest.json"), "{}").unwrap();
            }
        }
        assert_eq!(user_ids(&home, &builtin()), ["aki-2", "hiyori"]);
        assert_eq!(all(&home), ["koharu", "clawd", "aki-2", "hiyori"]);
    }

    #[test]
    fn assets_stay_inside_the_character_folder() {
        let home = MarimoHome::at("/m");
        let root = home.characters_dir();
        for (path, expected) in [
            ("/hiyori/idle.png", Some(root.join("hiyori/idle.png"))),
            (
                "/hiyori/img/a%20b.png",
                Some(root.join("hiyori/img/a b.png")),
            ),
            ("/hiyori/../koharu/idle.png", None),
            ("/hiyori/%2E%2E/x.png", None),
            ("/hiyori/", None),
            ("/hiyori", None),
            ("/../idle.png", None),
            ("/Hiyori/idle.png", None),
            ("/hiyori/%zz.png", None),
        ] {
            assert_eq!(asset_path(&home, path), expected, "path {path:?}");
        }
    }
}
