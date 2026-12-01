use std::sync::Mutex;

use marimo_core::{Lang, Snapshot, Status};
use serde::Deserialize;
use tauri::image::Image;
use tauri::menu::{
    CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, MenuItemKind, PredefinedMenuItem, Submenu,
};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::scale::{self, PanelDisplay, PanelStyle, RowOrder};
use crate::{AppState, acknowledged};

/// トレイで選んだ表示を保存したあと、その表示の全体をフロントエンドへ送るイベント。フロントエンドは
/// 反映だけをして保存し直さない。保存をフロントエンドの折り返しに任せると、聞き始める前の選択が消え、
/// 続けて選んだ反転が同じ保存値から作られて一回分になるからである。
const PANEL_DISPLAY_EVENT: &str = "tray-panel-display";

/// 既読の集合はフロントエンドが持つので、トレイの「すべて既読にする」は押されたことだけを送る。
const MARK_ALL_READ_EVENT: &str = "tray-mark-all-read";

/// どのセッションを開くかを決めるのに要る既読の集合はフロントエンドが持つので、選ばれたキーだけを送る。
const SESSION_EVENT: &str = "tray-session";

// 右クリックメニューの項目もこのアイコンの on_menu_event に届くので、自動で振られる ID と重ならない
// 接頭辞を付けて見分ける。自動の ID は数字だけなので、どちらの接頭辞とも重ならない。セッションの項目は
// キーが何であっても固定の項目の ID にならないよう、別の接頭辞にする。
const SESSION_PREFIX: &str = "tray-session:";
const TOGGLE: &str = "tray:toggle";
const RESET_POSITION: &str = "tray:reset-position";
const SHOW_CHARACTER: &str = "tray:show-character";
const COLLAPSED: &str = "tray:collapsed";
// 並べ方の項目の ID は、この接頭辞に RowOrder の保存名を続けたものにする。
const ORDER_PREFIX: &str = "tray:order-";
const MARK_ALL_READ: &str = "tray:mark-all-read";
const UPDATE: &str = "tray:update";
const STATS: &str = "tray:stats";
const SETTINGS: &str = "tray:settings";
const HELP: &str = "tray:help";
const QUIT: &str = "tray:quit";

pub struct Tray {
    icon: TrayIcon<Wry>,
    menu: Menu<Wry>,
    // メニューの先頭に差し込んだセッションの項目と、その後ろの区切り。差し替えるときにこれだけを外す。
    sessions: Mutex<Vec<MenuItemKind<Wry>>>,
    attention: Mutex<Attention>,
    toggle: MenuItem<Wry>,
    reset_position: MenuItem<Wry>,
    show_character: CheckMenuItem<Wry>,
    collapsed: CheckMenuItem<Wry>,
    orders: Vec<(RowOrder, CheckMenuItem<Wry>)>,
    order_menu: Submenu<Wry>,
    mark_all_read: MenuItem<Wry>,
    // 今日の要約はフロントエンドが記録を集計して送ってくる。届くまでと言語を変えた直後は stats_label を出す。
    stats: MenuItem<Wry>,
    settings: MenuItem<Wry>,
    help: MenuItem<Wry>,
    quit: MenuItem<Wry>,
    // 新しいバージョンがあるときだけ「統計…」の上に差し込む項目と、その版。言語を変えたら版から文言を作り直す。
    update: Mutex<Option<(String, MenuItem<Wry>)>>,
    lang: Mutex<Lang>,
}

/// フロントエンドの panelModel.ts の TrayItem と同じ形。key は sessionKey である。
#[derive(Debug, Deserialize)]
pub struct TraySession {
    key: String,
    label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attention {
    None,
    Waiting,
    Error,
}

// 集約は承認待ちをエラーより上に置くので、集約だけを見れば「一つでも承認待ちがあれば承認待ち、
// 無くてエラーがあればエラー」になる。
fn attention(aggregate: Status) -> Attention {
    match aggregate {
        Status::Waiting => Attention::Waiting,
        Status::Error => Attention::Error,
        Status::Idle | Status::Working | Status::Done => Attention::None,
    }
}

impl Tray {
    fn lang(&self) -> Lang {
        *self.lang.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 先頭のセッションの一覧は、文言をフロントエンドが作って送り直すので、ここでは付け直さない。
    pub fn relabel(&self, lang: Lang) {
        *self.lang.lock().unwrap_or_else(|e| e.into_inner()) = lang;
        let visible = self
            .menu
            .app_handle()
            .get_webview_window("main")
            .and_then(|w| w.is_visible().ok())
            .unwrap_or(true);
        let results = [
            self.toggle.set_text(toggle_label(visible, lang)),
            self.reset_position.set_text(reset_position_label(lang)),
            self.show_character.set_text(show_character_label(lang)),
            self.collapsed.set_text(collapsed_label(lang)),
            self.order_menu.set_text(order_menu_label(lang)),
            self.mark_all_read.set_text(mark_all_read_label(lang)),
            self.stats.set_text(stats_label(lang)),
            self.settings.set_text(settings_label(lang)),
            self.help.set_text(help_label(lang)),
            self.quit.set_text(quit_label(lang)),
        ]
        .into_iter()
        .chain(
            self.orders
                .iter()
                .map(|(order, item)| item.set_text(order_label(*order, lang))),
        )
        .chain(
            self.update
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .map(|(version, item)| item.set_text(update_label(version, lang))),
        );
        if let Some(Err(e)) = results.into_iter().find(Result::is_err) {
            eprintln!("marimo: cannot update the tray menu: {e}");
        }
    }

    pub fn reflect(&self, display: PanelDisplay) {
        let results = [
            self.show_character.set_checked(display.show_character),
            self.collapsed
                .set_checked(display.panel_style == PanelStyle::Collapsed),
        ]
        .into_iter()
        .chain(
            self.orders
                .iter()
                .map(|(order, item)| item.set_checked(display.row_order == *order)),
        );
        if let Some(Err(e)) = results.into_iter().find(Result::is_err) {
            eprintln!("marimo: cannot update the tray menu: {e}");
        }
    }

    pub fn set_any_unread(&self, any: bool) {
        if let Err(e) = self.mark_all_read.set_enabled(any) {
            eprintln!("marimo: cannot update the tray menu: {e}");
        }
    }

    /// メニューを作り直すと他の項目のチェックや使えるかどうかを付け直すことになるので、先頭の項目だけを差し替える。
    /// None のときは今日の記録が無いので、要約の代わりに stats_label を出す。
    pub fn set_stats(&self, summary: Option<&str>) {
        let text = summary.unwrap_or_else(|| stats_label(self.lang()));
        if let Err(e) = self.stats.set_text(text) {
            eprintln!("marimo: cannot update the tray menu: {e}");
        }
    }

    pub fn set_sessions(&self, sessions: &[TraySession], more: usize) {
        let mut leading = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(e) = self.replace_sessions(&mut leading, sessions, more) {
            eprintln!("marimo: cannot update the tray menu: {e}");
        }
    }

    /// latest が Some のときは「X に更新できます」を出し、None のときは外す。メインスレッドから呼ぶ。
    fn set_update(&self, latest: Option<&str>) {
        if let Err(e) = self.replace_update(latest) {
            eprintln!("marimo: cannot update the tray menu: {e}");
        }
    }

    fn replace_update(&self, latest: Option<&str>) -> tauri::Result<()> {
        let lang = self.lang();
        let mut current = self.update.lock().unwrap_or_else(|e| e.into_inner());
        match (latest, current.as_mut()) {
            (Some(version), Some((shown, item))) => {
                item.set_text(update_label(version, lang))?;
                *shown = version.to_owned();
                Ok(())
            }
            (Some(version), None) => {
                let app = self.menu.app_handle();
                let item = MenuItem::with_id(
                    app,
                    UPDATE,
                    update_label(version, lang),
                    true,
                    None::<&str>,
                )?;
                let at = self
                    .menu
                    .items()?
                    .iter()
                    .position(|i| i.id() == STATS)
                    .unwrap_or(0);
                self.menu.insert(&item, at)?;
                *current = Some((version.to_owned(), item));
                Ok(())
            }
            (None, Some((_, item))) => {
                self.menu.remove(item)?;
                *current = None;
                Ok(())
            }
            (None, None) => Ok(()),
        }
    }

    // 途中で失敗しても、メニューに残っている項目だけを leading に残し、次の差し替えで外せるようにする。
    fn replace_sessions(
        &self,
        leading: &mut Vec<MenuItemKind<Wry>>,
        sessions: &[TraySession],
        more: usize,
    ) -> tauri::Result<()> {
        while let Some(item) = leading.pop() {
            if let Err(e) = self.menu.remove(&item) {
                leading.push(item);
                return Err(e);
            }
        }
        let app = self.menu.app_handle();
        let mut next = Vec::new();
        for session in sessions {
            // muda は & を手前の文字のニーモニックの指定として扱うので、タイトルの & はそのまま見えるよう重ねる。
            let label = session.label.replace('&', "&&");
            let id = format!("{SESSION_PREFIX}{}", session.key);
            next.push(MenuItem::with_id(app, id, label, true, None::<&str>)?.kind());
        }
        if more > 0 {
            let label = self
                .lang()
                .pick(format!("ほか {more} 件"), format!("{more} More"));
            next.push(MenuItem::new(app, label, false, None::<&str>)?.kind());
        }
        if !next.is_empty() {
            next.push(PredefinedMenuItem::separator(app)?.kind());
        }
        for (position, item) in next.into_iter().enumerate() {
            self.menu.insert(&item, position)?;
            leading.push(item);
        }
        Ok(())
    }

    fn show_attention(&self, next: Attention) {
        let mut current = self.attention.lock().unwrap_or_else(|e| e.into_inner());
        if *current == next {
            return;
        }
        // set_icon は macOS でテンプレート画像のフラグを外してしまうので、画像とフラグを一度に替える。
        let (image, template) = icon(next);
        match self.icon.set_icon_with_as_template(Some(image), template) {
            Ok(()) => *current = next,
            Err(e) => eprintln!("marimo: cannot update the tray icon: {e}"),
        }
    }
}

/// 新しいバージョンの項目を出し入れする。latest が Some のときは「X に更新できます」を出し、None のときは外す。
///
/// メニューの操作はメインスレッドで動き、ほかのスレッドから呼ぶと終わるまで待つ。更新の確認のスレッドが項目の
/// ロックを持ったまま待つと、同じロックを取る relabel（言語を変える同期コマンドはメインスレッドで動く）と互いに待って
/// 止まるので、show_status と同じくロックを取るところからメインスレッドで行う。
pub fn show_update(app: &AppHandle, latest: Option<String>) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(state) = handle.try_state::<AppState>()
            && let Some(tray) = state.tray.get()
        {
            tray.set_update(latest.as_deref());
        }
    });
}

/// ウィンドウが隠れている間は webview が止まりうるので、フロントエンドを通さずスナップショットを作った側から呼ぶ。
/// ウィンドウを隠している間は webview が止まりうるので、アイコンはフロントエンドに頼らず Rust が決める。
/// 既読の集合はフロントエンドが送ってきたものを AppState が覚えていて、画面で折りたたんだ完了とエラーを
/// アイコンにも出さない。
///
/// アイコンの差し替えはメインスレッドで動き、ほかのスレッドから呼ぶと終わるまで待つ。watcher のスレッドが既読の集合の
/// ロックを持ったまま待つと、同じロックを取る set_acknowledged（同期コマンドはメインスレッドで動く）と互いに待って
/// 止まるので、ロックを取るところからメインスレッドで行う。
pub fn show_status(app: &AppHandle, snapshot: &Snapshot) {
    let handle = app.clone();
    let snapshot = snapshot.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(state) = handle.try_state::<AppState>()
            && let Some(tray) = state.tray.get()
        {
            let read = state.acknowledged.lock().unwrap_or_else(|e| e.into_inner());
            tray.show_attention(attention(acknowledged::effective_aggregate(
                &snapshot, &read,
            )));
        }
    });
}

fn toggle_label(visible: bool, lang: Lang) -> &'static str {
    if visible {
        lang.pick("marimo を隠す", "Hide marimo")
    } else {
        lang.pick("marimo を表示", "Show marimo")
    }
}

fn reset_position_label(lang: Lang) -> &'static str {
    lang.pick("位置をリセット", "Reset Position")
}

fn show_character_label(lang: Lang) -> &'static str {
    lang.pick("立ち絵を表示", "Show Character")
}

fn collapsed_label(lang: Lang) -> &'static str {
    lang.pick("パネルを隠す", "Hide Panel")
}

fn order_menu_label(lang: Lang) -> &'static str {
    lang.pick("並べ方", "Sort Order")
}

fn mark_all_read_label(lang: Lang) -> &'static str {
    lang.pick("すべて既読にする", "Mark All as Read")
}

fn stats_label(lang: Lang) -> &'static str {
    lang.pick("統計…", "Statistics…")
}

fn settings_label(lang: Lang) -> &'static str {
    lang.pick("設定…", "Settings…")
}

fn help_label(lang: Lang) -> &'static str {
    lang.pick("ヘルプ", "Help")
}

fn quit_label(lang: Lang) -> &'static str {
    lang.pick("終了", "Quit")
}

// macOS のメニューバーは黒だけのテンプレート画像を明暗に合わせて塗り分ける。Windows の通知領域は
// テンプレート画像を扱わず黒のままになり暗いタスクバーに沈むので、色の付いた画像を使う。
#[cfg(target_os = "macos")]
fn quiet_icon() -> (Image<'static>, bool) {
    (tauri::include_image!("icons/tray-template.png"), true)
}

#[cfg(not(target_os = "macos"))]
fn quiet_icon() -> (Image<'static>, bool) {
    (tauri::include_image!("icons/tray-color.png"), false)
}

// 気付かせたい状態の絵は色で見分けるので、macOS でもテンプレート画像にしない。
fn icon(attention: Attention) -> (Image<'static>, bool) {
    match attention {
        Attention::None => quiet_icon(),
        Attention::Waiting => (tauri::include_image!("icons/tray-waiting.png"), false),
        Attention::Error => (tauri::include_image!("icons/tray-error.png"), false),
    }
}

pub fn build(app: &AppHandle, display: PanelDisplay, lang: Lang) -> tauri::Result<Tray> {
    let toggle_item = MenuItem::with_id(app, TOGGLE, toggle_label(true, lang), true, None::<&str>)?;
    let reset_position = MenuItem::with_id(
        app,
        RESET_POSITION,
        reset_position_label(lang),
        true,
        None::<&str>,
    )?;
    let show_character = CheckMenuItem::with_id(
        app,
        SHOW_CHARACTER,
        show_character_label(lang),
        true,
        display.show_character,
        None::<&str>,
    )?;
    let collapsed = CheckMenuItem::with_id(
        app,
        COLLAPSED,
        collapsed_label(lang),
        true,
        display.panel_style == PanelStyle::Collapsed,
        None::<&str>,
    )?;
    let orders = RowOrder::ALL
        .into_iter()
        .map(|order| {
            let item = CheckMenuItem::with_id(
                app,
                format!("{ORDER_PREFIX}{}", order.as_str()),
                order_label(order, lang),
                true,
                display.row_order == order,
                None::<&str>,
            )?;
            Ok((order, item))
        })
        .collect::<tauri::Result<Vec<_>>>()?;
    let order_items: Vec<&dyn IsMenuItem<Wry>> = orders
        .iter()
        .map(|(_, item)| item as &dyn IsMenuItem<Wry>)
        .collect();
    let order_menu = Submenu::with_items(app, order_menu_label(lang), true, &order_items)?;
    let mark_all_read = MenuItem::with_id(
        app,
        MARK_ALL_READ,
        mark_all_read_label(lang),
        false,
        None::<&str>,
    )?;
    let stats = MenuItem::with_id(app, STATS, stats_label(lang), true, None::<&str>)?;
    let settings = MenuItem::with_id(app, SETTINGS, settings_label(lang), true, None::<&str>)?;
    let help = MenuItem::with_id(app, HELP, help_label(lang), true, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, quit_label(lang), true, None::<&str>)?;
    let menu = Menu::with_items(
        app,
        &[
            &toggle_item,
            &reset_position,
            &PredefinedMenuItem::separator(app)?,
            &show_character,
            &collapsed,
            &order_menu,
            &PredefinedMenuItem::separator(app)?,
            &mark_all_read,
            &PredefinedMenuItem::separator(app)?,
            &stats,
            &settings,
            &help,
            &quit,
        ],
    )?;
    let (image, template) = icon(Attention::None);
    let icon = TrayIconBuilder::with_id("main")
        .icon(image)
        .icon_as_template(template)
        .tooltip("marimo")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(on_menu_event)
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(Tray {
        icon,
        menu,
        sessions: Mutex::new(Vec::new()),
        attention: Mutex::new(Attention::None),
        toggle: toggle_item,
        reset_position,
        show_character,
        collapsed,
        orders,
        order_menu,
        mark_all_read,
        stats,
        settings,
        help,
        quit,
        update: Mutex::new(None),
        lang: Mutex::new(lang),
    })
}

fn update_label(version: &str, lang: Lang) -> String {
    lang.pick(
        format!("{version} に更新できます"),
        format!("Update Available: {version}"),
    )
}

// panelModel.ts の ROW_ORDER_LABEL と揃える。
fn order_label(order: RowOrder, lang: Lang) -> &'static str {
    match order {
        RowOrder::Started => lang.pick("開始順", "Start Time"),
        RowOrder::Status => lang.pick("状態順", "Status"),
        RowOrder::Updated => lang.pick("更新順", "Last Update"),
    }
}

fn chosen_display(id: &str, current: PanelDisplay) -> Option<PanelDisplay> {
    match id {
        SHOW_CHARACTER => Some(PanelDisplay {
            show_character: !current.show_character,
            ..current
        }),
        COLLAPSED => Some(PanelDisplay {
            panel_style: match current.panel_style {
                PanelStyle::Detail => PanelStyle::Collapsed,
                PanelStyle::Collapsed => PanelStyle::Detail,
            },
            ..current
        }),
        id => id
            .strip_prefix(ORDER_PREFIX)
            .and_then(RowOrder::parse)
            .map(|row_order| PanelDisplay {
                row_order,
                ..current
            }),
    }
}

fn on_menu_event(app: &AppHandle, event: MenuEvent) {
    match event.id().as_ref() {
        TOGGLE => toggle(app),
        RESET_POSITION => crate::reset_position(app),
        MARK_ALL_READ => {
            if let Err(e) = app.emit(MARK_ALL_READ_EVENT, ()) {
                eprintln!("marimo: cannot send the tray choice: {e}");
            }
        }
        STATS => crate::settings::open_section(app, "stats"),
        SETTINGS => crate::settings::open(app),
        HELP => crate::open_help_page(app),
        UPDATE => crate::settings::open_section(app, "update"),
        QUIT => app.exit(0),
        id if id.starts_with(SESSION_PREFIX) => {
            let key = &id[SESSION_PREFIX.len()..];
            if let Err(e) = app.emit(SESSION_EVENT, key) {
                eprintln!("marimo: cannot send the tray choice: {e}");
            }
        }
        id => {
            let Some(state) = app.try_state::<AppState>() else {
                return;
            };
            let current = scale::load_panel_display(&state.home).unwrap_or_default();
            let Some(next) = chosen_display(id, current) else {
                return;
            };
            // 押した項目のチェックはメニューが自分で反転させるので、保存できたかどうかに合わせて付け直す。
            // 保存できなかったときは、次の選択も今の保存値から作られるよう画面にも反映しない。
            let saved = match scale::save_panel_display(&state.home, next) {
                Ok(()) => next,
                Err(e) => {
                    eprintln!("marimo: cannot save the tray choice: {e}");
                    current
                }
            };
            if let Some(tray) = state.tray.get() {
                tray.reflect(saved);
            }
            if saved == next {
                crate::sync_window_frame(app, saved.frame());
                if let Err(e) = app.emit(PANEL_DISPLAY_EVENT, saved) {
                    eprintln!("marimo: cannot send the tray choice: {e}");
                }
            }
        }
    }
}

pub(crate) fn toggle(app: &AppHandle) {
    let visible = app
        .get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(true);
    set_visible(app, !visible);
}

/// 隠したことは保存せず、起動するといつも表示から始める。隠している間は、クリックを通す判定の
/// スレッドがカーソルを追わないようにする。
pub fn set_visible(app: &AppHandle, visible: bool) {
    let (Some(window), Some(state)) = (app.get_webview_window("main"), app.try_state::<AppState>())
    else {
        return;
    };
    state.hits.set_hidden(!visible);
    let result = if visible {
        window.show()
    } else {
        window.hide()
    };
    if let Err(e) = result {
        eprintln!("marimo: cannot change window visibility: {e}");
        state.hits.set_hidden(visible);
        return;
    }
    if let Some(tray) = state.tray.get()
        && let Err(e) = tray.toggle.set_text(toggle_label(visible, tray.lang()))
    {
        eprintln!("marimo: cannot update the tray menu: {e}");
    }
}
