//! Operations on a snapshot of the selected paths, independent of the current search.
use crate::model::{Icon, Item, Kind, Section, Target, Tool, glyph};
use std::{
    fs, io,
    path::{Path, PathBuf},
};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;
use windows::core::{PCWSTR, w};
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Operation {
    Paths,
    Copy,
    Move,
    Zip,
    Rename,
    Drag,
    Clear,
}
impl Operation {
    pub fn label(self) -> &'static str {
        match self {
            Self::Paths => "Copy paths",
            Self::Copy => "Copy to folder…",
            Self::Move => "Move to folder…",
            Self::Zip => "Create ZIP…",
            Self::Rename => "Rename files",
            Self::Drag => "Drag collection",
            Self::Clear => "Clear shelf",
        }
    }
}

pub fn sections(paths: &[String], q: &str) -> Vec<Section> {
    if paths.is_empty() {
        return vec![Section {
            title: "File shelf".into(),
            items: vec![crate::content::info("No files on the shelf", "Use Ctrl+Space on files across searches")],
        }];
    }
    let mut actions = Vec::new();
    for op in [Operation::Paths, Operation::Copy, Operation::Move, Operation::Zip, Operation::Rename, Operation::Drag, Operation::Clear] {
        let help = match op {
            Operation::Rename => {
                if q.trim().is_empty() {
                    "Type a prefix above, then confirm twice".to_owned()
                } else {
                    format!("{}-001, {}-002, … · keeps extensions", q.trim(), q.trim())
                }
            }
            Operation::Clear => "Keeps files on disk".into(),
            Operation::Drag => "Drag any file below to take them all".into(),
            _ => format!("{} items", paths.len()),
        };
        actions.push(Item::new(Kind::Command, op.label(), help, Icon::Glyph(glyph::FOLDER), Target::Tool(Tool::Shelf(op))));
    }
    let items = paths
        .iter()
        .map(|p| {
            Item::new(
                Kind::File,
                crate::util::file_name(p),
                crate::util::parent(p),
                Icon::Glyph(glyph::DOCUMENT),
                Target::Tool(Tool::Collected(p.clone())),
            )
        })
        .collect();
    vec![
        Section { title: format!("File shelf · {} selected", paths.len()), items: actions },
        Section { title: "Drag together · Ctrl+Space removes a row".into(), items },
    ]
}

fn folder() -> Result<Option<PathBuf>, String> {
    unsafe {
        let dialog: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
        dialog.SetOptions(FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).map_err(|e| e.to_string())?;
        dialog.SetTitle(w!("Select destination for SlothSearch collection")).map_err(|e| e.to_string())?;
        if let Err(e) = dialog.Show(None) {
            if e.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult() {
                return Ok(None);
            }
            return Err(e.to_string());
        }
        let p = dialog.GetResult().and_then(|i| i.GetDisplayName(SIGDN_FILESYSPATH)).map_err(|e| e.to_string())?;
        let path = p.to_string().map(PathBuf::from).map_err(|e| e.to_string());
        CoTaskMemFree(Some(p.0.cast()));
        path.map(Some)
    }
}

pub fn run(op: Operation, paths: &[String], prefix: &str) -> Result<String, String> {
    if paths.is_empty() {
        return Err("Empty shelf".into());
    }
    if paths.iter().any(|p| !Path::new(p).is_absolute() || p.contains(['*', '?', '\0']) || !Path::new(p).exists() || crate::launch::too_important(p))
    {
        return Err("Check the shelf for missing or protected paths".into());
    }
    if op == Operation::Rename {
        return rename(paths, prefix);
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok().map_err(|e| e.to_string())?;
    }
    let Some(dest) = folder()? else {
        return Err("Cancelled".into());
    };
    if op == Operation::Zip {
        let file = dest.join(format!("Collection-{}.zip", crate::util::now_secs()));
        archive(&file, paths).map_err(|e| e.to_string())?;
        return Ok(format!("Created {}", file.display()));
    }
    let from: Vec<u16> = paths.iter().flat_map(|p| crate::util::wide(p)).chain([0]).collect();
    let mut to = crate::util::wide(&dest.to_string_lossy());
    to.push(0);
    let mut req = SHFILEOPSTRUCTW {
        wFunc: if op == Operation::Copy { FO_COPY } else { FO_MOVE },
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR(to.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_RENAMEONCOLLISION).0 as u16,
        ..Default::default()
    };
    if unsafe { SHFileOperationW(&mut req) } != 0 || req.fAnyOperationsAborted.as_bool() {
        return Err("Transfer incomplete. Check the destination".into());
    }
    Ok(format!("Transferred {} items", paths.len()))
}

fn rename(paths: &[String], prefix: &str) -> Result<String, String> {
    let prefix = prefix.trim();
    if prefix.is_empty() || prefix.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) || prefix.chars().any(char::is_control) {
        return Err("Enter a valid filename prefix".into());
    }
    let mut plan = Vec::new();
    for (i, path) in paths.iter().map(Path::new).enumerate() {
        if !path.is_file() {
            return Err("Batch rename accepts files only".into());
        }
        let mut name = std::ffi::OsString::from(format!("{prefix}-{:03}", i + 1));
        if let Some(ext) = path.extension() {
            name.push(".");
            name.push(ext);
        }
        let dest = path.with_file_name(name);
        if dest.try_exists().unwrap_or(true) {
            return Err(format!("Already exists — {}", dest.display()));
        }
        plan.push((path, dest));
    }
    // MoveFileW refuses to overwrite a destination, even if created after preflight.
    for (i, (path, dest)) in plan.iter().enumerate() {
        use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
        if let Err(e) = unsafe { MoveFileW(&HSTRING::from(path.as_os_str()), &HSTRING::from(dest.as_os_str())) } {
            return Err(format!("Renamed {i} files before stopping. {e}"));
        }
    }
    Ok(format!("Renamed {} files", paths.len()))
}

fn archive(out: &Path, paths: &[String]) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use zip::write::SimpleFileOptions;
    let file = fs::File::create_new(out)?;
    let write = || -> io::Result<()> {
        let mut zip = zip::ZipWriter::new(file);
        let mut stack = Vec::new();
        let mut names = std::collections::HashSet::new();
        for path in paths {
            let p = PathBuf::from(path);
            let name = crate::util::file_name(path).to_owned();
            if name.is_empty() || !names.insert(name.to_lowercase()) {
                return Err(io::Error::other("Select items with distinct names"));
            }
            if p.is_dir() && out.canonicalize()?.starts_with(p.canonicalize()?) {
                return Err(io::Error::other("Choose a folder outside the collection"));
            }
            stack.push((p, name));
        }
        while let Some((path, name)) = stack.pop() {
            let meta = path.symlink_metadata()?;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(io::Error::other("ZIP cannot include reparse points"));
            }
            if meta.is_dir() {
                zip.add_directory(format!("{name}/"), SimpleFileOptions::default())?;
                for child in fs::read_dir(path)? {
                    let c = child?;
                    stack.push((c.path(), format!("{name}/{}", c.file_name().to_string_lossy())));
                }
            } else {
                zip.start_file(name, SimpleFileOptions::default().large_file(meta.len() >= u32::MAX as u64))?;
                io::copy(&mut fs::File::open(path)?, &mut zip)?;
            }
        }
        zip.finish()?;
        Ok(())
    };
    let result = write();
    if result.is_err() {
        let _ = fs::remove_file(out);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_and_rename_preserve_collisions() {
        let dir = crate::util::data_dir().join("shelf");
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        fs::write(&p, "hello").unwrap();
        let paths = [p.display().to_string()];
        let out = dir.join("items.zip");
        archive(&out, &paths).unwrap();
        assert!(archive(&out, &paths).is_err());
        assert!(fs::read(&out).unwrap().starts_with(b"PK"));
        fs::write(dir.join("demo-001.txt"), "keep").unwrap();
        assert!(rename(&paths, "demo").is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), "hello");
        rename(&paths, "new").unwrap();
        assert_eq!(fs::read_to_string(dir.join("new-001.txt")).unwrap(), "hello");
        fs::remove_dir_all(dir).unwrap();
    }
}
