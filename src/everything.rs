//! A pure-Rust client for Everything 1.4's IPC (the protocol the official SDK DLL speaks).
//!
//! A query is a WM_COPYDATA sent to Everything's taskbar-notification window carrying an
//! EVERYTHING_IPC_QUERY2 header and the search text. Everything answers with another
//! WM_COPYDATA to our reply window: an EVERYTHING_IPC_LIST2 header, one ITEM2 per result,
//! then each item's fields in request-flag order. Layouts and field order come from the
//! SDK's `everything_ipc.h` and `Everything.c` (`_Everything_GetRequestData`).
//!
//! A `Client` owns a message-only window and must be used on the thread that created it,
//! which has to pump messages while it waits; `query` does that itself.

use std::cell::{Cell, RefCell};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::util::{from_wide, wait_millis, wide};

const COPYDATA_QUERY2W: usize = 18;

const REQUEST_NAME: u32 = 0x1;
const REQUEST_PATH: u32 = 0x2;
const REQUEST_FULL_PATH: u32 = 0x4;
const REQUEST_EXTENSION: u32 = 0x8;
const REQUEST_SIZE: u32 = 0x10;
const REQUEST_DATE_CREATED: u32 = 0x20;
const REQUEST_DATE_MODIFIED: u32 = 0x40;

const ITEM_FOLDER: u32 = 0x1;
const ITEM_DRIVE: u32 = 0x2;

/// EVERYTHING_WM_IPC (WM_USER) with EVERYTHING_IPC_IS_DB_LOADED: 1 once the index is ready.
const WM_IPC: u32 = WM_USER;
const IPC_IS_DB_LOADED: usize = 401;

pub const SORT_NAME: u32 = 1;
pub const SORT_DATE_MODIFIED_DESC: u32 = 14;

#[derive(Clone, Debug)]
pub struct Hit {
    pub name: String,
    /// The containing folder (empty for drive roots).
    pub dir: String,
    pub folder: bool,
    pub size: Option<u64>,
    /// Unix seconds.
    pub modified: Option<u64>,
}

impl Hit {
    pub fn path(&self) -> String {
        if self.dir.is_empty() {
            self.name.clone()
        } else if self.dir.ends_with('\\') {
            format!("{}{}", self.dir, self.name)
        } else {
            format!("{}\\{}", self.dir, self.name)
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// Everything's window isn't there: the tray client isn't running.
    NotRunning,
    /// Everything didn't accept the query, or didn't answer in time.
    NoReply,
}

#[derive(Clone, Debug)]
pub struct Results {
    pub total: u32,
    pub hits: Vec<Hit>,
}

thread_local! {
    static WAITING_FOR: Cell<usize> = const { Cell::new(0) };
    static REPLY: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
}

unsafe extern "system" fn reply_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if msg == WM_COPYDATA {
        let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
        if cds.dwData == WAITING_FOR.get() && !cds.lpData.is_null() {
            let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
            REPLY.with(|r| *r.borrow_mut() = Some(bytes.to_vec()));
            return LRESULT(1);
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

pub struct Client {
    hwnd: HWND,
    next_id: usize,
}

impl Client {
    pub fn new() -> Option<Client> {
        unsafe {
            let hinst = GetModuleHandleW(None).ok()?;
            let class = w!("SlothSearchEverythingReply");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(reply_proc),
                hInstance: hinst.into(),
                lpszClassName: class,
                ..Default::default()
            };
            // Registering twice (second client thread) fails harmlessly.
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                Some(hinst.into()),
                None,
            )
            .ok()?;
            // Everything may run elevated; let its reply through UIPI.
            let _ = ChangeWindowMessageFilterEx(hwnd, WM_COPYDATA, MSGFLT_ALLOW, None);
            Some(Client { hwnd, next_id: 0x5052_0000 })
        }
    }

    pub fn query(&mut self, search: &str, max: u32, sort: u32, timeout: Duration) -> Result<Results, Error> {
        let everything = unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), PCWSTR::null()) }.map_err(|_| Error::NotRunning)?;
        self.query_window(everything, search, max, sort, timeout)
    }

    fn query_window(&mut self, everything: HWND, search: &str, max: u32, sort: u32, timeout: Duration) -> Result<Results, Error> {
        let deadline = Instant::now() + timeout;
        self.next_id += 1;
        let id = self.next_id;
        WAITING_FOR.set(id);
        REPLY.with(|r| *r.borrow_mut() = None);

        let request = REQUEST_NAME | REQUEST_PATH | REQUEST_SIZE | REQUEST_DATE_MODIFIED;
        let header: [u32; 7] = [
            self.hwnd.0 as usize as u32, // reply_hwnd: HWNDs fit in 32 bits, even on x64
            id as u32,                   // reply_copydata_message
            0,                           // search_flags
            0,                           // offset
            max,                         // max_results
            request,                     // request_flags
            sort,                        // sort_type
        ];
        let mut buf: Vec<u8> = header.iter().flat_map(|v| v.to_le_bytes()).collect();
        for unit in wide(search) {
            buf.extend_from_slice(&unit.to_le_bytes());
        }
        let cds = COPYDATASTRUCT { dwData: COPYDATA_QUERY2W, cbData: buf.len() as u32, lpData: buf.as_mut_ptr().cast() };
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            WAITING_FOR.set(0);
            return Err(Error::NoReply);
        }
        let mut accepted = 0;
        let sent = unsafe {
            SendMessageTimeoutW(
                everything,
                WM_COPYDATA,
                WPARAM(self.hwnd.0 as usize),
                LPARAM(&cds as *const _ as isize),
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                wait_millis(left),
                Some(&mut accepted),
            )
        };
        if sent.0 == 0 || accepted == 0 {
            WAITING_FOR.set(0);
            return Err(Error::NoReply);
        }

        loop {
            if let Some(bytes) = REPLY.with(|r| r.borrow_mut().take()) {
                WAITING_FOR.set(0);
                return Ok(parse(&bytes));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                WAITING_FOR.set(0);
                return Err(Error::NoReply);
            }
            unsafe {
                MsgWaitForMultipleObjects(None, false, wait_millis(left), QS_ALLINPUT);
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    let end = at.checked_add(4)?;
    b.get(at..end).map(|s| u32::from_le_bytes(s.try_into().unwrap()))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    let end = at.checked_add(8)?;
    b.get(at..end).map(|s| u64::from_le_bytes(s.try_into().unwrap()))
}

/// Reads a `DWORD len; WCHAR text[len + 1]` field, returning the text and the next offset.
fn string_at(b: &[u8], at: usize) -> Option<(String, usize)> {
    let len = u32_at(b, at)? as usize;
    let start = at.checked_add(4)?;
    let byte_len = len.checked_mul(2)?;
    let end = start.checked_add(byte_len)?;
    let next = end.checked_add(2)?;
    let bytes = b.get(start..end)?;
    let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().copied().map(u16::from_le_bytes).collect();
    Some((from_wide(&units), next))
}

fn parse(b: &[u8]) -> Results {
    let total = u32_at(b, 0).unwrap_or(0);
    let max_items = b.len().saturating_sub(20) / 8;
    let count = (u32_at(b, 4).unwrap_or(0) as usize).min(max_items);
    let flags = u32_at(b, 12).unwrap_or(0);
    let mut hits = Vec::with_capacity(count);
    for i in 0..count {
        let item = 20 + i * 8;
        let (Some(item_flags), Some(data)) = (u32_at(b, item), u32_at(b, item + 4)) else { break };
        if let Some(hit) = parse_item(b, data as usize, flags, item_flags) {
            hits.push(hit);
        }
    }
    Results { total, hits }
}

fn parse_item(b: &[u8], mut p: usize, flags: u32, item_flags: u32) -> Option<Hit> {
    let mut name = String::new();
    let mut dir = String::new();
    let mut size = None;
    let mut modified = None;
    if flags & REQUEST_NAME != 0 {
        (name, p) = string_at(b, p)?;
    }
    if flags & REQUEST_PATH != 0 {
        (dir, p) = string_at(b, p)?;
    }
    if flags & REQUEST_FULL_PATH != 0 {
        (_, p) = string_at(b, p)?;
    }
    if flags & REQUEST_EXTENSION != 0 {
        (_, p) = string_at(b, p)?;
    }
    if flags & REQUEST_SIZE != 0 {
        let v = u64_at(b, p)?;
        // Folders report -1 unless folder sizes are indexed.
        size = (v != u64::MAX).then_some(v);
        p += 8;
    }
    if flags & REQUEST_DATE_CREATED != 0 {
        p += 8;
    }
    if flags & REQUEST_DATE_MODIFIED != 0 {
        let v = u64_at(b, p)?;
        modified = (v != 0 && v != u64::MAX).then(|| crate::util::filetime_to_unix(v));
    }
    let folder = item_flags & (ITEM_FOLDER | ITEM_DRIVE) != 0;
    Some(Hit { name, dir, folder, size, modified })
}

// ---------------------------------------------------------------------------------------
// Background worker. Everything answers one query at a time, and overlapping clients
// slow each other down badly (~60 ms alone, ~900 ms when two overlap), so every query
// SlothSearch makes goes through this one thread: searches first, upkeep when it's quiet.

#[derive(Clone, Debug)]
pub struct Search {
    pub text: String,
    pub max: u32,
    pub sort: u32,
}

pub struct Request {
    pub id: u64,
    pub searches: Vec<Search>,
}

pub struct Response {
    pub id: u64,
    pub results: Vec<Result<Results, Error>>,
    pub elapsed: Duration,
}

pub enum Job {
    Search(Request),
    /// How stale the index is: age of the newest change.
    Health,
    /// Rescan git repositories.
    Projects,
}

pub enum Reply {
    Search(Response),
    Health(Health),
    Projects(Vec<crate::projects::Project>),
}

/// What Everything says about itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Health {
    /// Its window isn't there (or it didn't answer): no file results.
    NotRunning,
    /// Running, but still building or loading its index: results are missing or partial.
    Indexing,
    /// Ready. Seconds since the newest change it knows about, which grows when the
    /// index has stopped following the disk.
    Ready(u64),
}

/// Asks Everything whether its database is loaded. None if it isn't running or is hung.
fn db_loaded() -> Option<bool> {
    unsafe {
        let everything = FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), PCWSTR::null()).ok()?;
        let mut loaded = 0;
        let sent = SendMessageTimeoutW(everything, WM_IPC, WPARAM(IPC_IS_DB_LOADED), LPARAM(0), SMTO_ABORTIFHUNG, 1000, Some(&mut loaded));
        (sent.0 != 0).then_some(loaded != 0)
    }
}

/// Upkeep waits for this long without a search.
const QUIET: Duration = Duration::from_millis(250);

/// Spawns the query thread. `done` receives each reply (and should wake the UI).
pub fn spawn(done: impl Fn(Reply) + Send + 'static) -> Sender<Job> {
    let (tx, rx): (Sender<Job>, Receiver<Job>) = channel();
    std::thread::Builder::new()
        .name("everything".into())
        .spawn(move || {
            let Some(mut client) = Client::new() else { return };
            let mut upkeep: Vec<Job> = Vec::new();
            let mut queued_search: Option<Request> = None;
            loop {
                let mut req = if let Some(r) = queued_search.take() {
                    r
                } else {
                    let job = if upkeep.is_empty() {
                        match rx.recv() {
                            Ok(j) => j,
                            Err(_) => return,
                        }
                    } else {
                        match rx.recv_timeout(QUIET) {
                            Ok(j) => j,
                            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                                let j = upkeep.remove(0);
                                done(run_upkeep(&mut client, j));
                                continue;
                            }
                            Err(_) => return,
                        }
                    };
                    match job {
                        Job::Search(r) => r,
                        other => {
                            defer(&mut upkeep, other);
                            continue;
                        }
                    }
                };
                // Typing sends a burst; skip straight to the newest.
                drain_latest(&rx, &mut req, &mut upkeep);
                let start = Instant::now();
                let mut results = Vec::with_capacity(req.searches.len());
                let mut superseded = false;
                for s in &req.searches {
                    if let Some(newer) = peek_newer_search(&rx, &mut upkeep) {
                        queued_search = Some(newer);
                        superseded = true;
                        break;
                    }
                    let mut r = client.query(&s.text, s.max, s.sort, Duration::from_millis(1500));
                    if matches!(r, Err(Error::NoReply)) {
                        if let Some(newer) = peek_newer_search(&rx, &mut upkeep) {
                            queued_search = Some(newer);
                            superseded = true;
                            break;
                        }
                        // Someone else's query (es.exe, Everything's window) got in the way.
                        r = client.query(&s.text, s.max, s.sort, Duration::from_millis(1500));
                    }
                    let not_running = matches!(r, Err(Error::NotRunning));
                    results.push(r);
                    if not_running {
                        break;
                    }
                }
                if !superseded {
                    done(Reply::Search(Response { id: req.id, results, elapsed: start.elapsed() }));
                }
            }
        })
        .expect("spawn everything thread");
    tx
}

fn drain_latest(rx: &Receiver<Job>, req: &mut Request, upkeep: &mut Vec<Job>) {
    while let Ok(j) = rx.try_recv() {
        match j {
            Job::Search(newer) => *req = newer,
            other => defer(upkeep, other),
        }
    }
}

fn peek_newer_search(rx: &Receiver<Job>, upkeep: &mut Vec<Job>) -> Option<Request> {
    let mut newest = None;
    while let Ok(j) = rx.try_recv() {
        match j {
            Job::Search(newer) => newest = Some(newer),
            other => defer(upkeep, other),
        }
    }
    newest
}

fn defer(upkeep: &mut Vec<Job>, job: Job) {
    let same = |a: &Job| std::mem::discriminant(a) == std::mem::discriminant(&job);
    if !upkeep.iter().any(same) {
        upkeep.push(job);
    }
}

fn run_upkeep(client: &mut Client, job: Job) -> Reply {
    match job {
        Job::Projects => Reply::Projects(crate::projects::scan(client)),
        _ => Reply::Health(match db_loaded() {
            None => Health::NotRunning,
            Some(false) => Health::Indexing,
            Some(true) => match client.query("", 25, SORT_DATE_MODIFIED_DESC, Duration::from_secs(2)) {
                Ok(r) => {
                    let now = crate::util::now_secs();
                    // Skip files stamped in the future.
                    let newest = r.hits.iter().filter_map(|h| h.modified).find(|&m| m <= now + 60);
                    Health::Ready(newest.map_or(0, |m| now.saturating_sub(m)))
                }
                Err(_) => Health::NotRunning,
            },
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_ipc_buffers_do_not_panic() {
        assert_eq!(parse(&[]).hits.len(), 0);
        // Huge claimed item count in a tiny buffer.
        let mut bogus = vec![0u8; 28];
        bogus[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        bogus[12..16].copy_from_slice(&REQUEST_NAME.to_le_bytes());
        bogus[24..28].copy_from_slice(&28u32.to_le_bytes());
        assert_eq!(parse(&bogus).hits.len(), 0);
        // Huge claimed string length that would overflow `len * 2`.
        let mut bad_str = vec![0u8; 32];
        bad_str[4..8].copy_from_slice(&1u32.to_le_bytes());
        bad_str[12..16].copy_from_slice(&REQUEST_NAME.to_le_bytes());
        bad_str[24..28].copy_from_slice(&28u32.to_le_bytes());
        bad_str[28..32].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(parse(&bad_str).hits.len(), 0);
    }

    /// Against the real Everything when it's running (as the other live tests assume).
    #[test]
    #[ignore = "requires a running Everything instance"]
    fn a_running_everything_reports_its_index_state() {
        let running = unsafe { FindWindowW(w!("EVERYTHING_TASKBAR_NOTIFICATION"), PCWSTR::null()) }.is_ok();
        assert!(running && db_loaded().is_some());
    }

    #[test]
    fn ipc_send_is_bounded_and_synchronous_replies_still_work() {
        unsafe extern "system" fn mock(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            if msg == WM_COPYDATA {
                let cds = unsafe { &*(lp.0 as *const COPYDATASTRUCT) };
                let bytes = unsafe { std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize) };
                if u32_at(bytes, 16) == Some(1) {
                    // Simulates Everything getting stuck handling the request.
                    std::thread::sleep(Duration::from_millis(350));
                } else {
                    let reply = [0u8; 20];
                    let cds =
                        COPYDATASTRUCT { dwData: u32_at(bytes, 4).unwrap() as usize, cbData: reply.len() as u32, lpData: reply.as_ptr() as *mut _ };
                    unsafe {
                        SendMessageW(
                            HWND(u32_at(bytes, 0).unwrap() as usize as *mut _),
                            WM_COPYDATA,
                            Some(WPARAM(hwnd.0 as usize)),
                            Some(LPARAM(&cds as *const _ as isize)),
                        );
                    }
                }
                return LRESULT(1);
            }
            if msg == WM_DESTROY {
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }

        let (tx, rx) = channel();
        let server = std::thread::spawn(move || unsafe {
            let instance = GetModuleHandleW(None).unwrap();
            let class = w!("SlothSearchEverythingTimeoutTest");
            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(mock),
                hInstance: instance.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                class,
                w!(""),
                WINDOW_STYLE::default(),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .unwrap();
            tx.send(hwnd.0 as isize).unwrap();
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        });
        let hwnd = HWND(rx.recv().unwrap() as *mut _);
        let mut client = Client::new().unwrap();
        let quick = client.query_window(hwnd, "invoice", 2, SORT_NAME, Duration::from_secs(1));
        let start = Instant::now();
        let slow = client.query_window(hwnd, "invoice", 1, SORT_NAME, Duration::from_millis(50));
        let elapsed = start.elapsed();
        unsafe {
            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        server.join().unwrap();

        assert_eq!(quick.unwrap().total, 0);
        assert_eq!(slow.unwrap_err(), Error::NoReply);
        assert!(elapsed < Duration::from_millis(250), "send exceeded its timeout: {elapsed:?}");
        assert_eq!(WAITING_FOR.get(), 0);
    }
}
