//! Clipboard payloads stay in memory. A row references a snapshot by ID, never the live clipboard.
use crate::{
    config::Tools,
    model::{Icon, Item, Kind, Section, Target, Tool, glyph},
    util::now_secs,
};
use std::sync::Arc;
use windows::Win32::System::DataExchange::*;
use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
use windows::core::w;

const LIMIT: usize = 48 * 1024 * 1024;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verb {
    Paste,
    Pretty,
    Minify,
    Validate,
    Clean,
    Open,
    QR,
    Reveal,
    Color,
    Date,
    Png,
    Jpeg,
    Ocr,
    Clear,
}
impl Verb {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paste => "Paste",
            Self::Pretty => "Format JSON",
            Self::Minify => "Minify JSON",
            Self::Validate => "Validate JSON",
            Self::Clean => "Copy link without tracking",
            Self::Open => "Open web address",
            Self::QR => "Copy QR code",
            Self::Reveal => "Show in Explorer",
            Self::Color => "Explore color",
            Self::Date => "Copy local date and time",
            Self::Png => "Save PNG to Pictures",
            Self::Jpeg => "Save JPEG to Pictures",
            Self::Ocr => "Copy text from image",
            Self::Clear => "Clear clipboard history",
        }
    }
}

#[derive(Clone, PartialEq)]
pub enum Data {
    Text(String),
    Files(Vec<String>),
    Image(Arc<image::RgbaImage>),
}
impl Data {
    fn size(&self) -> usize {
        match self {
            Self::Text(s) => s.len(),
            Self::Files(v) => v.iter().map(String::len).sum(),
            Self::Image(i) => i.len(),
        }
    }
    pub fn description(&self) -> String {
        match self {
            Self::Text(s) => s.chars().take(4096).collect(),
            Self::Files(v) => v.join("\n"),
            Self::Image(i) => format!("Image · {} × {}", i.width(), i.height()),
        }
    }
    pub fn copy(&self) -> bool {
        match self {
            Self::Text(s) => crate::launch::copy_text(s),
            Self::Files(v) => crate::launch::copy_files(&v.iter().map(String::as_str).collect::<Vec<_>>()),
            Self::Image(i) => arboard::Clipboard::new()
                .and_then(|mut c| {
                    c.set_image(arboard::ImageData { width: i.width() as _, height: i.height() as _, bytes: std::borrow::Cow::Borrowed(i.as_raw()) })
                })
                .is_ok(),
        }
    }
    fn actions(&self) -> Vec<Verb> {
        use Verb::*;
        match self {
            Self::Image(_) => vec![Png, Jpeg, Ocr],
            Self::Files(_) => vec![Reveal],
            Self::Text(text) => {
                let t = text.trim();
                if t.starts_with(['[', '{']) {
                    vec![Pretty, Minify, Validate]
                } else if crate::quick::web(t) {
                    vec![Clean, Open, QR]
                } else if crate::colorpick::parse(t).is_some() {
                    vec![Color]
                } else if std::path::Path::new(t.trim_matches('"')).is_absolute() {
                    vec![Reveal]
                } else if timestamp(t).is_some() {
                    vec![Date]
                } else {
                    vec![]
                }
            }
        }
    }
}
pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}
pub fn read(skip: &[String]) -> Option<Data> {
    let requested = sequence();
    let data = read_snapshot(skip)?;
    (requested == sequence()).then_some(data)
}
fn read_snapshot(skip: &[String]) -> Option<Data> {
    unsafe {
        for name in [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("CanIncludeInClipboardHistory"), w!("Clipboard Viewer Ignore")] {
            if IsClipboardFormatAvailable(RegisterClipboardFormatW(name)).is_ok() {
                return None;
            }
        }
        if let Ok(h) = GetClipboardOwner() {
            let mut pid = 0;
            GetWindowThreadProcessId(h, Some(&mut pid));
            let path = crate::wins::process_path(pid);
            if skip.iter().any(|v| crate::util::file_name(&path).trim_end_matches(".exe").eq_ignore_ascii_case(v.trim_end_matches(".exe"))) {
                return None;
            }
        }
    }
    let mut c = arboard::Clipboard::new().ok()?;
    if let Ok(files) = c.get().file_list()
        && !files.is_empty()
        && files.len() <= 256
    {
        return Some(Data::Files(files.into_iter().map(|p| p.display().to_string()).collect()));
    }
    if let Ok(s) = c.get_text()
        && !s.trim().is_empty()
        && s.len() <= 256 * 1024
    {
        return Some(Data::Text(s));
    }
    let image = c.get_image().ok()?;
    if image.bytes.len() > LIMIT / 2 {
        return None;
    }
    image::RgbaImage::from_raw(image.width as u32, image.height as u32, image.bytes.into_owned()).map(|i| Data::Image(Arc::new(i)))
}

pub struct Entry {
    pub id: u64,
    pub data: Data,
    pub pinned: bool,
    at: u64,
}
#[derive(Default)]
pub struct Store {
    entries: Vec<Entry>,
    pub current: Option<u64>,
    next: u64,
}
impl Store {
    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }
    pub fn expires_in(&self, cfg: &Tools) -> Option<u64> {
        if !cfg.clipboard_history {
            return None;
        }
        self.entries.iter().filter(|e| !e.pinned).map(|e| (e.at + 60 * cfg.clipboard_minutes.clamp(1, 1440)).saturating_sub(now_secs())).min()
    }
    pub fn prune(&mut self, cfg: &Tools) {
        self.entries.retain(|e| cfg.clipboard_history && (e.pinned || now_secs().saturating_sub(e.at) < 60 * cfg.clipboard_minutes.clamp(1, 1440)));
        if self.current.is_some_and(|id| self.get(id).is_none()) {
            self.current = None;
        }
    }
    pub fn add(&mut self, data: Data, cfg: &Tools) {
        self.prune(cfg);
        let old = self.entries.iter().position(|e| e.data == data).map(|i| self.entries.remove(i));
        let pinned = old.as_ref().is_some_and(|e| e.pinned);
        self.next += 1;
        let id = old.map_or(self.next, |e| e.id);
        self.entries.insert(0, Entry { id, data, pinned, at: now_secs() });
        while self.entries.len() > 60 || self.entries.iter().map(|e| e.data.size()).sum::<usize>() > LIMIT {
            let Some(i) = self.entries.iter().rposition(|e| !e.pinned) else { break };
            self.entries.remove(i);
        }
        self.current = self.get(id).map(|e| e.id);
    }
    pub fn remove(&mut self, id: u64) {
        self.entries.retain(|e| e.id != id);
        if self.current == Some(id) {
            self.current = None;
        }
    }
    pub fn pin(&mut self, id: u64) {
        if let Some(e) = self.entries.iter_mut().find(|e| e.id == id) {
            e.pinned = !e.pinned;
        }
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.current = None;
    }
    pub fn sections(&self, q: &str, history: bool, cfg: &Tools) -> Vec<Section> {
        let mut items = Vec::new();
        if history {
            let q = q.trim().to_lowercase();
            for pin in [true, false] {
                for e in self.entries.iter().filter(|e| e.pinned == pin) {
                    let desc = e.data.description();
                    if !desc.to_lowercase().contains(&q) {
                        continue;
                    }
                    let title = desc.lines().next().unwrap_or("").chars().take(110).collect::<String>();
                    let label = if pin { "Pinned".to_string() } else { crate::util::human_age(e.at) };
                    items.push(Item::new(
                        Kind::Command,
                        title,
                        label,
                        Icon::Glyph(if pin { glyph::STAR_FILLED } else { glyph::COPY }),
                        Target::Tool(Tool::Clip(e.id, Verb::Paste)),
                    ));
                }
            }
            if items.is_empty() {
                items.push(crate::content::info(
                    "No clipboard matches",
                    if cfg.clipboard_history { "Copy something to get started" } else { "Enable clipboard_history in settings to keep more items" },
                ));
            } else if cfg.clipboard_history && q.is_empty() {
                items.push(Item::new(
                    Kind::Command,
                    Verb::Clear.label(),
                    "Includes pinned clips",
                    Icon::Glyph(glyph::DELETE),
                    Target::Tool(Tool::Clip(0, Verb::Clear)),
                ));
            }
        } else if cfg.clipboard_actions
            && let Some(e) = self.current.and_then(|id| self.get(id))
        {
            for verb in e.data.actions() {
                items.push(Item::new(
                    Kind::Command,
                    verb.label(),
                    "Current clipboard",
                    Icon::Glyph(glyph::COPY),
                    Target::Tool(Tool::Clip(e.id, verb)),
                ));
            }
        }
        if items.is_empty() {
            return vec![];
        }
        vec![Section {
            title: if history { "Clipboard · Enter pastes · Ctrl+D pins · Ctrl+Delete forgets" } else { "Clipboard actions" }.into(),
            items,
        }]
    }
}

fn timestamp(t: &str) -> Option<String> {
    if !matches!(t.len(), 10 | 13) {
        return None;
    }
    let mut n = t.parse::<u64>().ok()?;
    if t.len() == 13 {
        n /= 1000;
    }
    use windows::Win32::{
        Foundation::{FILETIME, SYSTEMTIME},
        System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime},
    };
    let ticks = (n + 11644473600) * 10000000;
    let ft = FILETIME { dwLowDateTime: ticks as _, dwHighDateTime: (ticks >> 32) as _ };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(format!("{} {:02}:{:02}:{:02}", crate::util::civil_date(n), local.wHour, local.wMinute, local.wSecond))
}
fn clean(t: &str) -> String {
    let (head, fragment) = t.split_once('#').unwrap_or((t, ""));
    let Some((base, query)) = head.split_once('?') else { return t.to_string() };
    let kept = query
        .split('&')
        .filter(|p| {
            let k = p.split('=').next().unwrap_or_default().to_ascii_lowercase();
            !k.starts_with("utm_") && !matches!(k.as_str(), "fbclid" | "gclid" | "msclkid" | "mc_cid" | "mc_eid")
        })
        .collect::<Vec<_>>()
        .join("&");
    let mut result = base.to_string();
    if !kept.is_empty() {
        result.push('?');
        result.push_str(&kept);
    }
    if !fragment.is_empty() {
        result.push('#');
        result.push_str(fragment);
    }
    result
}

pub fn ocr(mut bytes: Vec<u8>, width: u32, height: u32) -> Result<String, String> {
    use windows::{
        Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap},
        Media::Ocr::OcrEngine,
        Storage::Streams::DataWriter,
        Win32::System::WinRT::*,
    };
    for px in bytes.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    fn recognize(bytes: &[u8], width: u32, height: u32) -> windows::core::Result<String> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let w = DataWriter::new()?;
        w.WriteBytes(bytes)?;
        let img = SoftwareBitmap::CreateCopyFromBuffer(&w.DetachBuffer()?, BitmapPixelFormat::Bgra8, width as i32, height as i32)?;
        Ok(engine.RecognizeAsync(&img)?.join()?.Text()?.to_string())
    }
    let init = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.is_ok();
    let result = recognize(&bytes, width, height);
    if init {
        unsafe { RoUninitialize() };
    }
    let text = result.map_err(|_| "Windows OCR unavailable. Check language packs and image size")?;
    if text.trim().is_empty() {
        return Err("No text found".into());
    }
    Ok(text)
}
pub fn transform(data: Data, verb: Verb) -> Result<String, String> {
    use Verb::*;
    let t = match &data {
        Data::Text(s) => s.trim(),
        Data::Files(v) => &v[0],
        _ => "",
    };
    let text = match verb {
        Pretty | Minify | Validate => {
            let json: serde_json::Value = serde_json::from_str(t).map_err(|e| e.to_string())?;
            if verb == Validate {
                return Ok("Valid JSON".into());
            }
            if verb == Pretty { serde_json::to_string_pretty(&json).map_err(|e| e.to_string())? } else { json.to_string() }
        }
        Clean => clean(t),
        Date => timestamp(t).ok_or("Invalid timestamp")?,
        QR => {
            let code = qrcode::QrCode::new(t).map_err(|e| e.to_string())?;
            let image = code.render::<image::Luma<u8>>().build();
            if !Data::Image(Arc::new(image::DynamicImage::ImageLuma8(image).into_rgba8())).copy() {
                return Err("Clipboard busy".into());
            }
            return Ok("QR code copied".into());
        }
        Png | Jpeg | Ocr => {
            let Data::Image(img) = data else { return Err("Image unavailable".into()) };
            if verb == Ocr {
                ocr(img.as_raw().clone(), img.width(), img.height())?
            } else {
                let dir = crate::util::known_folder(&windows::Win32::UI::Shell::FOLDERID_Pictures).ok_or("Pictures folder unavailable")?;
                let (ext, format) = if verb == Png { ("png", image::ImageFormat::Png) } else { ("jpg", image::ImageFormat::Jpeg) };
                let path = std::path::Path::new(&dir).join(format!("Clipboard-{}.{ext}", now_secs()));
                let mut file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
                let mut image = image::DynamicImage::ImageRgba8(Arc::unwrap_or_clone(img));
                if verb == Jpeg {
                    image = image::DynamicImage::ImageRgb8(image.into_rgb8());
                }
                image.write_to(&mut file, format).map_err(|e| e.to_string())?;
                return Ok(format!("Saved {}", path.display()));
            }
        }
        _ => return Err("Unavailable clipboard action".into()),
    };
    if crate::launch::copy_text(&text) { Ok("Copied to clipboard".into()) } else { Err("Clipboard busy".into()) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires a Windows OCR language pack"]
    fn ocr_reads_generated_image() {
        use windows::Win32::Graphics::Gdi::*;
        let mut surface = crate::overlay::Dib::new(500, 110).unwrap();
        surface.pixels_mut().fill(255);
        unsafe {
            let font = crate::overlay::font(56, 500);
            let old = SelectObject(surface.dc, font.into());
            let _ = TextOutW(surface.dc, 20, 20, &"Hello Windows".encode_utf16().collect::<Vec<_>>());
            SelectObject(surface.dc, old);
            let _ = DeleteObject(font.into());
        }
        let mut pixels = surface.pixels().to_vec();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            pixel[3] = 255;
        }
        let result = ocr(pixels, 500, 110).unwrap();
        assert!(result.to_lowercase().contains("windows"), "{result}");
    }

    #[test]
    fn local_history_and_actions() {
        let mut store = Store::default();
        let mut cfg = Tools::default();
        store.add(Data::Text("first".into()), &cfg);
        store.add(Data::Text("latest".into()), &cfg);
        assert_eq!(store.entries.len(), 1);
        cfg.clipboard_history = true;
        store.pin(2);
        for i in 0..70 {
            store.add(Data::Text(format!("example {i}")), &cfg);
        }
        assert_eq!(store.entries.len(), 60);
        assert!(store.get(2).unwrap().pinned);
        for e in &mut store.entries {
            e.at = 0;
        }
        assert_eq!(store.expires_in(&cfg), Some(0));
        store.prune(&cfg);
        assert_eq!(store.entries.len(), 1);
        assert!(store.get(2).unwrap().pinned);
        assert_eq!(clean("https://example.org/?utm_id=x&a=1%202&gclid=2#ok"), "https://example.org/?a=1%202#ok");
        assert_eq!(timestamp("1700000000"), timestamp("1700000000000"));
        assert!(Data::Text("{\"x\":1}".into()).actions().contains(&Verb::Pretty));
    }
}
