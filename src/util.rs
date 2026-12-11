//! Small helpers shared by every module: UTF-16 strings, paths, sizes and times.

use std::time::{SystemTime, UNIX_EPOCH};

/// A null-terminated UTF-16 copy of `s`, for passing to Win32.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 up to the first null (or the whole slice).
pub fn from_wide(w: &[u16]) -> String {
    let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
    String::from_utf16_lossy(&w[..end])
}

pub fn home() -> String {
    std::env::var("USERPROFILE").unwrap_or_else(|_| "C:\\".into())
}

/// Where Windows keeps one of its known folders (Downloads, Screenshots...), wherever it
/// was moved: OneDrive's folder backup moves Desktop, Documents and Pictures out of home.
pub fn known_folder(id: &windows::core::GUID) -> Option<String> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KNOWN_FOLDER_FLAG, SHGetKnownFolderPath};
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.filter(|s| !s.is_empty())
    }
}

/// `C:\Users\Dustin\roost\cad` -> `~\roost\cad`, for subtitles.
pub fn tilde(path: &str) -> String {
    strip_path_prefix(path, &home()).map_or_else(|| path.to_string(), |rest| format!("~{rest}"))
}

/// Removes a case-insensitive Windows path prefix at a component boundary. The
/// suffix retains its leading separator; checked slicing also accepts Unicode paths.
pub fn strip_path_prefix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let prefix = prefix.trim_end_matches(['\\', '/']);
    if prefix.is_empty() || !path.get(..prefix.len())?.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let rest = &path[prefix.len()..];
    (rest.is_empty() || rest.starts_with(['\\', '/'])).then_some(rest)
}

/// Round message-wait timeouts up so a fractional millisecond doesn't become a
/// busy loop. Reserve Win32's INFINITE value rather than accidentally using it.
pub fn wait_millis(wait: std::time::Duration) -> u32 {
    wait.as_nanos().div_ceil(1_000_000).min(u32::MAX as u128 - 1) as u32
}

/// Last path component, without a trailing separator.
pub fn file_name(path: &str) -> &str {
    let p = path.trim_end_matches('\\');
    p.rsplit('\\').next().unwrap_or(p)
}

pub fn parent(path: &str) -> &str {
    let p = path.trim_end_matches('\\');
    match p.rfind('\\') {
        Some(0) | None => p,
        Some(i) if i == 2 && p.as_bytes().get(1) == Some(&b':') => &p[..3],
        Some(i) => &p[..i],
    }
}

pub fn extension(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 => name[i + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Windows FILETIME (100 ns ticks since 1601) to unix seconds.
pub fn filetime_to_unix(ft: u64) -> u64 {
    (ft / 10_000_000).saturating_sub(11_644_473_600)
}

pub fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return if bytes == 1 { "1 byte".into() } else { format!("{bytes} bytes") };
    }
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if v >= 100.0 { format!("{v:.0} {}", UNITS[u]) } else { format!("{v:.1} {}", UNITS[u]) }
}

/// "just now", "5 min ago", "yesterday", "3 days ago", "Mar 4, 2025".
pub fn human_age(unix: u64) -> String {
    let now = now_secs();
    if unix == 0 {
        return String::new();
    }
    let d = now.saturating_sub(unix);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => {
            let h = d / 3600;
            if h == 1 { "1 hour ago".into() } else { format!("{h} hours ago") }
        }
        86_400..=172_799 => "yesterday".into(),
        172_800..=2_591_999 => format!("{} days ago", d / 86_400),
        _ => civil_date(unix),
    }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "Mar 4, 2025" by this PC's clock, with the daylight-saving rule that applied that day.
pub fn civil_date(unix: u64) -> String {
    use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    let Some(ticks) = unix.checked_add(11_644_473_600).and_then(|s| s.checked_mul(10_000_000)) else {
        return utc_date(unix);
    };
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    let ok = unsafe { FileTimeToSystemTime(&ft, &mut utc).is_ok() && SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).is_ok() };
    match MONTHS.get((local.wMonth as usize).wrapping_sub(1)) {
        Some(month) if ok => format!("{month} {}, {}", local.wDay, local.wYear),
        _ => utc_date(unix),
    }
}

/// The same in UTC, for when Windows can't say.
fn utc_date(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    // Howard Hinnant's days-to-civil.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{} {d}, {y}", MONTHS[(m - 1) as usize])
}

/// True for paths on a local disk (not a network share or mapped network drive), where
/// reading a preview can't stall on the network.
pub fn is_local_drive(path: &str) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE: u32 = 4;
    let b = path.as_bytes();
    if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
        return false; // UNC paths and the like
    }
    let root = wide(&format!("{}:\\", &path[..1]));
    unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) != DRIVE_REMOTE }
}

#[cfg(test)]
pub fn data_dir() -> std::path::PathBuf {
    // A test binary must never resolve the installed user's profile.
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("test-profile-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(not(test))]
pub fn data_dir() -> std::path::PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| home());
    let dir = std::path::Path::new(&base).join("SlothSearch");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// A failed read never grants permission to overwrite the file with defaults.
#[derive(Default)]
pub struct JsonFile {
    path: Option<std::path::PathBuf>,
    pub error: Option<String>,
}

impl JsonFile {
    pub fn load<T: serde::de::DeserializeOwned + Default>(path: std::path::PathBuf) -> (T, Self) {
        let result = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                // Keep the original in place and preserve the first diagnostic copy.
                let mut bad = path.as_os_str().to_owned();
                bad.push(".bad");
                if let Ok(mut file) = std::fs::File::create_new(bad) {
                    use std::io::Write;
                    let _ = file.write_all(&bytes);
                }
                std::io::Error::new(std::io::ErrorKind::InvalidData, e)
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
            Err(e) => Err(e),
        };
        match result {
            Ok(data) => (data, Self { path: Some(path), error: None }),
            Err(e) => (T::default(), Self { path: None, error: Some(format!("Couldn't read {}. {e}", path.display())) }),
        }
    }

    pub fn save(&self, data: &impl serde::Serialize) -> Result<(), String> {
        let Some(path) = &self.path else {
            return Err(self.error.clone().unwrap_or_else(|| "No storage file selected".into()));
        };
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let bytes = serde_json::to_vec(data).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path)).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("Couldn't save {}. {e}", path.display())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unreadable_data_files_are_set_aside() {
        let dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("load-json-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("data.json");
        let (empty, storage) = JsonFile::load::<Vec<u32>>(file.clone());
        assert!(empty.is_empty());
        storage.save(&vec![1, 2]).unwrap();
        assert!(!dir.join("data.json.bad").exists());
        use std::os::windows::fs::OpenOptionsExt;
        let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let (_, blocked) = JsonFile::load::<Vec<u32>>(file.clone());
        assert!(storage.save(&vec![3]).is_err());
        drop(lock);
        assert!(blocked.save(&vec![3]).is_err());
        let (good, _) = JsonFile::load::<Vec<u32>>(file.clone());
        std::fs::write(&file, "[1, 2").unwrap();
        let (_, invalid) = JsonFile::load::<Vec<u32>>(file.clone());
        assert!(invalid.save(&vec![3]).is_err());
        let kept = std::fs::read_to_string(dir.join("data.json.bad")).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(kept, "[1, 2");
        assert_eq!(good, vec![1, 2]);
    }

    #[test]
    fn known_folders() {
        use windows::Win32::UI::Shell::{FOLDERID_Downloads, FOLDERID_Profile};
        assert!(known_folder(&FOLDERID_Profile).unwrap().eq_ignore_ascii_case(&home()));
        if let Some(downloads) = known_folder(&FOLDERID_Downloads) {
            assert!(std::path::Path::new(&downloads).is_absolute());
        }
    }

    #[test]
    fn paths() {
        assert_eq!(file_name("C:\\a\\b.txt"), "b.txt");
        assert_eq!(file_name("C:\\a\\dir\\"), "dir");
        assert_eq!(parent("C:\\a\\b.txt"), "C:\\a");
        assert_eq!(parent("C:\\a"), "C:\\");
        assert_eq!(extension("x.TAR.GZ"), "gz");
        assert_eq!(extension(".gitignore"), "");
    }

    #[test]
    fn sizes_and_dates() {
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(utc_date(1_700_000_000), "Nov 14, 2023");
        // Noon UTC is the same day in every time zone from UTC-11 to UTC+11.
        assert_eq!(civil_date(1_700_000_000 - 36_800), "Nov 14, 2023");
        // Bogus far-future timestamp doesn't overflow.
        let _ = civil_date(u64::MAX);
        assert!(!is_local_drive("::bad"));
        assert!(!is_local_drive(r"\\server\share\file.txt"));
    }

    #[test]
    fn path_prefixes_are_unicode_safe_and_component_bounded() {
        let profile = r"C:\Users\Dustin";
        assert_eq!(strip_path_prefix(r"C:\Documents\aé\invoice.txt", profile), None);
        assert_eq!(strip_path_prefix(r"C:\Users\Dustin2\x", profile), None);
        assert_eq!(strip_path_prefix(r"C:\Users", profile), None);
        assert_eq!(strip_path_prefix(r"c:\users\DUSTIN\café", profile), Some(r"\café"));
        assert_eq!(strip_path_prefix(profile, profile), Some(""));
        assert_eq!(strip_path_prefix(r"C:\Users\Zoë\x", r"C:\Users\Zoë\"), Some(r"\x"));
        assert_eq!(strip_path_prefix(r"C:\x", r"C:\"), Some(r"\x"));
    }

    #[test]
    fn wait_timeouts_round_up_and_stay_finite() {
        use std::time::Duration;
        assert_eq!(wait_millis(Duration::ZERO), 0);
        assert_eq!(wait_millis(Duration::from_nanos(1)), 1);
        assert_eq!(wait_millis(Duration::from_micros(1500)), 2);
        assert_eq!(wait_millis(Duration::from_millis(50)), 50);
        assert_eq!(wait_millis(Duration::MAX), u32::MAX - 1);
    }
}
