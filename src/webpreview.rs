//! Live previews in the side panel through WebView2 (Edge's engine, part of Windows 11):
//! HTML, Markdown, SVG and PDF files, plus web addresses you type.
//!
//! Files load in a webview with JavaScript off, so previewing a page can't run it. Typed
//! URLs (including localhost dev servers) get a second webview with scripts on, since
//! you asked for that page. Both are native child windows laid over the preview pane and
//! are dropped after a while hidden, so Edge's helper processes don't linger.

use std::io::Read;
use std::num::NonZeroIsize;
use std::sync::Arc;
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
    Markdown(String, Option<u64>),
    /// A web address.
    Url(String),
    /// A repo's card (git, its note, the README). A new Arc means new content.
    Card(Arc<Card>),
    Rendered(Arc<TempPage>),
}

impl Source {
    pub fn for_path(path: &str, modified: Option<u64>) -> Option<Source> {
        match extension(path).as_str() {
            "html" | "htm" | "xhtml" | "svg" | "pdf" => Some(Source::File(path.to_string())),
            "md" | "markdown" | "mdx" => Some(Source::Markdown(path.to_string(), modified)),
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
    hidden_at: Instant,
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

/// Install the policy before loading any local document. A navigation handler
/// alone cannot block images, stylesheets and subframes.
fn restrict_files(view: &WebView) -> windows::core::Result<()> {
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
    use webview2_com::{NavigationStartingEventHandler, WebResourceRequestedEventHandler, take_pwstr};
    use windows::core::{BOOL, PWSTR, w};
    use wry::WebViewExtWindows;

    unsafe {
        let core = view.controller().CoreWebView2()?;
        let mut token = 0;
        let denied = view.environment().CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
        core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let mut uri = PWSTR::null();
                    args.Request()?.Uri(&mut uri)?;
                    if classify_file_nav(&take_pwstr(uri)) != NavAction::AllowInPlace {
                        args.SetResponse(&denied)?;
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
        core.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    let mut uri = PWSTR::null();
                    args.Uri(&mut uri)?;
                    let url = take_pwstr(uri);
                    let action = classify_file_nav(&url);
                    args.SetCancel(action != NavAction::AllowInPlace)?;
                    if action == NavAction::OpenExternal {
                        let mut user = BOOL::default();
                        let mut redirect = BOOL::default();
                        args.IsUserInitiated(&mut user)?;
                        args.IsRedirected(&mut redirect)?;
                        if user.as_bool() && !redirect.as_bool() {
                            std::thread::spawn(move || crate::launch::shell(None, &url, None));
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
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
    let local = lower.strip_prefix("file:///").is_some_and(|p| p.get(1..3) == Some(":/") && crate::util::is_local_drive(p));
    if local || lower.starts_with("about:") || lower.starts_with("data:") {
        NavAction::AllowInPlace
    } else if lower.starts_with("http://") || lower.starts_with("https://") {
        NavAction::OpenExternal
    } else {
        NavAction::Block
    }
}

fn bounds(px: [i32; 4]) -> Rect {
    Rect { position: PhysicalPosition::new(px[0], px[1]).into(), size: PhysicalSize::new(px[2].max(1) as u32, px[3].max(1) as u32).into() }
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
            hidden_at: Instant::now(),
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
                b = b.with_javascript_disabled();
            }
            match b.build_as_child(&self.parent) {
                Ok(v) => {
                    if scripted {
                        self.web = Some(v);
                    } else if restrict_files(&v).is_ok() {
                        self.files = Some(v);
                    } else {
                        self.broken = true;
                        return;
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
        if switched && let Some(o) = other {
            let _ = o.set_visible(false);
        }
        let Some(view) = active else { return };
        if bounds_changed {
            let _ = view.set_bounds(bounds(px));
            self.last_bounds = Some(px);
        }
        if self.loaded.as_ref() != Some(src) {
            let ok = match src {
                Source::File(p) => view.load_url(&file_url(p)).is_ok(),
                Source::Url(u) => view.load_url(u).is_ok(),
                Source::Rendered(p) => view.load_url(&file_url(&p.0.to_string_lossy())).is_ok(),
                Source::Markdown(..) | Source::Card(_) => false, // Prepared on the preview worker.
            };
            if !ok {
                // Don't leave the last page showing under this row's caption.
                let _ = view.load_html("<html><body></body></html>");
            }
            self.loaded = Some(src.clone());
        }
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
            if matches!(self.loaded, Some(Source::Rendered(_))) {
                self.loaded = None;
            }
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

#[derive(Debug, PartialEq, Eq)]
pub struct TempPage(std::path::PathBuf);

impl Drop for TempPage {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn preview_dir() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        std::env::temp_dir().join(format!("slothsearch-preview-{}-{stamp}", std::process::id()))
    })
}

// Quit exits the process directly, bypassing Drop.
pub fn cleanup() {
    let dir = preview_dir();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let name = entry.file_name();
            if name.to_string_lossy().strip_prefix("page-").and_then(|s| s.strip_suffix(".html")).is_some_and(|s| s.parse::<u64>().is_ok()) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        let _ = std::fs::remove_dir(dir);
    }
}

pub fn render(source: &Source, dark: bool) -> Option<Source> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let html = match source {
        Source::Markdown(path, _) => {
            let mut bytes = Vec::new();
            std::fs::File::open(path).ok()?.take(2_000_000).read_to_end(&mut bytes).ok()?;
            let text = String::from_utf8_lossy(&bytes);
            page(&to_html(without_front_matter(&text)), parent(path), dark)
        }
        Source::Card(c) => page(&to_html(&c.markdown), &c.folder, dark),
        _ => return None,
    };
    let dir = preview_dir();
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(format!("page-{}.html", NEXT.fetch_add(1, Ordering::Relaxed)));
    let mut file = std::fs::File::create_new(&path).ok()?;
    let temp = Arc::new(TempPage(path));
    file.write_all(html.as_bytes()).ok()?;
    Some(Source::Rendered(temp))
}

fn to_html(markdown: &str) -> String {
    use pulldown_cmark::{Options, Parser, html};
    let mut body = String::new();
    html::push_html(&mut body, Parser::new_ext(markdown, Options::all()));
    body
}

/// A whole page around `body`, styled like the launcher; relative links and images
/// resolve against the folder `base`.
fn page(body: &str, base: &str, dark: bool) -> String {
    let (fg, dim, bg, code_bg, border, link, warn) = if dark {
        ("#ececf0", "#a0a0aa", "#1e1e22", "#2a2a30", "#3a3a42", "#9cc7ff", "#fcc14d")
    } else {
        ("#1b1b1f", "#5e5e67", "#fbfbfd", "#efeff3", "#dcdce2", "#0b5cad", "#8a5100")
    };
    let base = file_url(&format!("{}\\", base.trim_end_matches('\\'))).replace('&', "&amp;").replace('"', "&quot;");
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
    fn card_files_live_only_while_referenced() {
        let card = Source::Card(Arc::new(Card { folder: r"C:\Docs".into(), markdown: "# Test card".into(), branch: None, remote: None, note: None }));
        let Source::Rendered(page) = render(&card, true).unwrap() else { panic!("expected a rendered card") };
        let path = page.0.clone();
        let loaded = page.clone();
        drop(page);
        assert!(std::fs::read_to_string(&path).unwrap().contains("Test card"));
        drop(loaded);
        assert!(!path.exists());
        cleanup();
    }

    #[test]
    fn urls_and_sources() {
        assert_eq!(file_url(r"C:\a b\x#1.html"), "file:///C:/a%20b/x%231.html");
        assert_eq!(Source::for_path(r"C:\x\README.md", None), Some(Source::Markdown(r"C:\x\README.md".into(), None)));
        assert_eq!(Source::for_path(r"C:\x\a.HTML", None), Some(Source::File(r"C:\x\a.HTML".into())));
        assert_eq!(Source::for_path(r"C:\x\a.rs", None), None);
        assert_eq!(classify_file_nav("file:///C:/a.html"), NavAction::AllowInPlace);
        assert_eq!(classify_file_nav("https://example.com"), NavAction::OpenExternal);
        assert_eq!(classify_file_nav("ms-msdt:/id/test"), NavAction::Block);
        assert_eq!(classify_file_nav("shell:AppsFolder\\foo"), NavAction::Block);
        assert_eq!(classify_file_nav("file://server/share/page.html"), NavAction::Block);
        assert_eq!(classify_file_nav("file:////server/share"), NavAction::Block);
        let html = page("<p>hi</p>", r"C:\Work\R&D", true);
        assert!(html.contains(r#"<base href="file:///C:/Work/R&amp;D/">"#));
    }
}
