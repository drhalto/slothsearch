//! Explicit search shortcuts. Generated URLs never go through the live browser preview.
use crate::model::{Icon, Item, Kind, Target, Tool, glyph};
use crate::{config::Tools, filters, search::web_search_url};

pub fn web(s: &str) -> bool {
    url::Url::parse(s).is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
}

pub fn provider(q: &str, cfg: &Tools) -> Option<Item> {
    let (key, term) = q.trim().split_once(char::is_whitespace)?;
    let key = key.to_ascii_lowercase();
    let template = match cfg.providers.get(&key) {
        Some(v) => v.as_str(),
        None => match key.as_str() {
            "gh" => "https://github.com/search?q={}",
            "yt" => "https://www.youtube.com/results?search_query={}",
            "npm" => "https://www.npmjs.com/search?q={}",
            _ => return None,
        },
    };
    let dest = web_search_url(template, term);
    if !template.contains("{}") || !web(&dest) {
        return None;
    }
    Some(Item::new(
        Kind::Url,
        format!("Search {key} for “{}”", term.trim()),
        &dest,
        Icon::Glyph(glyph::GLOBE),
        Target::Tool(Tool::Provider(dest.clone())),
    ))
}

// Only translate a complete, unambiguous phrase. Never consume raw Everything syntax.
pub fn natural(input: &str) -> Option<String> {
    if crate::search::is_everything_syntax(input) {
        return None;
    }
    let lower = input.trim().to_ascii_lowercase();
    let downloads = lower == "recent downloads";
    if downloads {
        let folder = crate::util::known_folder(&windows::Win32::UI::Shell::FOLDERID_Downloads)?;
        return Some(format!("file: \"{}\\\"", folder.trim_end_matches('\\')));
    }
    let (kind, tail) = lower.split_once(' ')?;
    let mut term = match kind {
        "screenshots" | "screenshot" => "ext:png;jpg;jpeg;webp <screenshot|snip>".into(),
        "files" | "file" => "file:".into(),
        "pdf" | "pdfs" | "photos" | "images" | "videos" | "documents" | "docs" | "music" | "audio" | "archives" | "spreadsheets" => {
            let f = filters::lookup(match kind {
                "spreadsheets" => "sheet",
                _ => kind,
            })?;
            filters::everything_term(&f)?
        }
        _ => return None,
    };
    let mut rest = tail.trim();
    for (phrase, dm) in [
        ("last week", "lastweek"),
        ("this week", "thisweek"),
        ("this month", "thismonth"),
        ("last month", "lastmonth"),
        ("today", "today"),
        ("yesterday", "yesterday"),
    ] {
        if let Some(prefix) = rest.strip_suffix(phrase)
            && (prefix.is_empty() || prefix.ends_with(' '))
        {
            term.push_str(&format!(" dm:{dm}"));
            rest = prefix.trim();
            break;
        }
    }
    if !rest.is_empty() {
        let (op, n) = rest.split_once(' ')?;
        let sign = match op {
            "over" | "above" => ">",
            "under" | "below" => "<",
            _ => return None,
        };
        let n = n.replace(' ', "");
        let (num, unit) = n.split_at(n.find(|ch: char| !ch.is_ascii_digit() && ch != '.')?);
        if !matches!(unit, "kb" | "mb" | "gb" | "tb" | "b") || !num.parse::<f64>().is_ok_and(|v| v.is_finite() && v > 0.) {
            return None;
        }
        term.push_str(&format!(" size:{sign}{n}"));
    }
    Some(term)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phrases_and_providers() {
        for (q, part) in [
            ("pdf last week", "dm:lastweek"),
            ("videos over 1gb", "size:>1gb"),
            ("images this month", "dm:thismonth"),
            ("screenshots yesterday", "dm:yesterday"),
            ("files under 20 MB today", "size:<20mb"),
        ] {
            assert!(natural(q).unwrap().contains(part), "{q}");
        }
        for q in ["images", "pdf file", "ext:pdf yesterday", "files over 1gb.exe", "pdfs today todo"] {
            assert!(natural(q).is_none());
        }
        let mut cfg = Tools::default();
        assert!(provider("gh a & b", &cfg).unwrap().subtitle.ends_with("a+%26+b"));
        cfg.providers.insert("gh".into(), "file:///{}".into());
        assert!(provider("gh hi", &cfg).is_none());
    }
}
