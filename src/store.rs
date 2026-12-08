//! Highlights, vocabulary and history, stored as JSON in ~/.local/share/dinoreads/.

use crate::settings::{data_dir, now, read_json, write_atomic};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::rc::Rc;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Highlight {
    pub id: u64,
    pub doc_key: String,
    pub doc_title: String,
    /// File path when the document can be reopened.
    pub doc_path: String,
    pub para: usize,
    /// "orig", "trans" or "para" (whole-paragraph bookmark)
    pub side: String,
    pub start: usize,
    pub end: usize,
    pub text: String,
    /// Translation of the paragraph (or of the selection) at the time it was saved.
    pub translation: String,
    pub color: String,
    pub note: String,
    pub created: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Vocab {
    pub id: u64,
    pub word: String,
    pub translation: String,
    pub from: String,
    pub to: String,
    pub context: String,
    pub created: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct History {
    pub text: String,
    pub translation: String,
    pub from: String,
    pub to: String,
    pub created: i64,
}

#[derive(Default)]
pub struct Store {
    pub highlights: Vec<Highlight>,
    pub vocab: Vec<Vocab>,
    pub history: Vec<History>,
}

fn path(name: &str) -> PathBuf {
    data_dir().join(name)
}

fn cell() -> &'static Mutex<Store> {
    static S: OnceLock<Mutex<Store>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(Store {
            highlights: read_json(&path("highlights.json")),
            vocab: read_json(&path("vocabulary.json")),
            history: read_json(&path("history.json")),
        })
    })
}

fn lock() -> MutexGuard<'static, Store> {
    cell().lock().unwrap_or_else(|e| e.into_inner())
}

pub fn new_id() -> u64 {
    static C: AtomicU64 = AtomicU64::new(0);
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    ms * 1000 + C.fetch_add(1, Ordering::Relaxed) % 1000
}

fn save<T: Serialize>(name: &str, v: &T) {
    match serde_json::to_vec_pretty(v) {
        Ok(b) => {
            if let Err(e) = write_atomic(&path(name), &b) {
                eprintln!("dinoreads: cannot save {name}: {e}");
            }
        }
        Err(e) => eprintln!("dinoreads: cannot encode {name}: {e}"),
    }
}

thread_local! {
    static LISTENERS: RefCell<Vec<Rc<dyn Fn()>>> = RefCell::new(Vec::new());
}

/// Register a callback (UI thread) run after any change.
pub fn on_change(f: impl Fn() + 'static) {
    LISTENERS.with(|l| l.borrow_mut().push(Rc::new(f)));
}

fn notify() {
    // Clone the list first so listeners may read the store or register more listeners.
    let list: Vec<Rc<dyn Fn()>> = LISTENERS.with(|l| l.borrow().clone());
    for f in list {
        f();
    }
}

// ---------- highlights ----------

pub fn highlights() -> Vec<Highlight> {
    lock().highlights.clone()
}

pub fn highlights_for(doc_key: &str) -> Vec<Highlight> {
    lock().highlights.iter().filter(|h| h.doc_key == doc_key).cloned().collect()
}

pub fn add_highlight(mut h: Highlight) -> u64 {
    h.id = new_id();
    h.created = now();
    let id = h.id;
    {
        let mut s = lock();
        s.highlights.push(h);
        save("highlights.json", &s.highlights);
    }
    notify();
    id
}

pub fn update_highlight(id: u64, f: impl FnOnce(&mut Highlight)) {
    {
        let mut s = lock();
        if let Some(h) = s.highlights.iter_mut().find(|h| h.id == id) {
            f(h);
        }
        save("highlights.json", &s.highlights);
    }
    notify();
}

pub fn remove_highlight(id: u64) {
    {
        let mut s = lock();
        s.highlights.retain(|h| h.id != id);
        save("highlights.json", &s.highlights);
    }
    notify();
}

// ---------- vocabulary ----------

pub fn vocab() -> Vec<Vocab> {
    lock().vocab.clone()
}

/// Returns false when the word was already saved for that language pair.
pub fn add_vocab(mut v: Vocab) -> bool {
    v.word = v.word.trim().to_string();
    if v.word.is_empty() {
        return false;
    }
    {
        let mut s = lock();
        if s.vocab.iter().any(|x| x.word.eq_ignore_ascii_case(&v.word) && x.to == v.to) {
            return false;
        }
        v.id = new_id();
        v.created = now();
        s.vocab.push(v);
        save("vocabulary.json", &s.vocab);
    }
    notify();
    true
}

pub fn remove_vocab(id: u64) {
    {
        let mut s = lock();
        s.vocab.retain(|v| v.id != id);
        save("vocabulary.json", &s.vocab);
    }
    notify();
}

// ---------- history ----------

pub fn history() -> Vec<History> {
    lock().history.clone()
}

pub fn add_history(text: &str, translation: &str, from: &str, to: &str) {
    let text = text.trim();
    if text.is_empty() || translation.trim().is_empty() {
        return;
    }
    {
        let mut s = lock();
        s.history.retain(|h| !(h.text == text && h.to == to));
        s.history.insert(
            0,
            History {
                text: text.chars().take(4000).collect(),
                translation: translation.chars().take(4000).collect(),
                from: from.into(),
                to: to.into(),
                created: now(),
            },
        );
        s.history.truncate(300);
        save("history.json", &s.history);
    }
    notify();
}

pub fn clear_history() {
    {
        let mut s = lock();
        s.history.clear();
        save("history.json", &s.history);
    }
    notify();
}
