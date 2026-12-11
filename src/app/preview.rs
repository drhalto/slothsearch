//! Only the selected row needs a preview. Skip obsolete work during rapid navigation
//! and keep just the last response, including failures, until the selection changes.
use std::io::Read;
use std::sync::mpsc::{Receiver, Sender, channel};

use crate::webpreview::{self, Source};

#[derive(Clone, PartialEq)]
pub(super) enum Request {
    Text(String, Option<u64>),
    Folder(String, Option<u64>),
    Page(Source, bool),
}

pub(super) enum Content {
    Lines(Vec<String>),
    Count(usize),
    Page(Source),
    Unavailable,
}

pub(super) struct Loader {
    requests: Sender<(u64, Request)>,
    replies: Receiver<(u64, Content)>,
    generation: u64,
    current: Option<Request>,
    result: Option<Content>,
}

impl Loader {
    pub fn new(ctx: eframe::egui::Context) -> Self {
        let (requests, rx) = channel::<(u64, Request)>();
        let (tx, replies) = channel();
        std::thread::spawn(move || {
            while let Ok(first) = rx.recv() {
                let (id, job) = rx.try_iter().last().unwrap_or(first);
                let result = read(job).unwrap_or(Content::Unavailable);
                if tx.send((id, result)).is_err() {
                    break;
                }
                ctx.request_repaint();
            }
        });
        Self { requests, replies, generation: 0, current: None, result: None }
    }

    pub fn clear(&mut self) {
        self.current = None;
        self.result = None;
        self.generation += 1;
    }

    pub fn get(&mut self, request: Request) -> Option<&Content> {
        if self.current.as_ref() != Some(&request) {
            self.clear();
            self.current = Some(request.clone());
            if self.requests.send((self.generation, request)).is_err() {
                self.result = Some(Content::Unavailable);
            }
        }
        self.result.as_ref()
    }

    pub fn poll(&mut self) {
        for (id, result) in self.replies.try_iter() {
            if id == self.generation {
                self.result = Some(result);
            }
        }
    }
}

fn read(request: Request) -> Option<Content> {
    match request {
        Request::Page(source, dark) => webpreview::render(&source, dark).map(Content::Page),
        Request::Folder(path, _) if crate::util::is_local_drive(&path) => Some(Content::Count(std::fs::read_dir(path).ok()?.take(1000).count())),
        Request::Text(path, _) if crate::util::is_local_drive(&path) => {
            let mut buf = [0; 4096];
            let n = std::fs::File::open(path).ok()?.read(&mut buf).ok()?;
            if n == 0 || buf[..n].contains(&0) {
                return None;
            }
            let text = String::from_utf8_lossy(&buf[..n]).replace('\t', "    ");
            Some(Content::Lines(text.lines().take(14).map(|l| l.chars().take(160).collect()).collect()))
        }
        _ => None,
    }
}
