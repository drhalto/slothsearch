//! Only enabled by a positive retention period. Never record a clipboard or content query.
use crate::util::{JsonFile, now_secs};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct Sample {
    at: u64,
    query: String,
    rank: Option<usize>,
    ms: u128,
    empty: bool,
}

pub enum Job {
    Prune(u64),
    Record { days: u64, query: String, rank: Option<usize>, ms: u128, empty: bool },
}

pub fn worker(error: impl Fn(String) + Send + 'static) -> std::sync::mpsc::Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for job in rx {
            let result = match job {
                Job::Prune(days) => prune(days),
                Job::Record { days, query, rank, ms, empty } => record(days, &query, rank, ms, empty),
            };
            if let Err(e) = result {
                error(e);
            }
        }
    });
    tx
}

fn path() -> std::path::PathBuf {
    crate::util::data_dir().join("diagnostics.json")
}
fn load(days: u64) -> (Vec<Sample>, JsonFile) {
    load_from(path(), days)
}
fn load_from(p: std::path::PathBuf, days: u64) -> (Vec<Sample>, JsonFile) {
    let (mut v, f) = JsonFile::load::<Vec<Sample>>(p);
    v.retain(|s| now_secs().saturating_sub(s.at) < days.min(365) * 86400);
    (v, f)
}
pub fn eligible(days: u64, q: &str) -> bool {
    days != 0 && q.len() <= 96 && q.trim().chars().count() >= 2 && !q.contains(['/', '\\', ':', '@', '=', '?'])
}
fn record(days: u64, q: &str, rank: Option<usize>, ms: u128, empty: bool) -> Result<(), String> {
    if !eligible(days, q) {
        return Ok(());
    }
    let (mut v, f) = load(days);
    v.push(Sample { query: q.trim().to_lowercase(), rank, ms, empty, at: now_secs() });
    let keep = v.len().saturating_sub(1000);
    f.save(&v.split_off(keep))
}
fn prune(days: u64) -> Result<(), String> {
    if !path().exists() {
        return Ok(());
    }
    let (v, f) = load(days);
    f.save(&v)
}
#[test]
fn private_queries_and_retention() {
    let dir = crate::util::data_dir().join("diagnostic-tests");
    // Use a dedicated path so an unrelated app test cannot prune this fixture.
    std::fs::create_dir_all(&dir).unwrap();
    assert!(!eligible(0, "editor"));
    assert!(!eligible(2, "/source code"));
    assert!(!eligible(2, "https://example.com"));
    assert!(eligible(2, "editor"));
    let samples = [
        Sample { at: 0, query: "expired".into(), rank: Some(2), ms: 16, empty: false },
        Sample { at: now_secs(), query: "new".into(), rank: Some(1), ms: 20, empty: false },
    ];
    let p = dir.join("sample.json");
    let (_, f) = JsonFile::load::<Vec<Sample>>(p.clone());
    f.save(&samples).unwrap();
    let (v, _) = load_from(p, 1);
    assert_eq!(v.len(), 1);
    assert_eq!(v[0].query, "new");
    std::fs::remove_dir_all(dir).unwrap();
}

pub fn report(days: u64) {
    if days == 0 {
        println!("Set diagnostics_days in settings to enable local search diagnostics.");
        return;
    }
    let (data, file) = load(days);
    if let Some(err) = file.error {
        println!("{err}");
        return;
    }
    let mut groups = std::collections::BTreeMap::new();
    for s in data {
        let (uses, skips, empty, max_ms) = groups.entry(s.query).or_insert((0, 0, 0, 0));
        *uses += 1;
        *skips += i32::from(s.rank.is_some_and(|i| i > 1));
        *empty += i32::from(s.empty);
        *max_ms = (*max_ms).max(s.ms);
    }
    println!("Uses   Skipped #1   Empty   Slowest   Query");
    for (q, (uses, skips, empty, ms)) in groups {
        if uses >= 2 || skips > 0 || empty > 0 || ms >= 250 {
            println!("{uses:4}   {skips:10}   {empty:5}   {ms:5}ms   {q}");
        }
    }
}
