//! How hosts look here: the icon and color each host keeps for every goatty
//! (`goatty_net::look`, docs/pairing.md). Every connection says how its host
//! looks and when that changes; a copy in `host-looks.json` covers hosts that
//! are off. What's chosen while a host can't be reached is sent the next time
//! it connects.

use std::path::PathBuf;
use std::sync::{Arc, Weak};

use goatty_client::Connection;
use goatty_config::HostColor;
use goatty_net::look::{HostLook, LookMsg, Looks};
use gpui::App;
use parking_lot::Mutex;

use crate::hosts::pool;
use crate::settings::AppSettings;
use crate::ui::icons::Icon;
use crate::workspace::groups;

/// How connections to this computer are named.
const LOCAL: &str = "local";

struct State {
    /// `None` until read.
    looks: Option<Looks>,
    /// A color shown while the picker is being dragged, not chosen yet.
    preview: Option<(String, HostColor)>,
    events: Option<flume::Sender<Heard>>,
}

static STATE: Mutex<State> = Mutex::new(State { looks: None, preview: None, events: None });

/// Held while the file is written, so the last state wins.
static SAVING: Mutex<()> = Mutex::new(());

/// The host behind `conn` said how it looks.
struct Heard {
    name: String,
    conn: Weak<Connection>,
    msg: LookMsg,
}

fn state_file() -> Option<PathBuf> {
    goatty_config::color_history::state_dir_from(|k| std::env::var(k).ok()).map(|d| d.join("host-looks.json"))
}

fn load() -> Looks {
    state_file().map(|p| Looks::load(&p)).unwrap_or_default()
}

fn save() {
    let _saving = SAVING.lock();
    let Some(looks) = STATE.lock().looks.clone() else { return };
    if let Some(path) = state_file()
        && let Err(e) = looks.save(&path)
    {
        log::warn!("couldn't save {}: {e:#}", path.display());
    }
}

/// Follow what connected hosts say.
pub fn init(cx: &mut App) {
    let (tx, rx) = flume::unbounded();
    STATE.lock().events = Some(tx);
    cx.spawn(async move |cx| {
        let looks = cx.background_executor().spawn(async { load() }).await;
        STATE.lock().looks.get_or_insert(looks);
        cx.update(|cx| cx.refresh_windows());
        while let Ok(Heard { name, conn, msg }) = rx.recv_async().await {
            let (changed, send) = STATE.lock().looks.get_or_insert_default().heard(&name, &msg);
            if changed {
                cx.background_executor().spawn(async { save() }).detach();
                cx.update(|cx| cx.refresh_windows());
            }
            if let (Some(look), Some(conn)) = (send, conn.upgrade()) {
                cx.background_executor().spawn(async move { send_look(&conn, look) }).detach();
            }
        }
    })
    .detach();
}

/// Hear how the host behind `conn` looks, now and later.
pub fn watch(conn: &Arc<Connection>) {
    let Some(events) = STATE.lock().events.clone() else { return };
    let (name, weak) = (conn.endpoint().label().to_owned(), Arc::downgrade(conn));
    conn.watch_look(Arc::new(move |msg| {
        let _ = events.send(Heard { name: name.clone(), conn: weak.clone(), msg: msg.clone() });
    }));
}

/// Blocks. The host answers with the look it has then, which [`watch`] hears.
fn send_look(conn: &Connection, look: HostLook) {
    if let Err(e) = conn.set_look(look) {
        log::info!("{} doesn't know its new look yet: {e:#}", conn.endpoint().label());
    }
}

/// `name`, or another name of its computer that has a look.
fn known_name(looks: &Looks, name: &str) -> String {
    let name = if name == groups::LOCAL_LABEL { LOCAL } else { name };
    if looks.names.contains_key(name) {
        return name.to_owned();
    }
    crate::routes::other_names(name).into_iter().find(|n| looks.names.contains_key(n)).unwrap_or_else(|| name.to_owned())
}

fn look(name: &str) -> Option<HostLook> {
    let state = STATE.lock();
    let looks = state.looks.as_ref()?;
    // Most users choose none: don't look for other names then.
    if looks.hosts.is_empty() {
        return None;
    }
    looks.named(&known_name(looks, name)).cloned()
}

/// The icon chosen for the host shown as `name`.
pub fn chosen_icon(name: &str) -> Option<&'static str> {
    look(name)?.icon()
}

/// The icon of the host shown as `name`; `or`: when nobody chose one.
pub fn icon(name: &str, or: Icon) -> Icon {
    chosen_icon(name).and_then(Icon::by_name).unwrap_or(or)
}

/// This computer's icon.
pub fn local_icon() -> Icon {
    icon(LOCAL, Icon::Monitor)
}

/// The color the host shown as `name` keeps for every goatty (or that's
/// being tried out).
pub fn color(name: &str) -> Option<HostColor> {
    if let Some((n, c)) = &STATE.lock().preview
        && n == name
    {
        return Some(*c);
    }
    look(name)?.color.as_deref().and_then(HostColor::parse)
}

/// Show `name` in `color` until one is chosen.
pub fn preview_color(name: &str, color: HostColor, cx: &mut App) {
    STATE.lock().preview = Some((name.to_owned(), color));
    cx.refresh_windows();
}

/// The color [`preview_color`] shows for `name`.
pub fn previewed(name: &str) -> Option<HostColor> {
    STATE.lock().preview.as_ref().filter(|(n, _)| n == name).map(|(_, c)| *c)
}

/// Give the host shown as `name` the icon `icon` everywhere; `None`: the usual one.
pub fn choose_icon(name: &str, icon: Option<&'static str>, cx: &mut App) {
    choose(name, |_| icon.map(str::to_owned), |l| l.color.clone(), cx);
}

/// Give the host shown as `name` the color `color` everywhere; `None`:
/// automatic again. Also kept in `tabs.host_colors`, for hosts whose goattyd
/// is too old to keep it (or that have none).
pub fn choose_color(name: &str, color: Option<HostColor>, cx: &mut App) {
    STATE.lock().preview = None;
    AppSettings::update(cx, |s| groups::choose_color(&mut s.tabs, name, color));
    choose(name, |l| l.icon.clone(), |_| color.map(spelled), cx);
}

fn spelled(color: HostColor) -> String {
    match color {
        HostColor::Ansi(_) => color.name().unwrap_or("blue").to_owned(),
        HostColor::Custom(c) => c.to_string(),
    }
}

fn choose(name: &str, icon: impl Fn(&HostLook) -> Option<String>, color: impl Fn(&HostLook) -> Option<String>, cx: &mut App) {
    let (look, names) = {
        let mut state = STATE.lock();
        let looks = state.looks.get_or_insert_with(load);
        let name = known_name(looks, name);
        let old = looks.named(&name).cloned().unwrap_or_default();
        let look = looks.choose(&name, icon(&old), color(&old));
        let key = looks.names.get(&name).cloned();
        let names: Vec<String> = looks.names.iter().filter(|(_, k)| Some(*k) == key.as_ref()).map(|(n, _)| n.clone()).collect();
        (look, names)
    };
    let conn = pool::all().into_iter().find(|c| c.is_connected() && names.iter().any(|n| n == c.endpoint().label()));
    cx.background_executor()
        .spawn(async move {
            save();
            if let Some(conn) = conn {
                send_look(&conn, look);
            }
        })
        .detach();
    cx.refresh_windows();
}
