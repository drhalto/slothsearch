//! Keep the original foreground window identity across launcher focus changes.
use crate::{config::Workspace, launch, wins};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*};
use windows::core::{PCWSTR, w};

#[derive(Default, Clone, Copy, Debug)]
pub struct Origin {
    window: isize,
    pid: u32,
    edit: Option<isize>,
}
impl Origin {
    pub fn capture(window: isize) -> Self {
        if window == 0 {
            return Self::default();
        }
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(wins::hwnd(window), Some(&mut pid));
        }
        Self { window, pid, edit: dialog_field(window) }
    }
    pub fn is_dialog(self) -> bool {
        self.edit.is_some()
    }
    fn same_process(self) -> bool {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(wins::hwnd(self.window), Some(&mut pid));
        }
        pid != 0 && pid == self.pid
    }
    fn valid(self) -> bool {
        self.same_process() && self.pid != std::process::id()
    }
    pub fn fill(self, path: &str, folder: bool) -> bool {
        let Some(field) = self.edit else { return false };
        if !self.same_process() || dialog_field(self.window) != Some(field) {
            return false;
        }
        let mut value = path.to_owned();
        if folder && !value.ends_with('\\') {
            value.push('\\');
        }
        let wide = crate::util::wide(&value);
        let mut result = 0;
        unsafe {
            SendMessageTimeoutW(wins::hwnd(field), WM_SETTEXT, WPARAM(0), LPARAM(wide.as_ptr() as isize), SMTO_ABORTIFHUNG, 400, Some(&mut result)).0
                != 0
                && result != 0
        }
    }
    pub fn activate(self, paste: Option<u32>) {
        if !self.valid() {
            return;
        }
        let target = wins::hwnd(self.window);
        unsafe {
            let _ = SetForegroundWindow(target);
            if let Some(seq) = paste {
                std::thread::spawn(move || {
                    use std::time::Duration;
                    for _ in 0..25 {
                        std::thread::sleep(Duration::from_millis(16));
                        if !self.valid() || GetForegroundWindow() != wins::hwnd(self.window) || crate::clipboard::sequence() != seq {
                            return;
                        }
                        if [VK_CONTROL, VK_MENU, VK_SHIFT, VK_RETURN, VK_LWIN, VK_RWIN].iter().any(|k| GetAsyncKeyState(k.0 as i32) < 0) {
                            continue;
                        }
                        let key = |k, flags| INPUT {
                            r#type: INPUT_KEYBOARD,
                            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: k, dwFlags: flags, ..Default::default() } },
                        };
                        SendInput(
                            &[
                                key(VK_CONTROL, Default::default()),
                                key(VK_V, Default::default()),
                                key(VK_V, KEYEVENTF_KEYUP),
                                key(VK_CONTROL, KEYEVENTF_KEYUP),
                            ],
                            size_of::<INPUT>() as i32,
                        );
                        return;
                    }
                });
            }
        }
    }
}

fn dialog_field(window: isize) -> Option<isize> {
    if wins::class_of(window) != "#32770" {
        return None;
    }
    let h = wins::hwnd(window);
    unsafe {
        let child = |p: HWND, cls: PCWSTR| FindWindowExW(Some(p), None, cls, PCWSTR::null()).ok();
        // Standard file name combo (cmb13) or the legacy edt1 control.
        if GetDlgItem(Some(h), 1).is_err() {
            return None;
        }
        let Some(combo) = GetDlgItem(Some(h), 1148).ok().or_else(|| child(h, w!("ComboBoxEx32"))) else {
            let edit = GetDlgItem(Some(h), 1152).ok()?;
            return (wins::class_of(edit.0 as isize) == "Edit" && GetDlgItem(Some(h), 1136).is_ok() && IsWindowVisible(edit).as_bool())
                .then_some(edit.0 as isize);
        };
        let inner = child(combo, w!("ComboBox")).unwrap_or(combo);
        let edit = child(inner, w!("Edit"))?;
        IsWindowVisible(edit).as_bool().then_some(edit.0 as isize)
    }
}

#[test]
#[ignore = "creates a non-activating offscreen Win32 test dialog"]
fn dialog_only_fills_the_original_edit() {
    unsafe {
        let dialog = CreateWindowExW(
            WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
            w!("#32770"),
            w!("SlothSearch test"),
            WS_POPUP,
            -30000,
            -30000,
            250,
            90,
            None,
            None,
            None,
            None,
        )
        .unwrap();
        let control = |parent, cls: PCWSTR, id: usize| {
            CreateWindowExW(WINDOW_EX_STYLE(0), cls, w!(""), WS_CHILD | WS_VISIBLE, 0, 0, 100, 25, Some(parent), Some(HMENU(id as _)), None, None)
                .unwrap()
        };
        control(dialog, w!("Button"), 1);
        let combo = control(dialog, w!("Static"), 1148);
        let edit = control(combo, w!("Edit"), 1001);
        let _ = ShowWindow(dialog, SW_SHOWNOACTIVATE);
        let origin = Origin::capture(dialog.0 as isize);
        let path = r"C:\Example folder\文.pdf";
        assert!(origin.fill(path, false));
        let mut text = [0u16; 256];
        GetWindowTextW(edit, &mut text);
        assert_eq!(crate::util::from_wide(&text), path);
        DestroyWindow(dialog).unwrap();
        assert!(!origin.fill(path, false));
    }
}

pub fn resume(path: &str, note: Option<String>, cfg: &Workspace, wins: &[wins::Win]) -> Result<(), String> {
    if !std::path::Path::new(path).is_dir() {
        return Err("Project folder unavailable".into());
    }
    if cfg.urls.iter().any(|u| !crate::quick::web(u)) {
        return Err("Workspace URLs must use http or https".into());
    }
    let mut failed = Vec::new();
    let name = crate::util::file_name(path);
    let reuse = |process: &str| {
        wins.iter()
            .find(|w| {
                w.process.eq_ignore_ascii_case(process) && w.title.split(" - ").any(|s| s.eq_ignore_ascii_case(name) || s.eq_ignore_ascii_case(path))
            })
            .is_some_and(|w| {
                wins::activate(w.hwnd);
                true
            })
    };
    if cfg.editor && !reuse("Code") && !launch::editor(path) {
        failed.push("editor");
    }
    if cfg.terminal && !reuse("WindowsTerminal") && !launch::terminal(path, None) {
        failed.push("terminal");
    }
    if cfg.note
        && let Some(file) = note
        && !crate::projectcard::open_note(&file)
    {
        failed.push("note");
    }
    if cfg.remote && !crate::projects::web_url(path).is_some_and(|u| crate::quick::web(&u) && launch::shell(None, &u, None)) {
        failed.push("remote");
    }
    for u in &cfg.urls {
        if !launch::shell(None, u, None) {
            failed.push("web page");
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("Couldn’t open {}", failed.join(", "))) }
}
