//! The launcher window: search box, results, preview, actions, footer.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{
    self, Align2, Color32, CornerRadius, Event, Key, Modifiers, Pos2, Rect, RichText, ScrollArea, Sense, Shadow, Stroke, StrokeKind, TextEdit,
    TextureHandle, Ui, UiBuilder, WidgetInfo, WidgetType, pos2, text::LayoutJob, vec2,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::apps::{self, App};
use crate::commands::{self, AppCmd};
use crate::config;
use crate::everything::{self, Error, Health, Results};
use crate::explorer::Scope;
use crate::filters::{self, Filter};
use crate::history::History;
use crate::icons::{self, Image};
use crate::launch::{self, Act, Outcome};
use crate::model::{Icon, IconKey, Item, Kind, Section, Target, glyph};
use crate::projectcard;
use crate::projects::Project;
use crate::search::Engine;
use crate::shell::{self, Event as ShellEvent, MARGIN, Mode, TrayCmd, WIN_W};
use crate::snip::Outcome as Snipped;
use crate::theme::{self, Palette, icons as icon_font, mono, regular, semibold};
use crate::util::{extension, human_age, human_size, now_secs, tilde};
use crate::webpreview::{Source, WebPreview};

const PANEL_W: f32 = WIN_W - 2.0 * MARGIN;
const SEARCH_H: f32 = 58.0;
const LIST_H: f32 = 404.0;
const FOOTER_H: f32 = 38.0;
const LIST_W: f32 = 476.0;
const ROW_H: f32 = 44.0;
const HEADER_H: f32 = 28.0;
const RADIUS: u8 = 14;

pub enum Msg {
    StorageWarning(String),
    Content(u64, Section),
    Clipboard(u64, Option<crate::clipboard::Data>),
    Utility(Result<String, String>, Option<Vec<String>>),
    Shell(ShellEvent),
    Apps(Vec<App>),
    MissingPaths(std::collections::HashSet<String>),
    Projects(Vec<Project>),
    Files(everything::Response),
    Icon(IconKey, u32, Option<Image>),
    /// Whether Everything is running, still indexing, or ready (and how fresh).
    Health(everything::Health),
    /// The color picker closed: the color, or None if it was cancelled.
    Picked(Option<crate::colorpick::Rgb>),
    /// The snipper closed: None if cancelled, else what it made or what went wrong.
    Snipped(Option<Result<Snipped, String>>),
    /// A Recycle Bin move finished: the paths, and Ok(false) if Windows' prompt was cancelled.
    Recycled(Vec<String>, Result<bool, String>),
    /// A repo's preview card is ready.
    Card(projectcard::Card),
}

/// A repo's card: the newest one built, and when it was asked for and built.
#[derive(Default)]
struct CardSlot {
    card: Option<Arc<projectcard::Card>>,
    asked: Option<Instant>,
    built: Option<Instant>,
}

/// The screen tools that take over the whole screen while the launcher steps aside.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Overlay {
    ColorPicker,
    Snip,
}

/// What the launcher showed before it stepped aside for a screen tool.
struct Restore {
    query: String,
    filter: Option<Filter>,
    scope: Option<Scope>,
    mode: Mode,
    /// A message to show on the way back, and whether it's an error.
    toast: Option<(String, bool)>,
}

impl Default for Restore {
    fn default() -> Restore {
        Restore { query: String::new(), filter: None, scope: None, mode: Mode::All, toast: None }
    }
}

enum IconState {
    Pending,
    Ready(TextureHandle),
    Failed,
}

/// A key the launcher handles itself, taken out of egui's input before the text box sees it.
#[derive(Clone, Debug, PartialEq)]
enum KeyCmd {
    Down,
    Up,
    PageDown,
    PageUp,
    Escape,
    ToggleActions,
    DropScope,
    /// Ctrl+Tab / Ctrl+Shift+Tab through the type filters.
    CycleFilter(i32),
    Nth(usize),
    /// Shift+Up/Down: grow the multi-selection.
    Extend(i64),
    /// Ctrl+Space: add or remove the selected row.
    ToggleMark,
    /// A shortcut like "Enter" or "Ctrl+Shift+C", matched against each action's `keys`.
    Combo(String),
}

fn combo(key: Key, m: Modifiers) -> Option<String> {
    let name = match key {
        Key::Enter => "Enter",
        Key::C => "C",
        Key::F => "F",
        Key::E => "E",
        Key::T => "T",
        Key::L => "L",
        Key::G => "G",
        Key::W => "W",
        Key::Delete => "Delete",
        Key::Comma => ",",
        Key::D => "D",
        Key::ArrowUp => "Up",
        Key::ArrowDown => "Down",
        Key::F2 => "F2",
        Key::R => "R",
        Key::H => "H",
        Key::P => "P",
        Key::S => "S",
        Key::O => "O",
        Key::B => "B",
        _ => return None,
    };
    let mut s = String::new();
    if m.ctrl {
        s.push_str("Ctrl+");
    }
    if m.shift {
        s.push_str("Shift+");
    }
    if m.alt {
        s.push_str("Alt+");
    }
    // Letters only mean something with Ctrl; a bare Delete belongs to the search box.
    if !m.ctrl && name.len() == 1 || name == "Delete" && !m.ctrl && !m.shift && !m.alt {
        return None;
    }
    s.push_str(name);
    Some(s)
}

pub struct SlothSearch {
    extra: tools::Extras,
    hwnd: isize,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    engine: Engine,
    everything: Sender<everything::Job>,
    icons: icons::Loader,
    /// Icons and thumbnails, each with the frame it was last drawn on.
    textures: HashMap<(IconKey, u32), (IconState, u64)>,
    pal: Palette,

    query: String,
    built: Option<(String, Option<Scope>, Mode, Option<String>)>,
    /// The type filter shown as a chip (`type:pdf ` typed, picked from the menu, or Ctrl+Tab).
    filter: Option<Filter>,
    filter_menu: bool,
    filter_sel: usize,
    /// Where the filter button is, so its own click doesn't count as "clicked outside".
    filter_button: Rect,
    /// Renaming this favorite: the search box edits its name.
    renaming: Option<Item>,
    /// Put the text cursor at the end on the next frame (after the text was rewritten).
    cursor_end: bool,
    mode: Mode,
    scope: Option<Scope>,
    sections: Vec<Section>,
    flat: Vec<(usize, usize)>,
    selected: usize,
    /// Where a Shift+click range starts: the row last picked by key or click, not the
    /// one the pointer happens to be over.
    anchor: Option<usize>,
    user_moved: bool,
    scroll_to_selected: bool,
    last_pointer: Option<Pos2>,
    /// Whether the pointer has been seen since the launcher opened.
    pointer_seen: bool,

    req_id: u64,
    files: Vec<Result<Results, Error>>,
    files_ms: u128,
    pending_since: Option<Instant>,

    keys: Vec<KeyCmd>,
    /// Keys that came in with typing, held a frame so the search box takes the text first.
    keys_next: Vec<KeyCmd>,
    // Snapshot the menu so a note or file reply cannot reorder a live action list.
    menu: Option<Vec<launch::Action>>,
    held: std::collections::HashSet<Key>,
    deferred_enter: Option<u64>,
    action_sel: usize,
    /// The actions menu's first visible row, when it's too tall to show them all.
    action_top: usize,
    /// Wheel movement over the actions menu not yet worth a whole row.
    action_wheel: f32,

    visible: bool,
    boot_frames: u8,
    hiding: u8,
    shown_at: Instant,
    /// When the launcher was last hidden; None until it has been. (Not "an hour before
    /// start": an Instant can't go back past boot, and that subtraction panicked for the
    /// first hour after a restart, so the app never came up at login.)
    hidden_at: Option<Instant>,
    had_focus: bool,
    focus_input: bool,
    select_all: bool,

    toast: Option<(String, Instant, bool)>,
    armed: Option<(String, Instant)>,
    warning: Option<String>,
    health: Option<everything::Health>,
    /// Everything isn't running because it isn't on this PC at all.
    everything_missing: bool,
    health_at: Option<Instant>,
    apps_at: Option<Instant>,
    projects_at: Option<Instant>,
    cfg_mtime: Option<SystemTime>,

    previews: preview::Loader,
    checking_home: bool,
    /// Preview cards for repos and noted folders, by path; the thread that builds them;
    /// and which folders have a project note.
    cards: HashMap<String, CardSlot>,
    card_builder: Sender<projectcard::Job>,
    notes: projectcard::Notes,
    reload_pending: bool,
    /// Test hook: SLOTHSEARCH_SHOW="query" opens the launcher on start with that search.
    demo: Option<String>,
    web: WebPreview,
    /// What the preview pane asked the web preview to show this frame, and where.
    web_target: Option<(Source, Rect)>,
    /// Where the web preview is on screen (for focus handling).
    web_rect: Option<Rect>,
    /// A typed URL waits for a pause in typing before it loads.
    web_wait: Option<(Source, Instant)>,
    panel_settled: bool,
    /// The sloth: a small head for the footer, the full mascot for empty results.
    sloth_head: TextureHandle,
    sloth_mascot: TextureHandle,
    /// Start this screen tool once the launcher is off the screen.
    overlay_start: Option<Overlay>,
    /// While a screen tool runs: where to come back to.
    away: Option<Restore>,
    /// Applied on the next show (a screen tool's way back).
    restore: Option<Restore>,
    /// The session shelf holds paths across searches and launcher openings,
    /// kept across searches so you can gather files from all over, then drag, copy or
    /// recycle them together.
    marked: Vec<String>,
    /// A drag-out just ended inside Windows' own loop, which swallowed the button release.
    release_pointer: bool,
}

impl SlothSearch {
    pub fn new(cc: &eframe::CreationContext<'_>) -> SlothSearch {
        let ctx = cc.egui_ctx.clone();
        let _ = CTX.set(ctx.clone());
        theme::install_fonts(&ctx);
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        };
        prepare_window(hwnd);

        let (cfg, cfg_err) = config::load();

        let (tx, rx) = channel::<Msg>();
        let everything = {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            everything::spawn(move |reply| {
                let _ = tx.send(match reply {
                    everything::Reply::Search(r) => Msg::Files(r),
                    everything::Reply::Health(age) => Msg::Health(age),
                    everything::Reply::Projects(p) => Msg::Projects(p),
                });
                ctx.request_repaint();
            })
        };
        {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            shell::spawn(hwnd, cfg.hotkey.clone(), cfg.switcher_hotkey.clone(), cfg.tools.clipboard_hotkey.clone(), cfg.explorer_scope, move |e| {
                let _ = tx.send(Msg::Shell(e));
                ctx.request_repaint();
            });
        }

        let mut app = Self::init(ctx.clone(), hwnd, (cfg, cfg_err), (tx, rx), everything);
        app.refresh_sources(&ctx, true);
        app
    }

    // The state machine can run without global hotkeys, a tray icon or live file searches.
    fn init(
        ctx: egui::Context,
        hwnd: isize,
        (cfg, cfg_err): (config::Config, Option<String>),
        (tx, rx): (Sender<Msg>, Receiver<Msg>),
        everything: Sender<everything::Job>,
    ) -> Self {
        let pal = theme::palette(theme::wants_dark(&cfg.theme));
        style(&ctx, &pal);
        let icons = {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            icons::Loader::spawn(move |key, size, img| {
                let _ = tx.send(Msg::Icon(key, size, img));
                ctx.request_repaint();
            })
        };
        let (card_builder, notes) = {
            let (tx, ctx) = (tx.clone(), ctx.clone());
            projectcard::spawn(move |card| {
                let _ = tx.send(Msg::Card(card));
                ctx.request_repaint();
            })
        };
        let extra = tools::Extras::new(ctx.clone(), tx.clone(), &cfg.tools);
        SlothSearch {
            extra,
            hwnd,
            tx,
            rx,
            engine: Engine::new(cfg, History::load()),
            everything,
            icons,
            textures: HashMap::new(),
            pal,
            query: String::new(),
            built: None,
            filter: None,
            filter_menu: false,
            filter_sel: 0,
            filter_button: Rect::NOTHING,
            renaming: None,
            cursor_end: false,
            mode: Mode::All,
            scope: None,
            sections: Vec::new(),
            flat: Vec::new(),
            selected: 0,
            anchor: None,
            user_moved: false,
            scroll_to_selected: false,
            last_pointer: None,
            pointer_seen: false,
            req_id: 0,
            files: Vec::new(),
            files_ms: 0,
            pending_since: None,
            keys: Vec::new(),
            keys_next: Vec::new(),
            menu: None,
            held: Default::default(),
            deferred_enter: None,
            action_sel: 0,
            action_top: 0,
            action_wheel: 0.0,
            visible: false,
            boot_frames: 0,
            hiding: 0,
            shown_at: Instant::now(),
            hidden_at: None,
            had_focus: false,
            focus_input: false,
            select_all: false,
            toast: None,
            armed: None,
            warning: cfg_err,
            health: None,
            everything_missing: false,
            health_at: None,
            apps_at: None,
            projects_at: None,
            cfg_mtime: config::modified(),
            previews: preview::Loader::new(ctx.clone()),
            checking_home: false,
            cards: HashMap::new(),
            card_builder,
            notes,
            reload_pending: false,
            demo: std::env::var("SLOTHSEARCH_SHOW").ok(),
            web: WebPreview::new(hwnd),
            web_target: None,
            web_rect: None,
            web_wait: None,
            panel_settled: false,
            sloth_head: brand_texture(&ctx, "sloth-head", include_bytes!("../assets/sloth-head-64.rgba"), 64),
            sloth_mascot: brand_texture(&ctx, "sloth-mascot", include_bytes!("../assets/sloth-mascot-256.rgba"), 256),
            overlay_start: None,
            away: None,
            restore: None,
            marked: Vec::new(),
            release_pointer: false,
        }
    }

    // -----------------------------------------------------------------------------------
    // Background data

    fn refresh_sources(&mut self, ctx: &egui::Context, force: bool) {
        let stale = |t: Option<Instant>| force || t.is_none_or(|t| t.elapsed() > Duration::from_secs(600));
        if stale(self.apps_at) {
            self.apps_at = Some(Instant::now());
            let (tx, ctx) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let _ = tx.send(Msg::Apps(apps::enumerate()));
                ctx.request_repaint();
            });
        }
        if stale(self.projects_at) {
            self.projects_at = Some(Instant::now());
            let _ = self.everything.send(everything::Job::Projects);
        }
        // Which folders have notes, so they're known before one is selected.
        let _ = self.card_builder.send(projectcard::Job::Index { notes: self.engine.cfg.notes.clone(), force });
    }

    fn check_home(&mut self, ctx: &egui::Context) {
        if self.checking_home {
            return;
        }
        let paths: std::collections::HashSet<_> = self
            .engine
            .favorites
            .items
            .iter()
            .map(|f| &f.target)
            .chain(self.engine.history.recent(40).into_iter().map(|e| &e.target))
            .filter_map(|t| match t {
                Target::Path { path, .. } | Target::Project { path } => Some(path.clone()),
                _ => None,
            })
            .collect();
        self.checking_home = true;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let missing = paths.into_iter().filter(|p| matches!(std::path::Path::new(p).try_exists(), Ok(false))).collect();
            let _ = tx.send(Msg::MissingPaths(missing));
            ctx.request_repaint();
        });
    }

    fn check_health(&mut self) {
        if self.health_at.is_some_and(|t| t.elapsed() < Duration::from_secs(45)) {
            return;
        }
        self.health_at = Some(Instant::now());
        let _ = self.everything.send(everything::Job::Health);
    }

    fn reload_config_if_changed(&mut self) {
        let m = config::modified();
        if m == self.cfg_mtime {
            return;
        }
        self.cfg_mtime = m;
        let (cfg, err) = match config::read(&config::path()) {
            Ok(loaded) => loaded,
            // Locked mid-save or not UTF-8: keep the settings in use, and look again next time.
            Err(e) => {
                self.warning = Some(e);
                self.cfg_mtime = None;
                return;
            }
        };
        shell::update_settings(&cfg.hotkey, &cfg.switcher_hotkey, &cfg.tools.clipboard_hotkey, cfg.explorer_scope);
        let pal = theme::palette(theme::wants_dark(&cfg.theme));
        if pal.dark != self.pal.dark {
            // The page in the preview was drawn for the other theme.
            self.web.invalidate();
        }
        self.pal = pal;
        if cfg.notes != self.engine.cfg.notes {
            self.cards.clear();
        }
        self.extra.reconfigure(&cfg.tools);
        self.engine.cfg = cfg;
        self.warning = err;
        self.built = None;
    }

    /// Whether a row gets a card instead of the usual preview: every repo, and folders
    /// with a project note. Some(true) when it's a repo (git has something to say).
    fn card_kind(&self, item: &Item) -> Option<bool> {
        match &item.target {
            Target::Project { .. } => Some(true),
            Target::Path { path, folder: true } if self.notes.has(path) => Some(false),
            _ => None,
        }
    }

    /// The card for a folder, if one's been built. Asks for a fresh one when it's missing
    /// or more than ten seconds old, so git's numbers keep up while you look.
    fn card(&mut self, folder: &str, git: bool) -> Option<Arc<projectcard::Card>> {
        let slot = self.cards.entry(folder.to_string()).or_default();
        let stale = slot.built.is_none_or(|b| b.elapsed() > Duration::from_secs(10));
        let asking = slot.asked.is_some_and(|a| a.elapsed() < Duration::from_secs(3));
        if stale && !asking {
            slot.asked = Some(Instant::now());
            let notes = self.engine.cfg.notes.clone();
            let _ = self.card_builder.send(projectcard::Job::Card { folder: folder.to_string(), git, notes });
        }
        slot.card.clone()
    }

    /// The project note for a repo or folder row, once its card has found one.
    fn note_for(&self, item: &Item) -> Option<String> {
        let path = row_path(item)?;
        self.cards.get(path)?.card.as_ref()?.note.clone()
    }

    fn handle(&mut self, msg: Msg, ctx: &egui::Context) {
        match msg {
            Msg::StorageWarning(e) => self.warning = Some(e),
            Msg::Content(id, section) => {
                if self.req_id == id && self.visible && self.content_query().is_some() {
                    self.extra.content = Some(section);
                    self.pending_since = None;
                    self.rebuild();
                }
            }
            Msg::Clipboard(id, data) => self.receive_clip(id, data),
            Msg::Utility(result, cleared) => {
                self.extra.busy = false;
                if result.is_ok()
                    && let Some(paths) = cleared
                {
                    self.marked.retain(|p| !paths.contains(p));
                    self.rebuild();
                }
                if !self.visible {
                    self.extra.notice = Some(result);
                } else {
                    self.utility_result(result);
                }
            }
            Msg::Shell(ShellEvent::ClipboardChanged) => {
                if self.engine.cfg.tools.clipboard_history
                    || (self.visible && (self.mode == Mode::Clipboard || self.engine.cfg.tools.clipboard_actions))
                {
                    self.request_clip();
                }
            }
            Msg::Shell(ShellEvent::Show { prev, scope, wins, mode }) => {
                if prev != 0 {
                    self.extra.origin = crate::desktop::Origin::capture(prev);
                }
                self.extra.after_hide = None;
                self.reload_config_if_changed();
                self.extra.clips.prune(&self.engine.cfg.tools);
                if mode == Mode::Clipboard || self.engine.cfg.tools.clipboard_actions || self.engine.cfg.tools.clipboard_history {
                    self.request_clip();
                }
                self.held.clear();
                self.previews.clear();
                self.deferred_enter = None;
                if self.engine.favorites.storage.error.is_some() {
                    self.engine.favorites = crate::favorites::Favorites::load();
                }
                if self.engine.history.storage.error.is_some() {
                    self.engine.history = History::load();
                }
                let dark = theme::wants_dark(&self.engine.cfg.theme);
                if dark != self.pal.dark {
                    self.pal = theme::palette(dark);
                    self.web.invalidate();
                }
                style(ctx, &self.pal);
                self.engine.wins = wins;
                self.check_home(ctx);
                let long_gone = self.hidden_at.is_none_or(|t| t.elapsed() > Duration::from_secs(90));
                let fresh = long_gone || scope != self.scope || mode != self.mode;
                // If reopened during the 2-frame hide before an overlay spawned, cancel that pending launch.
                if self.overlay_start.take().is_some() {
                    self.away = None;
                }
                if fresh || scope.is_some() || matches!(mode, Mode::Clipboard | Mode::Shelf) {
                    self.query.clear();
                    self.filter = None;
                } else {
                    self.select_all = true;
                }
                self.renaming = None;
                self.filter_menu = false;
                self.scope = scope;
                self.mode = mode;
                self.visible = true;
                self.hiding = 0;
                self.shown_at = Instant::now();
                self.pointer_seen = false;
                self.had_focus = false;
                self.focus_input = true;
                self.menu = None;
                self.armed = None;
                self.toast = None;
                if let Some(result) = self.extra.notice.take() {
                    self.utility_result(result);
                }
                self.user_moved = false;
                self.selected = 0;
                self.built = None;
                self.refresh_sources(ctx, false);
                self.check_health();
                if let Some(q) = self.demo.take() {
                    self.query = if q == "-" { String::new() } else { q };
                }
                if let Some(r) = self.restore.take() {
                    self.query = r.query;
                    self.filter = r.filter;
                    self.scope = r.scope;
                    self.mode = r.mode;
                    self.cursor_end = true;
                    self.select_all = false;
                    self.toast = r.toast.map(|(t, err)| (t, Instant::now(), err));
                }
            }
            Msg::Shell(ShellEvent::Hide) => self.begin_hide(),
            Msg::Shell(ShellEvent::Tray(TrayCmd::Settings)) => open_settings(),
            Msg::Shell(ShellEvent::Tray(TrayCmd::ToggleStartup)) => {
                launch::set_startup(!launch::startup_enabled());
            }
            Msg::Shell(ShellEvent::HotkeyConflict(keys)) => {
                self.warning = Some(format!("Couldn't register {}. Change it in settings.", keys.join(", ")));
            }
            Msg::MissingPaths(missing) => {
                self.checking_home = false;
                if self.engine.missing != missing {
                    self.engine.missing = missing;
                    if self.visible && self.query.is_empty() && self.filter.is_none() && self.scope.is_none() && self.mode == Mode::All {
                        self.rebuild();
                    }
                }
            }
            Msg::Apps(v) => {
                if !v.is_empty() {
                    self.engine.set_apps(v);
                    if self.visible {
                        self.rebuild();
                    }
                }
            }
            Msg::Projects(v) => {
                if !v.is_empty() {
                    if self.engine.projects.is_empty()
                        && self.content_query().is_some()
                        && self.scope.is_none()
                        && self.engine.cfg.tools.content_roots.is_empty()
                    {
                        self.built = None;
                    }
                    self.engine.projects = v;
                    if self.visible {
                        self.rebuild();
                    }
                }
            }
            Msg::Files(r) => {
                if r.id == self.req_id {
                    if r.results.iter().any(|x| matches!(x, Err(Error::NotRunning))) {
                        self.everything_missing = !launch::everything_installed();
                        self.health = Some(Health::NotRunning);
                    } else if r.results.iter().any(Result::is_ok) && matches!(self.health, Some(Health::NotRunning | Health::Indexing)) {
                        self.health = None;
                        self.health_at = None;
                        self.check_health();
                    }
                    self.files = r.results;
                    self.files_ms = r.elapsed.as_millis();
                    self.pending_since = None;
                    self.rebuild();
                    if self.visible && self.engine.cfg.tools.diagnostics_days > 0 && self.files.iter().all(Result::is_ok) {
                        self.extra.pending_sample = Some(Instant::now() + Duration::from_millis(650));
                    }
                }
            }
            Msg::Icon(key, size, img) => {
                let state = match img {
                    Some(img) => {
                        let color = egui::ColorImage::from_rgba_premultiplied(img.size, &img.rgba);
                        let name = format!("{key:?}@{size}");
                        IconState::Ready(ctx.load_texture(name, color, egui::TextureOptions::LINEAR))
                    }
                    None => IconState::Failed,
                };
                let now = ctx.cumulative_frame_nr();
                self.textures.insert((key, size), (state, now));
            }
            Msg::Health(h) => {
                self.everything_missing = h == everything::Health::NotRunning && !launch::everything_installed();
                self.health = Some(h);
            }
            Msg::Picked(color) => {
                let mut r = self.away.take().unwrap_or_default();
                if let Some(c) = color {
                    // Back with the color as the search, so its other notations are a keypress away.
                    let hex = crate::colorpick::hex(c);
                    let toast = if launch::copy_text(&hex) { (format!("Copied {hex}"), false) } else { ("Clipboard is busy".into(), true) };
                    r = Restore { query: hex, toast: Some(toast), ..Default::default() };
                }
                self.restore = Some(r);
            }
            Msg::Snipped(outcome) => match outcome {
                // The editor owns this snip until the user exports or closes it.
                Some(Ok(Snipped::Image)) => self.away = None,
                // A recording: back with the new file as the search, ready to open or drag.
                Some(Ok(Snipped::Video { path, copied })) => {
                    self.away = None;
                    let name = crate::util::file_name(&path).to_string();
                    let status = if copied { "Recording saved and copied" } else { "Recording saved. Clipboard was busy" };
                    self.restore = Some(Restore { query: name, toast: Some((status.into(), !copied)), ..Default::default() });
                }
                Some(Err(e)) => self.restore = self.away.take().map(|r| Restore { toast: Some((e, true)), ..r }),
                None => self.restore = self.away.take(),
            },
            Msg::Recycled(paths, result) => {
                self.toast = Some(match result {
                    Ok(true) => {
                        let gone: Vec<String> = paths.iter().map(|p| p.to_lowercase()).collect();
                        self.engine.missing.extend(paths.iter().cloned());
                        self.marked.retain(|p| !gone.contains(&p.to_lowercase()));
                        for r in self.files.iter_mut().flatten() {
                            r.hits.retain(|h| !gone.contains(&h.path().to_lowercase()));
                        }
                        let keys = paths.iter().filter_map(|p| crate::model::target_key(&Target::Path { path: p.clone(), folder: false }));
                        // Save errors remain visible in the footer until a successful write.
                        let _ = self.engine.history.forget(keys);
                        // Ask Everything again; its index already has the change.
                        self.built = None;
                        self.rebuild();
                        (format!("Moved {} to the Recycle Bin", count_or_name(&paths)), Instant::now(), false)
                    }
                    Ok(false) => ("Nothing was deleted".into(), Instant::now(), false),
                    Err(e) => (e, Instant::now(), true),
                });
            }
            Msg::Card(card) => {
                let slot = self.cards.entry(card.folder.clone()).or_default();
                slot.built = Some(Instant::now());
                // The same content keeps the same Arc, so the preview doesn't reload.
                if slot.card.as_deref() != Some(&card) {
                    slot.card = Some(Arc::new(card));
                }
            }
        }
    }

    fn start_pick(&mut self) {
        self.start_overlay(Overlay::ColorPicker);
    }

    fn start_snip(&mut self) {
        self.start_overlay(Overlay::Snip);
    }

    /// Steps the launcher aside for a screen tool, remembering what it showed.
    fn start_overlay(&mut self, which: Overlay) {
        if self.away.is_some() {
            let why = if crate::record::active() { "Stop the recording first" } else { "Another screen tool is open" };
            self.toast = Some((why.into(), Instant::now(), true));
            return;
        }
        self.away = Some(Restore { query: self.query.clone(), filter: self.filter.clone(), scope: self.scope.clone(), mode: self.mode, toast: None });
        self.overlay_start = Some(which);
        self.begin_hide();
    }

    /// Runs a screen tool on its own thread once the launcher is hidden. The launcher
    /// comes back after a color pick or a cancel (the result message arrives before the
    /// show, so it can set the search), but not after a finished snip.
    fn spawn_overlay(&self, which: Overlay) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            // Give DWM a moment to take the launcher off the screen before the capture.
            std::thread::sleep(Duration::from_millis(120));
            let come_back = match which {
                Overlay::ColorPicker => {
                    let _ = tx.send(Msg::Picked(crate::colorpick::pick()));
                    true
                }
                Overlay::Snip => {
                    // A picture's preview keeps this thread until it closes; the launcher
                    // hears as soon as the overlay is gone, so it's free for the next tool.
                    let mut back = true;
                    crate::snip::snip(|outcome| {
                        back = !matches!(outcome, Some(Ok(Snipped::Image)));
                        let _ = tx.send(Msg::Snipped(outcome));
                    });
                    back
                }
            };
            if come_back {
                shell::post_show();
            }
        });
    }

    // -----------------------------------------------------------------------------------
    // Searching

    /// Re-runs the search when the text, scope or mode changed since the last build.
    /// A finished `type:x ` token (followed by a space) becomes the filter chip.
    fn chipify(&mut self) {
        if matches!(self.mode, Mode::Clipboard | Mode::Shelf)
            || self.query.starts_with('/')
            || self.renaming.is_some()
            || !self.query.contains(char::is_whitespace)
        {
            return;
        }
        let mut kept = Vec::new();
        let mut found = None;
        let words: Vec<&str> = self.query.split(' ').collect();
        for (i, w) in words.iter().enumerate() {
            let is_last = i + 1 == words.len();
            let token = w.get(..5).filter(|p| p.eq_ignore_ascii_case("type:")).map(|_| &w[5..]);
            match token.and_then(filters::lookup) {
                Some(f) if !is_last => found = Some(f),
                _ => kept.push(*w),
            }
        }
        if let Some(f) = found {
            self.filter = Some(f);
            self.query = kept.join(" ").trim_start().to_string();
            self.cursor_end = true;
        }
    }

    /// The filter in effect: one still being typed (`type:pdf` before the space) wins
    /// over the chip. Returns it with the rest of the search.
    fn effective(&self) -> (Option<Filter>, String) {
        if matches!(self.mode, Mode::Clipboard | Mode::Shelf) || self.query.starts_with('/') {
            return (None, self.query.clone());
        }
        let (inline, rest) = filters::parse(&self.query);
        // Half-typed ("type:p" on the way to "type:pdf") isn't a filter yet.
        let inline = inline.filter(|_| filters::suggestions(&self.query).is_empty());
        (inline.or_else(|| self.filter.clone()), rest)
    }

    fn sync_query(&mut self) {
        self.chipify();
        if self.mode == Mode::Windows && self.effective().0.is_some() {
            self.mode = Mode::All;
        }
        let now = (self.query.clone(), self.scope.clone(), self.mode, self.filter.as_ref().map(|f| f.key.clone()));
        if self.built.as_ref() == Some(&now) {
            return;
        }
        let text_changed = self.built.as_ref().is_none_or(|b| b.0 != now.0);
        let context_changed =
            self.built.as_ref().is_none_or(|b| b.1 != now.1 || b.2 != now.2 || b.3 != now.3 || filters::parse(&b.0).0 != filters::parse(&now.0).0);
        self.built = Some(now);
        if text_changed || context_changed {
            self.user_moved = false;
            self.menu = None;
            self.armed = None;
        }
        self.deferred_enter = None;
        self.req_id += 1;
        self.extra.pending_sample = None;
        let (filter, rest) = self.effective();
        self.extra.generation.store(self.req_id, std::sync::atomic::Ordering::Relaxed);
        self.extra.content = None;
        self.files_ms = 0;
        if let Some(q) = self.content_query() {
            self.start_content(q);
            self.rebuild();
            return;
        }
        let searches = match self.mode {
            _ if self.renaming.is_some() => Vec::new(),
            Mode::Windows | Mode::Clipboard | Mode::Shelf => Vec::new(),
            Mode::All => self.engine.searches(&rest, self.scope.as_ref(), filter.as_ref()),
        };
        // A different folder/type needs a fresh result set (including its total).
        // Ordinary typing can retain matching names until the next reply arrives.
        if context_changed {
            self.files.clear();
        }
        self.files.retain(Result::is_ok);
        let apostrophe_free = !crate::search::is_everything_syntax(&rest);
        let strip_ap = |s: &str| s.replace(['\'', '\u{2019}'], "");
        let terms: Vec<String> = rest.to_lowercase().split_whitespace().map(|t| if apostrophe_free { strip_ap(t) } else { t.to_string() }).collect();
        for r in self.files.iter_mut().flatten() {
            r.total = 0;
            r.hits.retain(|h| {
                let n = h.name.to_lowercase();
                let n = if apostrophe_free { strip_ap(&n) } else { n };
                terms.iter().all(|t| n.contains(t.as_str()))
            });
        }
        if searches.is_empty() {
            self.files.clear();
            self.pending_since = None;
        } else {
            self.pending_since = Some(Instant::now());
            if self.everything.send(everything::Job::Search(everything::Request { id: self.req_id, searches })).is_err() {
                self.pending_since = None;
                self.files = vec![Err(Error::NoReply)];
            }
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let keep = if self.user_moved || self.menu.is_some() { self.selected_item().map(|item| item.target.clone()) } else { None };
        let (filter, rest) = self.effective();
        self.sections = match (&self.renaming, self.mode) {
            // Renaming: one row that previews the new name.
            (Some(item), _) => {
                let mut row = item.clone();
                if !self.query.trim().is_empty() {
                    row.title = self.query.trim().to_string();
                }
                vec![Section { title: "Rename favorite \u{00B7} Enter saves, Esc cancels".into(), items: vec![row] }]
            }
            (None, Mode::Clipboard) => self.extra.clips.sections(&self.query, true, &self.engine.cfg.tools),
            (None, Mode::Shelf) => crate::shelf::sections(&self.marked, &self.query),
            (None, Mode::All) if self.content_query().is_some() => self.extra.content.clone().into_iter().collect(),
            (None, Mode::Windows) => self.engine.window_sections(&rest),
            (None, Mode::All) => {
                match self.engine.filter_suggestions(&self.query) {
                    // Mid-way through typing a filter: just the filters it could be.
                    Some(s) if rest.trim().is_empty() => vec![s],
                    Some(s) => {
                        let mut v = self.engine.sections(&rest, self.scope.as_ref(), filter.as_ref(), &self.files);
                        v.insert(0, s);
                        v
                    }
                    None => self.engine.sections(&rest, self.scope.as_ref(), filter.as_ref(), &self.files),
                }
            }
        };
        if self.is_home() && self.renaming.is_none() {
            self.sections.extend(self.extra.clips.sections("", false, &self.engine.cfg.tools));
        }
        self.flat = self.sections.iter().enumerate().flat_map(|(si, s)| (0..s.items.len()).map(move |ii| (si, ii))).collect();
        let kept = keep.and_then(|k| self.flat.iter().position(|&(s, i)| self.sections[s].items[i].target == k));
        self.selected = kept.unwrap_or(0);
        if kept.is_none() {
            self.user_moved = false;
        }
        if self.menu.is_some() && kept.is_none() {
            self.menu = None;
            self.keys.clear();
            self.keys_next.clear();
            self.toast = Some(("That result is no longer available".into(), Instant::now(), true));
        }
        if self.menu.is_none() {
            self.action_sel = 0;
            self.action_top = 0;
        }
        self.anchor = None;
    }

    /// Keeps icon memory bounded: past a cap, the ones drawn longest ago go (never one
    /// drawn this frame). Big thumbnails are a quarter megabyte each, so far fewer stay.
    fn trim_textures(&mut self, now: u64) {
        for (big, cap) in [(false, 1500usize), (true, 96)] {
            let mut ages: Vec<u64> = self.textures.iter().filter(|((_, px), _)| (*px > 48) == big).map(|(_, (_, used))| *used).collect();
            if ages.len() <= cap {
                continue;
            }
            let extra = ages.len() - cap * 3 / 4;
            let cutoff = *ages.select_nth_unstable(extra - 1).1;
            self.textures.retain(|(_, px), (_, used)| (*px > 48) != big || *used > cutoff || *used >= now);
        }
    }

    fn selected_item(&self) -> Option<&Item> {
        self.flat.get(self.selected).map(|&(s, i)| &self.sections[s].items[i])
    }

    // -----------------------------------------------------------------------------------
    // Acting

    fn begin_hide(&mut self) {
        if self.visible && self.hiding == 0 {
            self.hiding = 2;
            self.extra.pending_sample = None;
            self.extra.generation.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            self.web_wait = None;
            self.previews.clear();
            self.deferred_enter = None;
            self.menu = None;
            self.web.hide();
            self.web_rect = None;
        }
    }

    /// Shows or hides the web preview to match what the preview pane drew this frame.
    fn apply_web(&mut self, ctx: &egui::Context) {
        let target = self.web_target.take().filter(|_| self.visible && self.hiding == 0 && self.menu.is_none() && !self.filter_menu);
        let Some((src, rect)) = target else {
            self.web_wait = None;
            self.web.hide();
            self.web_rect = None;
            return;
        };
        if matches!(src, Source::Url(_)) {
            match &self.web_wait {
                Some((s, t)) if *s == src && t.elapsed() >= Duration::from_millis(450) => {}
                Some((s, _)) if *s == src => {
                    ctx.request_repaint_after(Duration::from_millis(60));
                    return;
                }
                _ => {
                    self.web_wait = Some((src, Instant::now()));
                    self.web.hide();
                    ctx.request_repaint_after(Duration::from_millis(60));
                    return;
                }
            }
        } else {
            self.web_wait = None;
        }
        let ppp = ctx.pixels_per_point();
        let px = [
            (rect.left() * ppp).round() as i32,
            (rect.top() * ppp).round() as i32,
            (rect.width() * ppp).round() as i32,
            (rect.height() * ppp).round() as i32,
        ];
        self.web.show(&src, px, self.pal.dark);
        self.web_rect = Some(rect);
    }

    fn show_error(&mut self, message: String) {
        self.toast = Some((message, Instant::now(), true));
    }

    fn run(&mut self, act: Act, flat_index: usize) {
        self.deferred_enter = None;
        let Some(&(s, i)) = self.flat.get(flat_index) else { return };
        let item = self.sections[s].items[i].clone();

        if self.run_tool(act, &item) {
            return;
        }
        if act == Act::Open && self.extra.origin.is_dialog() && matches!(item.target, Target::Path { .. } | Target::Project { .. }) {
            self.fill_dialog(&item);
            return;
        }
        // Favorites live here, not in launch.rs.
        match act {
            Act::Favorite => {
                let on = match self.engine.favorites.toggle(&item) {
                    Ok(on) => on,
                    Err(e) => return self.show_error(e),
                };
                let msg = if on { "Added to Favorites" } else { "Removed from Favorites" };
                self.toast = Some((msg.into(), Instant::now(), false));
                self.built = None;
                return;
            }
            Act::MoveUp | Act::MoveDown => {
                if let Err(e) = self.engine.favorites.move_by(&item, if act == Act::MoveUp { -1 } else { 1 }) {
                    return self.show_error(e);
                }
                self.user_moved = true;
                self.rebuild();
                self.scroll_to_selected = true;
                return;
            }
            Act::Rename => {
                self.query = item.title.clone();
                self.renaming = Some(item);
                self.select_all = true;
                self.focus_input = true;
                self.built = None;
                return;
            }
            Act::Recycle => {
                let paths = self.chosen(&item);
                self.recycle(paths);
                return;
            }
            Act::OpenNote => {
                match self.note_for(&item) {
                    Some(note) if projectcard::open_note(&note) => self.begin_hide(),
                    Some(_) => self.toast = Some(("Couldn't open the note".into(), Instant::now(), true)),
                    None => self.toast = Some(("No project note for this repo".into(), Instant::now(), true)),
                }
                return;
            }
            // With several rows picked, copying takes all of them.
            Act::CopyFile | Act::CopyPath if !self.marked.is_empty() && row_path(&item).is_some() => {
                let paths = self.chosen(&item);
                let ok = if act == Act::CopyFile {
                    launch::copy_files(&paths.iter().map(String::as_str).collect::<Vec<_>>())
                } else {
                    launch::copy_text(&paths.join("\r\n"))
                };
                let what = if act == Act::CopyFile { "items" } else { "paths" };
                self.toast = Some(if ok {
                    (format!("Copied {} {what} — paste them anywhere", paths.len()), Instant::now(), false)
                } else {
                    ("Clipboard is busy".into(), Instant::now(), true)
                });
                return;
            }
            _ => {}
        }

        // Restart / shut down / sign out need a second Enter.
        if act == Act::Open
            && let Target::Command { id } = &item.target
            && let Some(c) = commands::find(id)
            && c.confirm
            && !self.armed.as_ref().is_some_and(|(a, t)| a == id && t.elapsed() < Duration::from_secs(4))
        {
            self.armed = Some((id.clone(), Instant::now()));
            return;
        }
        self.armed = None;

        let env = launch::Env { scope: self.scope.as_ref(), web_search: &self.engine.cfg.web_search };
        let outcome = launch::run(act, &item, &env);
        if !matches!(outcome, Outcome::Error(_) | Outcome::Forget | Outcome::SetQuery(_)) && item.key().is_some() {
            self.sample(Some(flat_index + 1), false);
        }
        // "Show all N matches in Everything" is a search, not a place to come back to.
        let passing = matches!(&item.target, Target::Url { url } if url.starts_with("everything:"));
        if !matches!(outcome, Outcome::Error(_) | Outcome::Forget)
            && act != Act::CloseWindow
            && !passing
            && !matches!(outcome, Outcome::App(AppCmd::ClearHistory))
        {
            // Opening a result still succeeds when saving history fails.
            let _ = self.engine.history.record(&item, &self.query);
        }
        match outcome {
            Outcome::Hide => self.begin_hide(),
            Outcome::Toast(t) => self.toast = Some((t, Instant::now(), false)),
            Outcome::Error(e) => self.toast = Some((e, Instant::now(), true)),
            Outcome::Forget => {
                if let Err(e) = self.engine.history.forget(item.key()) {
                    return self.show_error(e);
                }
                self.toast = Some(("Removed from recents".into(), Instant::now(), false));
                self.built = None;
            }
            Outcome::App(cmd) => self.app_command(cmd),
            Outcome::SetQuery(q) => {
                self.query = q;
                self.cursor_end = true;
                self.focus_input = true;
            }
        }
        if act == Act::CloseWindow
            && let Target::Window { hwnd, .. } = item.target
        {
            self.engine.wins.retain(|w| w.hwnd != hwnd);
            self.built = None;
        }
    }

    // -----------------------------------------------------------------------------------
    // The multi-selection

    fn is_marked(&self, path: &str) -> bool {
        self.marked.iter().any(|m| m.eq_ignore_ascii_case(path))
    }

    /// The path of the row at this flat index, if it's a file, folder or repo.
    fn path_at(&self, flat_index: usize) -> Option<String> {
        let &(s, i) = self.flat.get(flat_index)?;
        row_path(&self.sections[s].items[i]).map(str::to_string)
    }

    fn mark(&mut self, flat_index: usize) {
        if let Some(p) = self.path_at(flat_index)
            && !self.is_marked(&p)
        {
            self.marked.push(p);
        }
    }

    fn toggle_mark(&mut self, flat_index: usize) {
        if let Some(p) = self.path_at(flat_index) {
            if self.is_marked(&p) {
                self.marked.retain(|m| !m.eq_ignore_ascii_case(&p));
            } else {
                self.marked.push(p);
            }
        }
    }

    /// What copying or recycling from this row acts on: the multi-selection while there
    /// is one (the footer says so), else just the row.
    fn chosen(&self, item: &Item) -> Vec<String> {
        if !self.marked.is_empty() {
            return self.marked.clone();
        }
        row_path(item).map(|p| vec![p.to_string()]).unwrap_or_default()
    }

    /// What dragging this row carries: the selection if the row is in it (as in
    /// Explorer), else just the row.
    fn dragged(&self, item: &Item) -> Vec<String> {
        match row_path(item) {
            Some(p) if self.is_marked(p) => self.marked.clone(),
            Some(p) => vec![p.to_string()],
            None => Vec::new(),
        }
    }

    /// Drags these files out to another app. Windows runs the drag in its own loop.
    fn drag_out(&mut self, paths: Vec<String>) {
        self.release_pointer = true;
        self.menu = None;
        if launch::drag_files(self.hwnd, &paths) {
            self.toast = Some((format!("Dropped {}", count_or_name(&paths)), Instant::now(), false));
        }
        egui_ctx().request_repaint();
    }

    /// First press arms, a second within four seconds moves them to the Recycle Bin.
    fn recycle(&mut self, paths: Vec<String>) {
        if paths.is_empty() {
            self.toast = Some(("Only files and folders go to the Recycle Bin".into(), Instant::now(), true));
            return;
        }
        if let Some(p) = paths.iter().find(|p| launch::too_important(p)) {
            self.toast = Some((format!("Won't recycle {} from here", crate::util::file_name(p)), Instant::now(), true));
            return;
        }
        let key = format!("recycle:{}", paths.join("|"));
        if !self.armed.as_ref().is_some_and(|(a, t)| *a == key && t.elapsed() < Duration::from_secs(4)) {
            self.armed = Some((key, Instant::now()));
            return;
        }
        self.armed = None;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = launch::recycle(&paths);
            let _ = tx.send(Msg::Recycled(paths, result));
            egui_ctx().request_repaint();
        });
    }

    fn app_command(&mut self, cmd: AppCmd) {
        let say = |s: &str| Some((s.to_string(), Instant::now(), false));
        match cmd {
            AppCmd::Settings => {
                open_settings();
                self.begin_hide();
            }
            AppCmd::Reload => {
                self.apps_at = None;
                self.projects_at = None;
                self.cfg_mtime = None;
                self.reload_config_if_changed();
                self.textures.clear();
                self.previews.clear();
                self.cards.clear();
                self.web.invalidate();
                self.toast = say("Reloading apps, projects and settings");
                self.health_at = None;
                self.built = None;
                // refresh_sources needs the egui context; logic() picks this up.
                self.reload_pending = true;
            }
            AppCmd::Quit => shell::quit(),
            AppCmd::ToggleStartup => {
                let on = !launch::startup_enabled();
                launch::set_startup(on);
                self.toast = say(if on { "SlothSearch will start at login" } else { "SlothSearch won't start at login" });
            }
            AppCmd::RestartEverything => {
                if launch::everything_installed() {
                    std::thread::spawn(launch::restart_everything);
                    self.health = None;
                    self.health_at = None;
                    self.toast = say("Restarting Everything — results return in a few seconds");
                } else {
                    self.toast = Some(("Everything isn't installed: winget install voidtools.Everything".into(), Instant::now(), true));
                }
            }
            AppCmd::Clipboard => self.enter_tool(Mode::Clipboard),
            AppCmd::Shelf => self.enter_tool(Mode::Shelf),
            AppCmd::ClearHistory => {
                if let Err(e) = self.engine.history.clear() {
                    return self.show_error(e);
                }
                self.built = None;
                let _ = self.extra.stats.send(crate::diagnostics::Job::Prune(0));
                self.toast = say("History cleared");
            }
            AppCmd::PickColor => self.start_pick(),
            AppCmd::Snip => self.start_snip(),
        }
    }
}

mod preview;
mod tools;
mod view;

static CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();

/// The egui context, for laying out text outside a painter.
fn egui_ctx() -> &'static egui::Context {
    CTX.get().expect("context set at startup")
}

/// A square straight-alpha RGBA image baked in by scripts/make-brand.py.
fn brand_texture(ctx: &egui::Context, name: &str, rgba: &[u8], side: usize) -> TextureHandle {
    let img = egui::ColorImage::from_rgba_unmultiplied([side, side], rgba);
    ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
}

/// The path a row can be dragged, copied, recycled or multi-selected as.
fn row_path(item: &Item) -> Option<&str> {
    match &item.target {
        Target::Path { path, .. } | Target::Project { path } | Target::Tool(crate::model::Tool::Collected(path)) => Some(path),
        _ => None,
    }
}

/// "notes.md" for one path, "3 items" for several.
fn count_or_name(paths: &[String]) -> String {
    match paths {
        [one] => crate::util::file_name(one).to_string(),
        _ => format!("{} items", paths.len()),
    }
}

fn style(ctx: &egui::Context, pal: &Palette) {
    ctx.set_theme(if pal.dark { egui::Theme::Dark } else { egui::Theme::Light });
    let mut v = if pal.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
    v.selection.bg_fill = pal.accent.gamma_multiply(0.45);
    v.selection.stroke = Stroke::new(1.0, pal.text);
    v.text_cursor.stroke = Stroke::new(2.0, pal.accent_text);
    v.window_fill = Color32::TRANSPARENT;
    v.panel_fill = Color32::TRANSPARENT;
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.spacing.scroll = egui::style::ScrollStyle::floating();
        s.interaction.selectable_labels = false;
    });
}

/// No DWM frame, shadow, border or rounding on our transparent window (we draw the panel
/// and its shadow), and keep it out of Alt+Tab.
fn prepare_window(hwnd: isize) {
    use windows::Win32::Graphics::Dwm::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    let h = crate::wins::hwnd(hwnd);
    unsafe {
        // winit's undecorated windows keep a hidden WS_CAPTION, so DWM still draws a
        // frame shadow around the whole window: a soft square floating around the
        // transparent margin. Turning off non-client rendering removes it.
        let policy = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(h, DWMWA_NCRENDERING_POLICY, &policy as *const _ as _, 4);
        let corner = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &corner as *const _ as _, 4);
        let none: u32 = 0xFFFF_FFFE; // DWMWA_COLOR_NONE
        let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &none as *const _ as _, 4);
        let ex = GetWindowLongPtrW(h, GWL_EXSTYLE);
        SetWindowLongPtrW(h, GWL_EXSTYLE, ex | WS_EX_TOOLWINDOW.0 as isize);
    }
}

/// No non-client area at all: winit reserves a 1 px strip at the top of undecorated
/// windows, which Windows paints as a title-bar line floating above the panel.
unsafe extern "system" fn popup_proc(
    h: windows::Win32::Foundation::HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
    _id: usize,
    _data: usize,
) -> windows::Win32::Foundation::LRESULT {
    use windows::Win32::Foundation::{LPARAM, LRESULT};
    use windows::Win32::UI::Shell::DefSubclassProc;
    use windows::Win32::UI::WindowsAndMessaging::{WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCPAINT};
    unsafe {
        match msg {
            // Client area = the whole window.
            WM_NCCALCSIZE if wp.0 != 0 => LRESULT(0),
            WM_NCPAINT => LRESULT(0),
            // lParam -1: allow the activation change without repainting a caption.
            WM_NCACTIVATE => DefSubclassProc(h, msg, wp, LPARAM(-1)),
            _ => DefSubclassProc(h, msg, wp, lp),
        }
    }
}

/// Makes the window a plain popup with no frame. Must run after eframe's first frame:
/// winit rewrites the styles when eframe first shows the window.
fn make_popup(hwnd: isize) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let h = crate::wins::hwnd(hwnd);
    unsafe {
        let _ = windows::Win32::UI::Shell::SetWindowSubclass(h, Some(popup_proc), 1, 0);
        let framed = (WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_MAXIMIZEBOX | WS_THICKFRAME | WS_BORDER).0 as isize;
        let style = GetWindowLongPtrW(h, GWL_STYLE);
        SetWindowLongPtrW(h, GWL_STYLE, (style & !framed) | WS_POPUP.0 as isize);
        let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Opens config.toml: in VS Code when it's installed, else whatever opens .toml, else Notepad.
pub fn open_settings() {
    let path = config::path();
    if !path.exists() {
        let _ = config::load();
    }
    let p = path.to_string_lossy().into_owned();
    if launch::editor(&p) {
        return;
    }
    if !launch::shell(None, &p, None) {
        let _ = std::process::Command::new("notepad.exe").arg(&p).spawn();
    }
}
