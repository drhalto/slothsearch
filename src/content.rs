//! A debounced ripgrep job. Stop reading and terminate the old process on a new query.
use crate::model::{Icon, Item, Kind, Section, Target, Tool, glyph};
use std::{
    io::{BufRead, BufReader},
    os::windows::process::CommandExt,
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

pub fn info(title: &str, subtitle: &str) -> Item {
    Item::new(Kind::Command, title, subtitle, Icon::Glyph(glyph::INFO), Target::Tool(Tool::Info))
}

pub fn search(roots: Vec<String>, query: String, id: u64, latest: Arc<AtomicU64>) -> Option<Section> {
    std::thread::sleep(Duration::from_millis(180));
    let current = || latest.load(Ordering::Relaxed) == id;
    if !current() {
        return None;
    }
    let roots: Vec<_> = roots.into_iter().filter(|p| crate::util::is_local_drive(p) && std::path::Path::new(p).is_dir()).collect();
    let message = |title, detail| Some(Section { title: "File contents".into(), items: vec![info(title, detail)] });
    if roots.is_empty() {
        return message("Choose a project or folder", "Press Ctrl+F on it or set content_roots in settings");
    }
    let mut cmd = Command::new("rg.exe");
    cmd.creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped())
        .args([
            "--no-config",
            "--json",
            "--fixed-strings",
            "--smart-case",
            "--max-filesize",
            "2M",
            "-C",
            "2",
            "-g",
            "!{target,node_modules,.git,build,dist}",
            "--",
        ])
        .arg(query)
        .args(roots);
    let Ok(mut child) = cmd.spawn() else {
        return message("Couldn’t start ripgrep", "Install rg.exe on PATH for content search");
    };
    let stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || parse(BufReader::new(stdout)));
    let start = std::time::Instant::now();
    let mut stopped = false;
    while !reader.is_finished() {
        if !current() || start.elapsed() > Duration::from_secs(12) {
            stopped = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if stopped || child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let status = child.wait().ok();
    let items = reader.join().ok()?;
    if !current() {
        return None;
    }
    let partial = stopped || status.is_some_and(|s| s.code() == Some(2));
    if items.is_empty() && partial {
        return message("Search incomplete", "Narrow your search or check access to the folder");
    }
    Some(Section {
        title: format!(
            "File contents · {}{}",
            items.len(),
            if partial {
                " · incomplete"
            } else if items.len() == 60 {
                " · first 60"
            } else {
                ""
            }
        ),
        items,
    })
}

fn parse(reader: impl BufRead) -> Vec<Item> {
    let mut rows = Vec::<Item>::new();
    let mut recent = std::collections::VecDeque::<(u64, String)>::new();
    let mut path = String::new();
    for line in reader.lines().map_while(Result::ok) {
        let Ok(json) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
        let d = &json["data"];
        let (Some(p), Some(n), Some(text)) = (d["path"]["text"].as_str(), d["line_number"].as_u64(), d["lines"]["text"].as_str()) else { continue };
        if p != path {
            recent.clear();
            path = p.to_owned();
        }
        let text = text.trim_end().chars().take(240).collect::<String>();
        for row in rows.iter_mut().rev().take(2) {
            if let Target::Tool(Tool::Match { path: prev, line, excerpt }) = &mut row.target
                && prev == p
                && n > *line
                && n - *line <= 2
            {
                excerpt.push_str(&format!("\n  {n}  {text}"));
            }
        }
        if json["type"] == "match" {
            let mut excerpt = String::new();
            for (i, t) in &recent {
                if n.saturating_sub(*i) <= 2 {
                    excerpt.push_str(&format!("  {i}  {t}\n"));
                }
            }
            excerpt.push_str(&format!("› {n}  {text}"));
            rows.push(Item::new(
                Kind::File,
                format!("{} · {n}", crate::util::file_name(p)),
                text.trim(),
                Icon::Glyph(glyph::CODE),
                Target::Tool(Tool::Match { path: p.into(), line: n, excerpt }),
            ));
            if rows.len() == 60 {
                break;
            }
        }
        recent.push_back((n, text));
        if recent.len() > 2 {
            recent.pop_front();
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn line_context() {
        let lines = ["context", "match", "context"]
            .iter()
            .enumerate()
            .map(|(i, t)| {
                serde_json::json!({"type":t,"data":{"path":{"text":"main.rs"},"line_number":i+1,"lines":{"text":format!("line {i}")}}}).to_string()
            })
            .collect::<Vec<_>>()
            .join("\n");
        let rows = parse(lines.as_bytes());
        assert!(matches!(&rows[0].target,Target::Tool(Tool::Match{line:2,excerpt,..}) if excerpt.contains("line 0") && excerpt.contains("line 2")));
    }

    #[test]
    #[ignore = "requires ripgrep"]
    fn rg_reads_fixture() {
        let dir = crate::util::data_dir().join("rg-fixture");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.rs"), "before\nsome needle\nafter").unwrap();
        std::fs::create_dir_all(dir.join("target")).unwrap();
        std::fs::write(dir.join("target/build.rs"), "needle").unwrap();
        let found = search(vec![dir.display().to_string()], "needle".into(), 1, Arc::new(AtomicU64::new(1))).unwrap();
        assert_eq!(found.items.len(), 1);
        assert!(
            matches!(&found.items[0].target,Target::Tool(Tool::Match{line:2,excerpt,..}) if excerpt.contains("before")&&excerpt.contains("after"))
        );
    }
}
