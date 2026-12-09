//! Live previews in the side panel through WebView2 (Edge's engine, part of Windows 11):
//! HTML, Markdown, SVG and PDF files, plus web addresses you type.
//!
//! Files load in a webview with JavaScript off, so previewing a page can't run it. Typed
//! URLs (including localhost dev servers) get a second webview with scripts on, since
//! you asked for that page. Both are native child windows laid over the preview pane and
//! are dropped after a while hidden, so Edge's helper processes don't linger.

use std::io::Read;
use std::num::NonZeroIsize;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use raw_window_handle::{HandleError, HasWindowHandle, RawWindowHandle, Win32WindowHandle, WindowHandle};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{Rect, WebContext, WebView, WebViewBuilder};

use crate::projectcard::{Card, without_front_matter};
use crate::util::{extension, parent};

/// What to put in the preview.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// An .html/.htm/.svg/.pdf file, shown as is.
    File(String),
    /// A Markdown file, rendered to HTML first.
    Markdown(String),
    /// A web address.
    Url(String),
    /// A repo's card (git, its note, the README). A new Arc means new content.
    Card(Arc<Card>),
}

impl Source {
    pub fn for_path(path: &str) -> Option<Source> {
        match extension(path).as_str() {
            "html" | "htm" | "xhtml" | "svg" | "pdf" => Some(Source::File(path.to_string())),
            "md" | "markdown" | "mdx" => Some(Source::Markdown(path.to_string())),
            _ => None,
        }
    }

    fn scripted(&self) -> bool {
        matches!(self, Source::Url(_))
    }
}

struct Parent(isize);

impl HasWindowHandle for Parent {
    fn window_handle(&self) -> Result<WindowHandle<'_>, HandleError> {
        let h = Win32WindowHandle::new(NonZeroIsize::new(self.0).ok_or(HandleError::Unavailable)?);
        Ok(unsafe { WindowHandle::borrow_raw(RawWindowHandle::Win32(h)) })
    }
}

pub struct WebPreview {
    parent: Parent,
    context: WebContext,
    files: Option<WebView>,
    web: Option<WebView>,
    loaded: Option<Source>,
    visible: bool,
    active_scripted: Option<bool>,
    last_bounds: Option<[i32; 4]>,
    gen: u64,
    hidden_at: Instant,
    /// Where the preview is in the window, for telling a click on a link from a page
    /// that sends itself somewhere.
    pane: Arc<Mutex<[i32; 4]>>,
    /// Set when creating a webview failed (no WebView2 runtime): stop trying.
    pub broken: bool,
}

fn file_url(path: &str) -> String {
    let mut s = String::from("file:///");
    for ch in path.replace('\\', "/").chars() {
        match ch {
            ' ' => s.push_str("%20"),
            '#' => s.push_str("%23"),
            '%' => s.push_str("%25"),
            '?' => s.push_str("%3F"),
            c => s.push(c),
        }
    }
    s
}

/// Whether the mouse pointer is over the rectangle `px` (x, y, w, h) of window `hwnd`.
fn pointer_in(hwnd: isize, px: [i32; 4]) -> bool {
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::ScreenToClient;
    use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut pt = POINT::default();
    unsafe {
        if GetCursorPos(&mut pt).is_err() || !ScreenToClient(crate::wins::hwnd(hwnd), &mut pt).as_bool() {
            return false;
        }
    }
    pt.x >= px[0] && pt.x < px[0] + px[2] && pt.y >= px[1] && pt.y < px[1] + px[3]
}

/// Whether a navigation inside the unscripted file/card WebView is safe to allow in-place
/// (local file / about / data), or an external web link, or a blocked URI scheme.
#[derive(Debug, PartialEq, Eq)]
enum NavAction {
    AllowInPlace,
    OpenExternal,
    Block,
}

fn classify_file_nav(url: &str) -> NavAction {
    let lower = url.to_ascii_lowercase();
    if lower.starts_with("file://") || lower.starts_with("about:") || lower.starts_with("data:") {
        NavAction::AllowInPlace
    } else if lower.starts_with("http://") || lower.starts_with("https://") {
        NavAction::OpenExternal
    } else {
        NavAction::Block
    }
}

fn bounds(px: [i32; 4]) -> Rect {
    Rect {
        position: PhysicalPosition::new(px[0], px[1]).into(),
        size: PhysicalSize::new(px[2].max(1) as u32, px[3].max(1) as u32).into(),
    }
}

impl WebPreview {
    pub fn new(hwnd: isize) -> WebPreview {
        let dir = std::env::var("LOCALAPPDATA").map(|l| std::path::PathBuf::from(l).join("SlothSearch").join("WebView2")).ok();
        WebPreview {
            parent: Parent(hwnd),
            context: WebContext::new(dir),
            files: None,
            web: None,
            loaded: None,
            visible: false,
            active_scripted: None,
            last_bounds: None,
            gen: 0,
            hidden_at: Instant::now(),
            pane: Arc::new(Mutex::new([0; 4])),
            broken: false,
        }
    }

    /// Shows `src` in the physical-pixel rectangle `px` (x, y, w, h) of the window.
    pub fn show(&mut self, src: &Source, px: [i32; 4], dark: bool) {
        if self.broken {
            return;
        }
        let scripted = src.scripted();
        let slot_exists = if scripted { self.web.is_some() } else { self.files.is_some() };
        if !slot_exists {
            let bg = if dark { (30, 30, 34, 255) } else { (251, 251, 253, 255) };
            let mut b = WebViewBuilder::new_with_web_context(&mut self.context)
                .with_bounds(bounds(px))
                .with_background_color(bg)
                .with_visible(false)
                .with_focused(false)
                .with_html("<html><body></body></html>");
            if !scripted {
                // A file or card stays what it is: links to the web open in your browser
                // when you click them, and are refused when the page goes there by itself.
                let (hwnd, pane) = (self.parent.0, self.pane.clone());
                b = b.with_javascript_disabled().with_navigation_handler(move |url| {
                    if !(url.starts_with("http://") || url.starts_with("https://")) {
                        return true;
                b = b.with_javascript_disabled().with_navigation_handler(move |url| match classify_file_nav(&url) {
                    NavAction::AllowInPlace => true,
                    NavAction::OpenExternal => {
                        if pointer_in(hwnd, *pane.lock().unwrap_or_else(|e| e.into_inner())) {
                            crate::launch::shell(None, &url, None);
                        }
                        false
                    }
                    if pointer_in(hwnd, *pane.lock().unwrap_or_else(|e| e.into_inner())) {
                        crate::launch::shell(None, &url, None);
                    }
                    false
                    NavAction::Block => false,
                });
            }
            match b.build_as_child(&self.parent) {
                Ok(v) => {
                    if scripted {
                        self.web = Some(v);
                    } else {
                        self.files = Some(v);
                    }
                }
                Err(_) => {
                    self.broken = true;
                    return;
                }
            }
        }
        let switched = self.active_scripted != Some(scripted);
        let bounds_changed = switched || self.last_bounds != Some(px);
        // Only one of the two is ever on screen.
        let (active, other) = if scripted { (&self.web, &self.files) } else { (&self.files, &self.web) };
        if let Some(o) = other {
        if switched
            && let Some(o) = other
        {
            let _ = o.set_visible(false);
        }
        let Some(view) = active else { return };
        let _ = view.set_bounds(bounds(px));
        *self.pane.lock().unwrap_or_else(|e| e.into_inner()) = px;
        if bounds_changed {
            let _ = view.set_bounds(bounds(px));
            *self.pane.lock().unwrap_or_else(|e| e.into_inner()) = px;
            self.last_bounds = Some(px);
        }
        if self.loaded.as_ref() != Some(src) {
            let slot = self.gen & 1;
            self.gen = self.gen.wrapping_add(1);
            let ok = match src {
                Source::File(p) => view.load_url(&file_url(p)).is_ok(),
                Source::Url(u) => view.load_url(u).is_ok(),
                Source::Markdown(p) => render_markdown(p, dark).is_some_and(|page| view.load_url(&file_url(&page)).is_ok()),
                Source::Card(c) => write_page("card.html", &page(&to_html(&c.markdown), &c.folder, dark))
                Source::Markdown(p) => render_markdown(p, dark, slot).is_some_and(|page| view.load_url(&file_url(&page)).is_ok()),
                Source::Card(c) => write_page(&format!("card-{slot}.html"), &page(&to_html(&c.markdown), &c.folder, dark))
                    .is_some_and(|page| view.load_url(&file_url(&page)).is_ok()),
            };
            if !ok {
                // Don't leave the last page showing under this row's caption.
                let _ = view.load_html("<html><body></body></html>");
            }
            self.loaded = Some(src.clone());
        }
        let _ = view.set_visible(true);
        self.visible = true;
        if !self.visible || switched {
            let _ = view.set_visible(true);
            self.visible = true;
            self.active_scripted = Some(scripted);
        }
    }

    pub fn hide(&mut self) {
        if self.visible {
            for v in [&self.files, &self.web].into_iter().flatten() {
                let _ = v.set_visible(false);
            }
            self.visible = false;
            self.active_scripted = None;
            self.hidden_at = Instant::now();
        }
    }

    /// Gives keyboard focus back to the launcher (after a click into the page).
    pub fn focus_parent(&self) {
        for v in [&self.files, &self.web].into_iter().flatten() {
            let _ = v.focus_parent();
        }
    }

    /// Frees the webviews once they've been hidden for a few minutes.
    pub fn trim(&mut self) {
        if !self.visible && (self.files.is_some() || self.web.is_some()) && self.hidden_at.elapsed() > Duration::from_secs(180) {
            self.files = None;
            self.web = None;
            self.loaded = None;
            self.active_scripted = None;
            self.last_bounds = None;
        }
    }

    /// Forget what's loaded (theme change), so the next show reloads.
    pub fn invalidate(&mut self) {
        self.files = None;
        self.web = None;
        self.loaded = None;
        self.visible = false;
        self.active_scripted = None;
        self.last_bounds = None;
    }
}

/// Renders a Markdown file to an HTML page in %TEMP% (so relative images still resolve)
/// and returns that page's path.
fn render_markdown(path: &str, dark: bool) -> Option<String> {
fn render_markdown(path: &str, dark: bool, slot: u64) -> Option<String> {
    let mut bytes = Vec::new();
    std::fs::File::open(path).ok()?.take(2_000_000).read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    // Obsidian/YAML front matter reads as noise in a preview.
    write_page("markdown.html", &page(&to_html(without_front_matter(&text)), parent(path), dark))
    write_page(&format!("markdown-{slot}.html"), &page(&to_html(without_front_matter(&text)), parent(path), dark))
}

fn to_html(markdown: &str) -> String {
    use pulldown_cmark::{Options, Parser, html};
    let mut body = String::new();
    html::push_html(&mut body, Parser::new_ext(markdown, Options::all()));
    body
}

/// Writes a preview page to %TEMP% and returns its path.
fn write_page(name: &str, page: &str) -> Option<String> {
    let dir = std::env::temp_dir().join("slothsearch-preview");
    let _ = std::fs::create_dir_all(&dir);
    let out = dir.join(name);
    std::fs::write(&out, page).ok()?;
    Some(out.to_string_lossy().into_owned())
}

/// A whole page around `body`, styled like the launcher; relative links and images
/// resolve against the folder `base`.
fn page(body: &str, base: &str, dark: bool) -> String {
    let (fg, dim, bg, code_bg, border, link, warn) = if dark {
        ("#ececf0", "#a0a0aa", "#1e1e22", "#2a2a30", "#3a3a42", "#9cc7ff", "#fcc14d")
    } else {
        ("#1b1b1f", "#5e5e67", "#fbfbfd", "#efeff3", "#dcdce2", "#0b5cad", "#8a5100")
    };
    let base = file_url(&format!("{}\\", base.trim_end_matches('\\')));
    let base = file_url(&format!("{}\\", base.trim_end_matches('\\')))
        .replace('&', "&amp;")
        .replace('"', "&quot;");
    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><base href="{base}"><style>
:root {{ color-scheme: {scheme}; }}
html, body {{ background: {bg}; }}
body {{ color: {fg}; font: 13.5px/1.55 "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif; margin: 14px 18px 24px; overflow-wrap: anywhere; }}
h1, h2, h3, h4 {{ line-height: 1.25; margin: 1.1em 0 .45em; }}
h1 {{ font-size: 1.5em; }} h2 {{ font-size: 1.25em; }} h3 {{ font-size: 1.08em; }}
p, ul, ol, table, pre, blockquote {{ margin: 0 0 .8em; }}
ul, ol {{ padding-left: 1.4em; }}
li:has(> input[type=checkbox]:first-child) {{ list-style: none; margin-left: -1.3em; }}
a {{ color: {link}; }}
code {{ font: 12.5px "Cascadia Mono", Consolas, monospace; background: {code_bg}; padding: .1em .3em; border-radius: 4px; }}
pre {{ background: {code_bg}; padding: 10px 12px; border-radius: 6px; overflow: auto; }}
pre code {{ background: none; padding: 0; }}
blockquote {{ border-left: 3px solid {border}; margin-left: 0; padding-left: 12px; color: {dim}; }}
table {{ border-collapse: collapse; }} th, td {{ border: 1px solid {border}; padding: 4px 8px; }}
img {{ max-width: 100%; }} hr {{ border: 0; border-top: 1px solid {border}; }}
input[type=checkbox] {{ margin-right: .4em; }}
::-webkit-scrollbar {{ width: 8px; height: 8px; }}
::-webkit-scrollbar-thumb {{ background: {border}; border-radius: 4px; }}
::-webkit-scrollbar-track {{ background: transparent; }}
.git {{ display: flex; flex-wrap: wrap; gap: 6px; margin: 2px 0 8px; }}
.pill {{ font-size: 12px; padding: 1px 9px; border-radius: 999px; background: {code_bg}; color: {dim}; }}
.pill.b {{ color: {fg}; font-weight: 600; }}
.pill.warn {{ color: {warn}; }}
.pill.accent {{ color: {link}; }}
.commit {{ color: {fg}; font-size: 12.5px; }} .commit span {{ color: {dim}; }}
h3.card {{ font-size: 11.5px; letter-spacing: .05em; text-transform: uppercase; color: {dim}; margin: 1.3em 0 .5em; }}
.last p {{ display: -webkit-box; -webkit-box-orient: vertical; -webkit-line-clamp: 5; overflow: hidden; }}
details {{ margin: .9em 0; border-top: 1px solid {border}; padding-top: .7em; }}
summary {{ cursor: pointer; font-weight: 600; margin-bottom: .5em; }}
.src {{ color: {dim}; font-size: 12px; }}
</style></head><body>{body}</body></html>"#,
        scheme = if dark { "dark" } else { "light" },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_sources() {
        assert_eq!(file_url(r"C:\a b\x#1.html"), "file:///C:/a%20b/x%231.html");
        assert_eq!(Source::for_path(r"C:\x\README.md"), Some(Source::Markdown(r"C:\x\README.md".into())));
        assert_eq!(Source::for_path(r"C:\x\a.HTML"), Some(Source::File(r"C:\x\a.HTML".into())));
        assert_eq!(Source::for_path(r"C:\x\a.rs"), None);
        assert_eq!(classify_file_nav("file:///C:/a.html"), NavAction::AllowInPlace);
        assert_eq!(classify_file_nav("https://example.com"), NavAction::OpenExternal);
        assert_eq!(classify_file_nav("ms-msdt:/id/test"), NavAction::Block);
        assert_eq!(classify_file_nav("shell:AppsFolder\\foo"), NavAction::Block);
        let html = page("<p>hi</p>", r"C:\Work\R&D", true);
        assert!(html.contains(r#"<base href="file:///C:/Work/R&amp;D/">"#));
    }
}
