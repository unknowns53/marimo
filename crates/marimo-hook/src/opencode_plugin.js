// marimo-opencode-plugin
// marimo-hook install が書いたファイルで、marimo-hook uninstall で消える。手で書き換えると、次の install で
// 元に戻る。OpenCode のセッションの状態を marimo のパネルに出すため、イベントを marimo-hook へ渡す。
import { spawn, spawnSync } from "node:child_process"

const HOOK = __MARIMO_HOOK__

// 行の状態を決めるのに使うイベントだけを渡す。delta のように流量の多いものはここで捨てる。
const FORWARD = new Set([
  "session.created",
  "session.renamed",
  "session.deleted",
  "session.execution.started",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.step.ended",
  "session.tool.input.started",
  "session.tool.called",
  "session.tool.success",
  "session.tool.failed",
  "permission.asked",
  "permission.replied",
  "form.created",
  "form.replied",
  "form.cancelled",
])

// サブエージェントのセッションからは、ターンの始まりと終わり、利用者の答えを待つイベントと、その答えのイベントだけを
// 親の行へ渡す。始まりと終わりで、親の行が動いているサブエージェントを数える。
const FROM_CHILD = new Set([
  "session.execution.started",
  "permission.asked",
  "permission.replied",
  "form.created",
  "form.replied",
  "form.cancelled",
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
])

const LIMIT = 500

// Claude Code や Codex が作業を任せるために起動した OpenCode の会話は、任せた側の行がすでに作業中を
// 示しているので、行を作らない。Claude Code はツールから起動したプロセスの環境に CLAUDECODE=1 を、Codex は
// シェルのコマンドに CODEX_THREAD_ID を入れ、opencode run --standalone が立てる専用のサーバーはそれを受け継ぐ。
// 端末の画面がつなぐバックグラウンドのサービス（opencode serve --service）も、どちらかの中から起動されると
// この値を持ったまま利用者が開いた会話を動かすので、サービスでは見分けに使わない。
const DELEGATED =
  (process.env.CLAUDECODE === "1" || !!process.env.CODEX_THREAD_ID) &&
  !process.argv.includes("--service")

// プラグインが場所ごとに読み込まれても、同じモジュールの値を分け合って同じイベントを二度渡さない。
const seen = new Set()
const children = new Map()
const known = new Map()
const tools = new Map()
const models = new Map()
const lastText = new Map()
const windows = new Map()
const queue = []
let running = false
let listing = Promise.resolve()

function remember(map, key, value) {
  map.delete(key)
  map.set(key, value)
  if (map.size > LIMIT) map.delete(map.keys().next().value)
}

function firstTime(id) {
  if (typeof id !== "string") return true
  if (seen.has(id)) return false
  seen.add(id)
  if (seen.size > LIMIT) seen.delete(seen.values().next().value)
  return true
}

// marimo-hook は一つのイベントごとに起動する。続けて届いたイベントを別々のプロセスで同時に書くと
// 書く順が入れ替わり、完了の後に作業中へ戻ることがあるので、前のプロセスが終わってから次を起動する。
// 待つのはこの列だけで、OpenCode の処理は待たせない。
function send(payload) {
  if (queue.length >= LIMIT) queue.shift()
  queue.push(JSON.stringify(payload))
  if (!running) next()
}

function next() {
  const body = queue.shift()
  if (body === undefined) {
    running = false
    return
  }
  running = true
  let finished = false
  const finish = () => {
    if (finished) return
    finished = true
    clearTimeout(timer)
    next()
  }
  const timer = setTimeout(finish, 10000)
  timer.unref?.()
  try {
    // detached にしておかないと、OpenCode が終わるときに書きかけの marimo-hook も一緒に止まる。
    const child = spawn(HOOK, ["opencode-hook"], {
      stdio: ["pipe", "ignore", "ignore"],
      detached: true,
      windowsHide: true,
    })
    child.on("error", finish)
    child.on("close", finish)
    child.stdin.on("error", () => {})
    child.stdin.end(body)
    child.unref()
  } catch {
    finish()
  }
}

// プラグインを外すとき（opencode run --standalone のように OpenCode が終わるときを含む）は、まだ渡して
// いないイベントをその場で渡し切る。終わった後の OpenCode は列の続きを起動しないので、完了の知らせを失う。
// OpenCode の終了を待たせすぎないよう、全体で FLUSH_BUDGET_MS までにとどめ、残りは捨てる。
const FLUSH_BUDGET_MS = 2000
function flush() {
  const deadline = Date.now() + FLUSH_BUDGET_MS
  // 起動済みの marimo-hook が書き終える前に後のイベントを書くと順が入れ替わるので、少し待つ。
  if (running) Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 300)
  for (let body = queue.shift(); body !== undefined; body = queue.shift()) {
    const left = deadline - Date.now()
    if (left <= 0) break
    try {
      spawnSync(HOOK, ["opencode-hook"], {
        input: body,
        stdio: ["pipe", "ignore", "ignore"],
        timeout: left,
        windowsHide: true,
      })
    } catch {}
  }
  queue.length = 0
}

async function lookup(ctx, sessionID) {
  try {
    const info = await ctx.session.get({ sessionID })
    return info?.data ?? info
  } catch {
    return undefined
  }
}

// サブエージェントがさらにサブエージェントを動かすこともあるので、親を持たないセッションまでたどる。
// 途中で親を引けなければ、どの行のものか分からないので undefined を返す。
async function rootOf(ctx, sessionID) {
  let id = sessionID
  for (let depth = 0; depth < 8; depth++) {
    if (known.has(id)) return id
    let parent = children.get(id)
    if (parent === undefined) {
      const info = await lookup(ctx, id)
      if (!info) return undefined
      if (!info.parentID) return id
      parent = info.parentID
      remember(children, id, parent)
    }
    id = parent
  }
  return undefined
}

async function loadWindows(ctx) {
  try {
    const listed = await ctx.model.list({})
    for (const m of Array.isArray(listed) ? listed : (listed?.data ?? [])) {
      if (m?.limit?.context > 0) windows.set(`${m.providerID}/${m.id}`, m.limit.context)
    }
  } catch {}
}

// モデルの一覧は読み込みのときに引いておき、ステップの終わりで待たずに済むようにする。一覧に無いモデルに
// 切り替えたときだけ引き直し、それでも無ければ上限を渡さない。
async function contextWindow(ctx, model) {
  if (!model?.id || !model?.providerID) return undefined
  const key = `${model.providerID}/${model.id}`
  await listing
  if (!windows.has(key)) {
    listing = loadWindows(ctx)
    await listing
    if (!windows.has(key)) windows.set(key, 0)
  }
  return windows.get(key) || undefined
}

async function handle(ctx, event) {
  if (!event || typeof event.type !== "string" || !firstTime(event.id)) return
  const data = event.data ?? {}
  const sessionID = data.sessionID ?? data.form?.sessionID
  if (typeof sessionID !== "string") return
  if (event.type === "session.step.started") {
    remember(models, sessionID, data.model)
    return
  }
  if (event.type === "session.text.ended") {
    remember(lastText, sessionID, data.text)
    return
  }
  if (!FORWARD.has(event.type)) return

  const payload = { id: event.id, type: event.type, location: event.location, data }
  // サブエージェントは親の行の作業として見えるので、自分の行を作らせない。作成のイベントを見ていない
  // セッションは、OpenCode に親と題名と場所を尋ねてから扱う。
  let parent = children.get(sessionID)
  if (event.type === "session.created") {
    if (data.parentID) {
      remember(children, sessionID, data.parentID)
      return
    }
    remember(known, sessionID, true)
  } else if (parent === undefined && !known.has(sessionID)) {
    const info = await lookup(ctx, sessionID)
    // 引けなかったセッションは、サブエージェントかもしれないので覚えず、次のイベントで引き直す。
    if (info?.parentID) {
      parent = info.parentID
      remember(children, sessionID, parent)
    } else if (info) {
      remember(known, sessionID, true)
      payload.session = { title: info.title, directory: info.location?.directory }
    }
  }
  // サブエージェントが実行の許可や質問の答えを待つ間は、親の行を承認待ちとして見せる。marimo-hook は、
  // parent に入れた親の行の中で動くサブエージェントとして扱う。
  if (parent !== undefined) {
    if (!FROM_CHILD.has(event.type)) return
    payload.parent = await rootOf(ctx, parent)
    if (payload.parent !== undefined) send(payload)
    return
  }

  switch (event.type) {
    case "session.tool.input.started":
      remember(tools, data.id, data.name)
      break
    case "session.tool.called":
      payload.tool = tools.get(data.id)
      break
    case "session.tool.success":
    case "session.tool.failed":
      tools.delete(data.id)
      break
    case "session.execution.started":
      lastText.delete(sessionID)
      break
    case "session.execution.succeeded":
      payload.last_text = lastText.get(sessionID)
      break
    case "session.step.ended":
      payload.context_window = await contextWindow(ctx, models.get(sessionID))
      break
  }
  send(payload)
}

export default {
  id: "marimo",
  setup(ctx) {
    if (DELEGATED) return () => {}
    listing = loadWindows(ctx)
    const controller = new AbortController()
    // OpenCode は追いつかない購読を切るので、外すとき以外に切れたら少し置いて購読し直す。
    ;(async () => {
      while (!controller.signal.aborted) {
        try {
          for await (const event of ctx.event.subscribe({ signal: controller.signal })) {
            try {
              await handle(ctx, event)
            } catch {}
          }
        } catch {}
        if (!controller.signal.aborted) await new Promise((resolve) => setTimeout(resolve, 1000))
      }
    })().catch(() => {})
    return () => {
      controller.abort()
      flush()
    }
  },
}
