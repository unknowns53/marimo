#!/usr/bin/env bash
# macOS 用です。リリースを作るのは開発に使う Mac からなので、Windows 用は用意していません。
set -euo pipefail

usage() {
  cat >&2 <<'EOF'
使い方: tools/release.sh <バージョン>

バージョンのファイルを <バージョン> に書き換えて main へコミットし、push します。main の CI がテストとビルドを終えたら、
v<バージョン> のタグを push して、タグの CI がリリースを公開し終えるまで待ちます。
0.1.3 のように - を含まないバージョンは正式なリリースに、0.1.3-beta.2 のように - を含むバージョンはプレリリースになります。

プレリリースは feature/ で始まるブランチからも出せます。そのときはバージョンのコミットをそのブランチへ push し、
続けてタグを push します。ブランチへの push では CI がビルドしないので、タグの CI が検査とビルドを行います。
EOF
}

fail() {
  echo "エラー: $*" >&2
  exit 1
}

[[ $# -eq 1 ]] || { usage; exit 1; }
[[ "$1" != "-h" && "$1" != "--help" ]] || { usage; exit 0; }
version="$1"
# SemVer のバージョン。タグの CI も同じバージョンを四つのファイルと照らし合わせる。
[[ "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z-]+(\.[0-9A-Za-z-]+)*)?$ ]] ||
  fail "バージョン $version は 0.1.3 や 0.1.3-beta.2 の形ではありません。"
tag="v$version"

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

command -v gh >/dev/null || fail "gh が見つかりません。GitHub CLI を入れてから実行してください。"
gh auth status >/dev/null 2>&1 || fail "gh が GitHub にログインしていません。gh auth login を実行してください。"

branch="$(git branch --show-current)"
if [[ "$branch" == feature/* ]]; then
  [[ "$version" == *-* ]] ||
    fail "正式なリリースは main からだけ出せます。feature/ のブランチから出せるのは 0.1.3-beta.2 のように - を含むプレリリースです。"
elif [[ "$branch" != "main" ]]; then
  fail "今のブランチは「${branch:-（ブランチなし）}」です。main か feature/ で始まるブランチへ切り替えてから実行してください。"
fi
dirty="$(git status --porcelain --untracked-files=no)"
if [[ -n "$dirty" ]]; then
  echo "$dirty" >&2
  fail "上のファイルにコミットしていない変更があります。コミットするか取り消してから実行してください。"
fi

# まだ push していないブランチには取ってくる先が無いので、pull を飛ばす。
if git rev-parse -q --verify "refs/remotes/origin/$branch" >/dev/null; then
  echo "最新の $branch を pull しています"
  git pull --ff-only origin "$branch"
fi
if git rev-parse -q --verify "refs/tags/$tag" >/dev/null || [[ -n "$(git ls-remote --tags origin "refs/tags/$tag")" ]]; then
  fail "タグ $tag はすでにあります。別のバージョンを指定してください。"
fi

echo "バージョンを $version に書き換えています"
# [workspace.package] の version だけが行頭に version = を持つ。依存の version はインライン表の中にある。
sed -i '' -E "s/^version = \"[^\"]*\"$/version = \"$version\"/" Cargo.toml
# tauri.conf.json で "version" を持つのは最上位の一つだけである。
sed -i '' -E "s/^  \"version\": \"[^\"]*\",$/  \"version\": \"$version\",/" app/src-tauri/tauri.conf.json
# package.json と package-lock.json の先頭と packages[""] のバージョンをそろえて書き換える。
(cd app && npm version "$version" --no-git-tag-version --allow-same-version >/dev/null)
# ワークスペースのクレートのバージョンだけを書き換え、依存のバージョンは動かさない。
cargo update --workspace --offline --quiet

found="$(
  {
    sed -n -E 's/^version = "([^"]*)"$/\1/p' Cargo.toml
    sed -n -E 's/^  "version": "([^"]*)",$/\1/p' app/src-tauri/tauri.conf.json
    node -p 'const p = require("./app/package.json"), l = require("./app/package-lock.json"); [p.version, l.version, l.packages[""].version].join("\n")'
  } | sort -u
)"
[[ "$found" == "$version" ]] || fail "バージョンのファイルの書き換えが合いません（$(echo "$found" | tr '\n' ' ')）。git checkout -- . で戻してください。"

git add Cargo.toml Cargo.lock app/src-tauri/tauri.conf.json app/package.json app/package-lock.json
# main の CI が落ちて直したあとに同じバージョンでやり直すときは、バージョンのファイルがもう書き換わっているので、
# コミットせずに今の main の先端にタグを付ける。
if git diff --cached --quiet; then
  echo "バージョンはすでに $version なので、コミットせずに今の $branch を使います"
else
  git commit -q -m "Bump the version to $version"
fi
sha="$(git rev-parse HEAD)"
echo "$branch へ push しています（${sha:0:12}）"
git push -q -u origin "$branch"

# push してから実行が一覧に出るまで数秒かかる。
run_of() {
  local event_ref="$1" id
  for _ in $(seq 1 30); do
    id="$(gh run list --workflow CI --commit "$sha" --branch "$event_ref" --json databaseId --jq '.[0].databaseId // empty' 2>/dev/null || true)"
    if [[ -n "$id" ]]; then
      echo "$id"
      return 0
    fi
    sleep 4
  done
  return 1
}

# 実行が終わるまで状態を問い合わせる。成功なら 0、失敗なら 1、状態を続けて取得できなければ 2 を返す。gh run watch は
# 通信が一度切れただけでも CI の失敗と同じ終了コードで終わるので使わない。
wait_run() {
  local id="$1" interval="$2" errors=0 state
  while :; do
    if state="$(gh run view "$id" --json status,conclusion --jq '.status + " " + .conclusion' 2>/dev/null)"; then
      errors=0
      case "$state" in
        "completed success") return 0 ;;
        completed*) return 1 ;;
      esac
    else
      errors=$((errors + 1))
      ((errors < 10)) || return 2
    fi
    sleep "$interval"
  done
}

unreachable() {
  echo "$1 の CI（$2）の状態を GitHub から 10 回続けて取得できませんでした。通信を確かめ、https://github.com/$(gh repo view --json nameWithOwner --jq .nameWithOwner 2>/dev/null || echo '<リポジトリ>')/actions/runs/$2 で結果を確認してください。"
}

# main では、main の CI のビルドをタグの CI がコピーするので、それを待ってからタグを付ける。ブランチへの push では
# CI がビルドしないので、すぐにタグを付け、タグの CI に検査とビルドを任せる。
if [[ "$branch" == "main" ]]; then
  if ! main_run="$(run_of main)"; then
    # ci.yml の paths-ignore に当たるファイルだけを変えた push では、main の CI が走らない。バージョンのファイルが
    # もう書き換わっていてコミットを作らなかったときに、先端がそういうコミットだと待っても実行が現れない。
    hint=""
    changed="$(git diff --name-only "$sha^" "$sha" 2>/dev/null || true)"
    if [[ -n "$changed" && -z "$(grep -v -E '\.md$|^docs/|^LICENSE-' <<<"$changed" || true)" ]]; then
      hint="先端のコミット（${sha:0:12}）は文書（*.md、docs/、LICENSE-*）だけを変えたもので、文書だけの push では main の CI は走りません。gh workflow run CI --ref main で CI を走らせてから、バージョンを変えずにもう一度実行してください。"
    fi
    fail "main の CI の実行が見つかりません。${hint}https://github.com/$(gh repo view --json nameWithOwner --jq .nameWithOwner 2>/dev/null || echo '<リポジトリ>')/actions を確認してください。"
  fi
  echo "main の CI（${main_run}）がテストとビルドを終えるのを待っています"
  waited=0
  wait_run "$main_run" 30 || waited=$?
  ((waited != 2)) || fail "$(unreachable main "$main_run") タグは付けていません。"
  ((waited == 0)) ||
    fail "main の CI（${main_run}）が失敗しました。gh run view $main_run --log-failed で理由を確認し、直してからバージョンを変えずにもう一度実行してください（バージョンのコミットは main に残っています）。タグは付けていません。"
fi

echo "タグ $tag を push しています"
git tag "$tag" "$sha"
git push -q origin "$tag"

tag_run="$(run_of "$tag")" || fail "タグの CI の実行が見つかりません。リリースができているかを gh release view $tag で確認してください。"
echo "タグの CI（${tag_run}）がリリースを公開するのを待っています"
waited=0
wait_run "$tag_run" 15 || waited=$?
((waited != 2)) || fail "$(unreachable タグ "$tag_run")"
((waited == 0)) ||
  fail "タグの CI（${tag_run}）が失敗しました。gh run view $tag_run --log-failed で理由を確認してください。"
gh release view "$tag" --json url,isPrerelease --jq '"\(if .isPrerelease then "プレリリース" else "正式なリリース" end)を公開しました: \(.url)"'
