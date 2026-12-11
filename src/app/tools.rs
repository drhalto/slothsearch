//! State for the auxiliary modes. Workers never hold a reference to the UI or its selection.
use super::*;
use crate::{
    clipboard::{self, Data, Verb},
    desktop::Origin,
    model::Tool,
    shelf::Operation,
};
use std::sync::atomic::AtomicU64;

pub(super) struct Extras {
    pub origin: Origin,
    pub stats: Sender<crate::diagnostics::Job>,
    pub pending_sample: Option<Instant>,
    pub after_hide: Option<Option<u32>>,
    pub clips: clipboard::Store,
    pub image: Option<(u64, TextureHandle)>,
    pub generation: Arc<AtomicU64>,
    pub content: Option<Section>,
    pub busy: bool,
    pub notice: Option<Result<String, String>>,
    pub ctx: egui::Context,
    reader: Sender<(u64, Vec<String>)>,
    request: u64,
    last_seq: Option<u32>,
}
impl Extras {
    pub fn new(ctx: egui::Context, tx: Sender<Msg>, cfg: &config::Tools) -> Self {
        let (reader, rx) = channel::<(u64, Vec<String>)>();
        let errors = tx.clone();
        let context = ctx.clone();
        let stats = crate::diagnostics::worker(move |e| {
            let _ = errors.send(Msg::StorageWarning(e));
            context.request_repaint();
        });
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let (id, skip) = rx.try_iter().last().unwrap_or(first);
                let data = clipboard::read(&skip);
                if tx.send(Msg::Clipboard(id, data)).is_err() {
                    break;
                }
                repaint.request_repaint();
            }
        });
        let mut state = Self {
            ctx,
            stats,
            pending_sample: None,
            reader,
            origin: Origin::default(),
            after_hide: None,
            clips: Default::default(),
            image: None,
            generation: Default::default(),
            content: None,
            busy: false,
            notice: None,
            request: 0,
            last_seq: None,
        };
        state.reconfigure(cfg);
        state
    }
    pub fn reconfigure(&mut self, cfg: &config::Tools) {
        self.request += 1;
        self.last_seq = None;
        self.clips.prune(cfg);
        self.image = None;
        let _ = self.stats.send(crate::diagnostics::Job::Prune(cfg.diagnostics_days));
    }
}

impl SlothSearch {
    pub(super) fn is_home(&self) -> bool {
        self.mode == Mode::All && self.query.trim().is_empty() && self.filter.is_none() && self.scope.is_none()
    }
    pub(super) fn content_query(&self) -> Option<String> {
        if self.mode != Mode::All || self.renaming.is_some() {
            return None;
        }
        self.query.strip_prefix('/').map(|s| s.trim().to_string())
    }
    pub(super) fn start_content(&mut self, q: String) {
        self.files.clear();
        if q.chars().count() < 2 {
            self.pending_since = None;
            self.extra.content = Some(Section {
                title: "File contents".into(),
                items: vec![crate::content::info("Type at least two characters", "Enter opens a matching line in VS Code")],
            });
            return;
        }
        self.pending_since = Some(Instant::now());
        let roots = if let Some(s) = &self.scope {
            vec![s.path.clone()]
        } else if !self.engine.cfg.tools.content_roots.is_empty() {
            self.engine.cfg.tools.content_roots.clone()
        } else {
            self.engine.projects.iter().map(|p| p.path.clone()).collect()
        };
        let (tx, ctx, id, latest) = (self.tx.clone(), self.extra.ctx.clone(), self.req_id, self.extra.generation.clone());
        std::thread::spawn(move || {
            if let Some(rows) = crate::content::search(roots, q, id, latest) {
                let _ = tx.send(Msg::Content(id, rows));
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn sample(&mut self, rank: Option<usize>, empty: bool) {
        let days = self.engine.cfg.tools.diagnostics_days;
        self.extra.pending_sample = None;
        if !crate::diagnostics::eligible(days, &self.query)
            || self.mode != Mode::All
            || self.renaming.is_some()
            || self.scope.is_some()
            || self.content_query().is_some()
        {
            return;
        }
        let _ = self.extra.stats.send(crate::diagnostics::Job::Record { days, query: self.query.clone(), rank, ms: self.files_ms, empty });
    }
    pub(super) fn settled_search(&mut self, ctx: &egui::Context) {
        let Some(deadline) = self.extra.pending_sample else { return };
        if let Some(wait) = deadline.checked_duration_since(Instant::now()) {
            ctx.request_repaint_after(wait);
            return;
        }
        self.extra.pending_sample = None;
        let empty = self.flat.iter().all(|&(s, i)| self.sections[s].items[i].kind == Kind::Web);
        if empty || self.files_ms >= 250 {
            self.sample(None, empty);
        }
    }
    pub(super) fn enter_tool(&mut self, mode: Mode) {
        self.query.clear();
        self.mode = mode;
        self.scope = None;
        self.filter = None;
        self.filter_menu = false;
        self.menu = None;
        self.focus_input = true;
        self.built = None;
        self.sync_query();
        if mode == Mode::Clipboard {
            self.request_clip();
        }
    }
    pub(super) fn request_clip(&mut self) {
        if cfg!(test) {
            return;
        }
        let seq = clipboard::sequence();
        if self.extra.last_seq == Some(seq) {
            return;
        }
        self.extra.last_seq = Some(seq);
        self.extra.request += 1;
        let _ = self.extra.reader.send((self.extra.request, self.engine.cfg.tools.clipboard_exclude.clone()));
    }
    pub(super) fn expire_clips(&mut self, ctx: &egui::Context) {
        let cfg = &self.engine.cfg.tools;
        if self.extra.clips.expires_in(cfg) == Some(0) {
            self.extra.clips.prune(cfg);
            self.extra.image = None;
            if self.visible && (self.mode == Mode::Clipboard || self.is_home()) {
                self.rebuild();
            }
        }
        if let Some(delay) = self.extra.clips.expires_in(&self.engine.cfg.tools) {
            ctx.request_repaint_after(Duration::from_secs(delay.max(1)));
        }
    }
    pub(super) fn receive_clip(&mut self, id: u64, data: Option<Data>) {
        if id != self.extra.request {
            return;
        }
        self.extra.clips.current = None;
        if !self.engine.cfg.tools.clipboard_history {
            self.extra.clips.clear();
            self.extra.image = None;
        }
        if let Some(data) = data {
            self.extra.clips.add(data, &self.engine.cfg.tools);
            if let Some(delay) = self.extra.clips.expires_in(&self.engine.cfg.tools) {
                self.extra.ctx.request_repaint_after(Duration::from_secs(delay));
            }
        } else {
            self.extra.last_seq = None;
        }
        if self.visible && (self.mode == Mode::Clipboard || self.is_home()) {
            if self.mode == Mode::Clipboard && self.selected_item().is_some_and(|it| matches!(it.target, Target::Tool(Tool::Clip(..)))) {
                self.user_moved = true;
            }
            self.rebuild();
        }
    }
    pub(super) fn after_tools_hide(&mut self) {
        if let Some(paste) = self.extra.after_hide.take() {
            self.extra.origin.activate(paste);
        }
        self.extra.image = None;
        if !self.engine.cfg.tools.clipboard_history {
            self.extra.clips.clear();
            self.extra.last_seq = None;
            self.extra.request += 1;
        }
        if matches!(self.mode, Mode::Clipboard | Mode::Shelf) || self.content_query().is_some() {
            self.sections.clear();
            self.flat.clear();
            self.extra.content = None;
            self.query.clear();
            self.built = None;
        }
    }
    pub(super) fn utility_result(&mut self, result: Result<String, String>) {
        match result {
            Ok(msg) => self.toast = Some((msg, Instant::now(), false)),
            Err(e) => self.show_error(e),
        }
    }
    fn work(&mut self, clear: Option<Vec<String>>, f: impl FnOnce() -> Result<String, String> + Send + 'static) {
        if self.extra.busy {
            return self.show_error("An operation is already running".into());
        }
        self.extra.busy = true;
        let (tx, ctx) = (self.tx.clone(), self.extra.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Utility(f(), clear));
            ctx.request_repaint();
        });
    }
    pub(super) fn fill_dialog(&mut self, item: &Item) {
        if item.target.path().is_some_and(|p| self.extra.origin.fill(p, !matches!(item.target, Target::Path { folder: false, .. }))) {
            self.extra.after_hide = Some(None);
            self.begin_hide();
        } else {
            self.show_error("The original file dialog is unavailable".into());
        }
    }
    pub(super) fn run_tool(&mut self, act: Act, item: &Item) -> bool {
        match act {
            Act::SearchInside => {
                if let Some(p) = row_path(item) {
                    self.enter_tool(Mode::All);
                    self.scope = Some(Scope { path: p.to_owned(), tab: 0, frame: 0 });
                    self.query = "/".into();
                    self.cursor_end = true;
                    self.sync_query();
                }
            }
            Act::Resume => {
                if let Some(p) = row_path(item) {
                    let cfg = self
                        .engine
                        .cfg
                        .tools
                        .workspaces
                        .iter()
                        .find(|(key, _)| key.eq_ignore_ascii_case(p) || key.eq_ignore_ascii_case(crate::util::file_name(p)))
                        .map(|(_, w)| w.clone())
                        .unwrap_or_default();
                    match crate::desktop::resume(
                        p,
                        self.note_for(item).or_else(|| self.notes.find(p).map(|p| p.display().to_string())),
                        &cfg,
                        &self.engine.wins,
                    ) {
                        Ok(()) => self.begin_hide(),
                        Err(e) => self.show_error(e),
                    }
                }
            }
            Act::FillDialog => self.fill_dialog(item),
            Act::Shelf => {
                if let Some(p) = row_path(item)
                    && !self.is_marked(p)
                {
                    self.marked.push(p.into());
                }
                self.enter_tool(Mode::Shelf);
            }
            Act::CopyClip => {
                if let Target::Tool(Tool::Clip(id, _)) = item.target {
                    if self.extra.clips.get(id).is_some_and(|e| e.data.copy()) {
                        self.utility_result(Ok("Copied".into()));
                    } else {
                        self.show_error("Clipboard busy".into());
                    }
                }
            }
            Act::PinClip | Act::DropClip => {
                if let Target::Tool(Tool::Clip(id, _)) = item.target {
                    if act == Act::PinClip {
                        self.extra.clips.pin(id);
                    } else {
                        self.extra.clips.remove(id);
                        self.extra.image = None;
                    }
                    self.rebuild();
                }
            }
            Act::Open => match &item.target {
                Target::Tool(Tool::Clip(id, verb)) => self.clip_action(*id, *verb),
                Target::Tool(Tool::Shelf(op)) => self.shelf_action(*op),
                Target::Tool(Tool::Collected(path)) => {
                    self.marked.retain(|p| p != path);
                    self.rebuild();
                }
                Target::Tool(Tool::Info) => self.enter_tool(Mode::All),
                _ => return false,
            },
            _ => return false,
        }
        true
    }

    fn clip_action(&mut self, id: u64, verb: Verb) {
        if verb == Verb::Clear {
            if self.confirm_tool("clear clipboard history") {
                self.extra.clips.clear();
                self.extra.request += 1;
                self.extra.image = None;
                self.rebuild();
            }
            return;
        }
        let Some(entry) = self.extra.clips.get(id) else { return self.show_error("Clipboard item expired".into()) };
        let data = entry.data.clone();
        match verb {
            Verb::Paste => {
                if !data.copy() {
                    return self.show_error("Clipboard busy".into());
                }
                self.extra.after_hide = Some(Some(clipboard::sequence()));
                self.begin_hide();
            }
            Verb::Open | Verb::Reveal => {
                let value = match &data {
                    Data::Text(t) => t.trim().trim_matches('"'),
                    Data::Files(v) => &v[0],
                    _ => return,
                };
                let ok = if verb == Verb::Open { crate::quick::web(value) && launch::shell(None, value, None) } else { launch::reveal(value) };
                if ok {
                    self.begin_hide();
                } else {
                    self.show_error("Couldn’t open the clipboard item".into());
                }
            }
            Verb::Color => {
                self.enter_tool(Mode::All);
                self.query = data.description().trim().into();
                self.sync_query();
            }
            _ => self.work(None, move || clipboard::transform(data, verb)),
        }
    }
    fn confirm_tool(&mut self, name: &str) -> bool {
        let key = format!("tool:{name}");
        if self.armed.take().is_some_and(|(id, t)| id == key && t.elapsed() < Duration::from_secs(4)) {
            return true;
        }
        self.toast = None;
        self.armed = Some((key, Instant::now()));
        false
    }
    fn shelf_action(&mut self, op: Operation) {
        let paths = self.marked.clone();
        match op {
            Operation::Paths => {
                if launch::copy_text(&paths.join("\r\n")) {
                    self.utility_result(Ok("Paths copied".into()));
                } else {
                    self.show_error("Clipboard busy".into());
                }
            }
            Operation::Clear => {
                self.marked.clear();
                self.enter_tool(Mode::All);
            }
            Operation::Drag => self.utility_result(Ok("Drag a file below to take the collection".into())),
            _ => {
                let prefix = self.query.trim().to_string();
                if op == Operation::Rename && prefix.is_empty() {
                    return self.show_error("Type a name prefix in the search box".into());
                }
                if matches!(op, Operation::Move | Operation::Rename) && !self.confirm_tool(&format!("{} · {} items", op.label(), paths.len())) {
                    return;
                }
                let clear = matches!(op, Operation::Move | Operation::Rename).then(|| paths.clone());
                if self.extra.busy {
                    return self.show_error("Another operation is running".into());
                }
                if op != Operation::Rename {
                    self.begin_hide();
                }
                self.work(clear, move || crate::shelf::run(op, &paths, &prefix));
            }
        }
    }
}
