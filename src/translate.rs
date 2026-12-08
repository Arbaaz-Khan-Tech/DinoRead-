//! Free translation engines (no API key): Google's public "gtx" endpoint, MyMemory,
//! and optionally a self-hosted LibreTranslate. Includes a persistent cache,
//! batching, chunking and retry with back-off.

use crate::settings::{self, cache_dir, read_json, write_atomic, Settings};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug)]
pub struct Opts {
    pub from: String,
    pub to: String,
    pub engine: String,
    pub libre_url: String,
    pub libre_key: String,
}

impl Opts {
    pub fn from_settings(s: &Settings) -> Opts {
        Opts {
            from: s.source_lang.clone(),
            to: s.target_lang.clone(),
            engine: s.engine.clone(),
            libre_url: s.libre_url.trim().trim_end_matches('/').to_string(),
            libre_key: s.libre_key.trim().to_string(),
        }
    }
    pub fn current() -> Opts {
        Opts::from_settings(&settings::get())
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Translation {
    pub text: String,
    pub detected: String,
    pub dict: Vec<(String, Vec<String>)>,
    #[serde(skip)]
    pub engine: String,
}

// ---------------------------------------------------------------- HTTP

fn agent() -> &'static ureq::Agent {
    static A: OnceLock<ureq::Agent> = OnceLock::new();
    A.get_or_init(|| {
        ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(8))
            .timeout(Duration::from_secs(30))
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) DinoReads/0.1")
            .build()
    })
}

/// Run a request with retry on rate limiting / server errors / network hiccups.
/// `waits` are the pauses between attempts (short for interactive lookups).
fn with_retry(waits: &[u64], mut call: impl FnMut() -> Result<ureq::Response, ureq::Error>) -> Result<String, String> {
    let mut last = String::new();
    for attempt in 0..=waits.len() {
        match call() {
            Ok(resp) => return resp.into_string().map_err(|e| format!("read error: {e}")),
            Err(ureq::Error::Status(code, _)) if code == 429 || code >= 500 => {
                last = format!("HTTP {code}{}", if code == 429 { " (rate limited)" } else { "" });
            }
            Err(ureq::Error::Status(code, resp)) => {
                let body = resp.into_string().unwrap_or_default();
                return Err(format!("HTTP {code} {}", body.chars().take(160).collect::<String>()));
            }
            Err(ureq::Error::Transport(t)) => {
                last = format!("network error: {t}");
                if attempt >= 1 {
                    return Err(last);
                }
            }
        }
        if attempt < waits.len() {
            std::thread::sleep(Duration::from_millis(waits[attempt]));
        }
    }
    Err(last)
}

// ---------------------------------------------------------------- cache

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    t: Translation,
    used: u64,
}

#[derive(Default)]
struct Cache {
    map: HashMap<String, Entry>,
    loaded: bool,
}

const CACHE_CAP: usize = 40_000;
static CLOCK: AtomicU64 = AtomicU64::new(1);
static DIRTY: AtomicBool = AtomicBool::new(false);

fn cache() -> &'static Mutex<Cache> {
    static C: OnceLock<Mutex<Cache>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Cache::default()))
}

fn cache_file() -> std::path::PathBuf {
    cache_dir().join("translations.json")
}

fn with_cache<R>(f: impl FnOnce(&mut Cache) -> R) -> R {
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    if !c.loaded {
        c.loaded = true;
        if settings::get().disk_cache {
            let v: Vec<(String, Entry)> = read_json(&cache_file());
            for (k, e) in v {
                CLOCK.fetch_max(e.used + 1, Ordering::Relaxed);
                c.map.insert(k, e);
            }
        }
    }
    f(&mut c)
}

fn key(text: &str, from: &str, to: &str) -> String {
    format!("{from}\u{1}{to}\u{1}{text}")
}

fn cache_get(text: &str, o: &Opts) -> Option<Translation> {
    with_cache(|c| {
        let e = c.map.get_mut(&key(text, &o.from, &o.to))?;
        e.used = CLOCK.fetch_add(1, Ordering::Relaxed);
        let mut t = e.t.clone();
        t.engine = "cache".into();
        Some(t)
    })
}

fn cache_put(text: &str, o: &Opts, t: &Translation) {
    // An echo of the input is usually a fallback engine giving up: don't remember it.
    if t.text.trim().is_empty() || (t.text.trim() == text.trim() && t.dict.is_empty()) {
        return;
    }
    with_cache(|c| {
        c.map.insert(key(text, &o.from, &o.to), Entry { t: t.clone(), used: CLOCK.fetch_add(1, Ordering::Relaxed) });
        if c.map.len() > CACHE_CAP {
            let mut v: Vec<(u64, String)> = c.map.iter().map(|(k, e)| (e.used, k.clone())).collect();
            v.sort_unstable();
            for (_, k) in v.into_iter().take(CACHE_CAP / 5) {
                c.map.remove(&k);
            }
        }
    });
    DIRTY.store(true, Ordering::Relaxed);
}

/// Persist the cache if it changed. Safe to call from any thread.
pub fn save_cache() {
    if !DIRTY.swap(false, Ordering::Relaxed) || !settings::get().disk_cache {
        return;
    }
    let data: Vec<(String, Entry)> = with_cache(|c| c.map.iter().map(|(k, e)| (k.clone(), e.clone())).collect());
    match serde_json::to_vec(&data) {
        Ok(b) => {
            if let Err(e) = write_atomic(&cache_file(), &b) {
                eprintln!("dinoreads: cannot save cache: {e}");
            }
        }
        Err(e) => eprintln!("dinoreads: cannot encode cache: {e}"),
    }
}

pub fn clear_cache() {
    with_cache(|c| c.map.clear());
    let _ = std::fs::remove_file(cache_file());
}

pub fn cache_len() -> usize {
    with_cache(|c| c.map.len())
}

// ---------------------------------------------------------------- engines

fn google(text: &str, from: &str, to: &str) -> Result<Translation, String> {
    let req = agent()
        .post("https://translate.googleapis.com/translate_a/single")
        .query("client", "gtx")
        .query("dj", "1")
        .query("dt", "t")
        .query("dt", "bd")
        .query("ie", "UTF-8")
        .query("oe", "UTF-8")
        .query("sl", from)
        .query("tl", to);
    let body = with_retry(&[500], || req.clone().send_form(&[("q", text)]))?;
    let v: Value = serde_json::from_str(&body).map_err(|e| format!("bad response: {e}"))?;
    let mut out = String::new();
    if let Some(sents) = v.get("sentences").and_then(|s| s.as_array()) {
        for s in sents {
            if let Some(t) = s.get("trans").and_then(|t| t.as_str()) {
                out.push_str(t);
            }
        }
    }
    if out.is_empty() && !text.trim().is_empty() {
        return Err("empty translation".into());
    }
    let mut dict = Vec::new();
    if let Some(d) = v.get("dict").and_then(|d| d.as_array()) {
        for e in d {
            let pos = e.get("pos").and_then(|p| p.as_str()).unwrap_or("").to_string();
            let terms: Vec<String> = e
                .get("terms")
                .and_then(|t| t.as_array())
                .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).take(8).collect())
                .unwrap_or_default();
            if !terms.is_empty() {
                dict.push((pos, terms));
            }
        }
    }
    Ok(Translation {
        text: out,
        detected: v.get("src").and_then(|s| s.as_str()).map(crate::langs::normalize).unwrap_or_default(),
        dict,
        engine: "google".into(),
    })
}

/// Translate many short texts in one request. Returns translations in order + detected language.
fn google_batch(texts: &[&str], from: &str, to: &str) -> Result<(Vec<String>, String), String> {
    let req = agent()
        .post("https://translate.googleapis.com/translate_a/t")
        .query("client", "gtx")
        .query("format", "text")
        .query("sl", from)
        .query("tl", to);
    let form: Vec<(&str, &str)> = texts.iter().map(|t| ("q", *t)).collect();
    let body = with_retry(&[700, 1800, 4000], || req.clone().send_form(&form))?;
    let v: Value = serde_json::from_str(&body).map_err(|e| format!("bad response: {e}"))?;
    let n = texts.len();
    let mut detected = String::new();
    let item = |x: &Value, det: &mut String| -> Option<String> {
        match x {
            Value::String(s) => Some(s.clone()),
            Value::Array(a) => {
                if let Some(l) = a.get(1).and_then(|l| l.as_str()) {
                    if det.is_empty() {
                        *det = crate::langs::normalize(l);
                    }
                }
                a.first().and_then(|t| t.as_str()).map(String::from)
            }
            _ => None,
        }
    };
    let out: Vec<String> = match &v {
        Value::String(s) if n == 1 => vec![s.clone()],
        Value::Array(a) if n == 1 && a.len() == 2 && a.iter().all(|x| x.is_string()) => {
            detected = a[1].as_str().map(crate::langs::normalize).unwrap_or_default();
            vec![a[0].as_str().unwrap_or("").to_string()]
        }
        Value::Array(a) if a.len() == n => {
            let mut r = Vec::with_capacity(n);
            for x in a {
                r.push(item(x, &mut detected).ok_or("unexpected batch item")?);
            }
            r
        }
        _ => return Err("unexpected batch response".into()),
    };
    Ok((out, detected))
}

fn mymemory_code(c: &str) -> &str {
    match c {
        "iw" => "he",
        "auto" => "Autodetect",
        c => c,
    }
}

fn mymemory(text: &str, from: &str, to: &str) -> Result<Translation, String> {
    // MyMemory limits a request to 500 bytes: translate sentence chunks.
    let mut out = String::new();
    for chunk in chunks(text, 450) {
        let pair = format!("{}|{}", mymemory_code(from), mymemory_code(to));
        let req = agent()
            .get("https://api.mymemory.translated.net/get")
            .query("q", &chunk)
            .query("langpair", &pair);
        let body = with_retry(&[800], || req.clone().call())?;
        let v: Value = serde_json::from_str(&body).map_err(|e| format!("bad response: {e}"))?;
        let status = v.get("responseStatus").map(|s| s.to_string()).unwrap_or_default();
        let t = v
            .pointer("/responseData/translatedText")
            .and_then(|t| t.as_str())
            .unwrap_or("")
            .to_string();
        if !(status == "200" || status == "\"200\"") || t.is_empty() {
            return Err(format!("MyMemory: {}", if t.is_empty() { status } else { t }));
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&t);
    }
    Ok(Translation { text: out, detected: String::new(), dict: vec![], engine: "mymemory".into() })
}

fn libre_code(c: &str) -> &str {
    match c {
        "zh-CN" => "zh",
        "zh-TW" => "zt",
        "iw" => "he",
        c => c,
    }
}

fn libre(text: &str, o: &Opts) -> Result<Translation, String> {
    if o.libre_url.is_empty() {
        return Err("LibreTranslate URL not set".into());
    }
    let mut body = serde_json::json!({
        "q": text, "source": libre_code(&o.from), "target": libre_code(&o.to), "format": "text"
    });
    if !o.libre_key.is_empty() {
        body["api_key"] = Value::String(o.libre_key.clone());
    }
    let payload = body.to_string();
    let url = format!("{}/translate", o.libre_url);
    let resp = with_retry(&[800], || agent().post(&url).set("Content-Type", "application/json").send_string(&payload))?;
    let v: Value = serde_json::from_str(&resp).map_err(|e| format!("bad response: {e}"))?;
    let t = v.get("translatedText").and_then(|t| t.as_str()).ok_or("LibreTranslate: no translatedText")?;
    Ok(Translation {
        text: t.to_string(),
        detected: v
            .pointer("/detectedLanguage/language")
            .and_then(|l| l.as_str())
            .map(crate::langs::normalize)
            .unwrap_or_default(),
        dict: vec![],
        engine: "libre".into(),
    })
}

fn engines(o: &Opts) -> Vec<&'static str> {
    match o.engine.as_str() {
        "google" => vec!["google"],
        "mymemory" => vec!["mymemory"],
        "libre" => vec!["libre"],
        _ => {
            let mut v = vec!["google", "mymemory"];
            if !o.libre_url.is_empty() {
                v.push("libre");
            }
            v
        }
    }
}

fn translate_chunk(text: &str, o: &Opts) -> Result<Translation, String> {
    let mut errors = Vec::new();
    for e in engines(o) {
        let r = match e {
            // Google has two public endpoints with separate rate limits: try both.
            "google" => google(text, &o.from, &o.to).or_else(|first| {
                google_batch(&[text], &o.from, &o.to)
                    .map(|(mut v, det)| Translation { text: v.pop().unwrap_or_default(), detected: det, dict: vec![], engine: "google".into() })
                    .map_err(|_| first)
            }),
            "mymemory" => mymemory(text, &o.from, &o.to),
            _ => libre(text, o),
        };
        match r {
            Ok(t) => return Ok(t),
            Err(err) => errors.push(format!("{e}: {err}")),
        }
    }
    Err(errors.join("; "))
}

/// Split text into pieces of at most `max` bytes, preferring paragraph, sentence, then word breaks.
pub fn chunks(text: &str, max: usize) -> Vec<String> {
    if text.len() <= max {
        return vec![text.to_string()];
    }
    let mut out = Vec::new();
    let mut rest = text;
    while rest.len() > max {
        let mut cut = max;
        while !rest.is_char_boundary(cut) {
            cut -= 1;
        }
        let window = &rest[..cut];
        let pos = ["\n\n", "\n", ". ", "。", "! ", "? ", "; ", ", ", " "]
            .iter()
            .filter_map(|sep| window.rfind(sep).map(|p| p + sep.len()))
            .find(|&p| p > max / 3)
            .unwrap_or(cut);
        out.push(rest[..pos].to_string());
        rest = &rest[pos..];
    }
    if !rest.trim().is_empty() {
        out.push(rest.to_string());
    }
    out
}

/// Translate one text (any length). Includes dictionary entries for short input.
pub fn translate(text: &str, o: &Opts) -> Result<Translation, String> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Translation::default());
    }
    if let Some(t) = cache_get(text, o) {
        return Ok(t);
    }
    let parts = chunks(text, 1800);
    let mut result = Translation::default();
    for (i, p) in parts.iter().enumerate() {
        let t = translate_chunk(p, o)?;
        if i == 0 {
            result.detected = t.detected.clone();
            result.dict = t.dict.clone();
            result.engine = t.engine.clone();
        } else {
            result.text.push(if p.starts_with('\n') { '\n' } else { ' ' });
        }
        result.text.push_str(t.text.trim_end());
    }
    cache_put(text, o, &result);
    Ok(result)
}

/// Translate a list of paragraphs, batching requests. Output has the same length as input,
/// plus the detected source language when the engine reported one.
pub fn translate_many(texts: &[String], o: &Opts) -> (Vec<Result<String, String>>, String) {
    let mut detected = String::new();
    let mut out: Vec<Option<Result<String, String>>> = vec![None; texts.len()];
    let mut todo: Vec<usize> = Vec::new();
    for (i, t) in texts.iter().enumerate() {
        let tt = t.trim();
        if tt.is_empty() {
            out[i] = Some(Ok(String::new()));
        } else if let Some(c) = cache_get(tt, o) {
            if detected.is_empty() {
                detected = c.detected.clone();
            }
            out[i] = Some(Ok(c.text));
        } else {
            todo.push(i);
        }
    }
    let use_google_batch = matches!(o.engine.as_str(), "auto" | "google");
    if use_google_batch {
        let mut batch: Vec<usize> = Vec::new();
        let mut size = 0usize;
        let mut flush = |batch: &mut Vec<usize>, out: &mut Vec<Option<Result<String, String>>>| {
            if batch.is_empty() {
                return;
            }
            let refs: Vec<&str> = batch.iter().map(|&i| texts[i].trim()).collect();
            if let Ok((res, det)) = google_batch(&refs, &o.from, &o.to) {
                if detected.is_empty() {
                    detected = det.clone();
                }
                for (k, &i) in batch.iter().enumerate() {
                    let tr = Translation { text: res[k].clone(), detected: det.clone(), dict: vec![], engine: "google".into() };
                    cache_put(texts[i].trim(), o, &tr);
                    out[i] = Some(Ok(tr.text));
                }
            }
            // On failure the items stay None and are retried one by one below.
            batch.clear();
        };
        for &i in &todo {
            let len = texts[i].len();
            if len > 3800 {
                continue; // long paragraphs go through the chunking path
            }
            if size + len > 3800 || batch.len() >= 40 {
                flush(&mut batch, &mut out);
                size = 0;
            }
            batch.push(i);
            size += len;
        }
        flush(&mut batch, &mut out);
    }
    for i in todo {
        if out[i].is_none() {
            out[i] = Some(translate(&texts[i], o).map(|t| {
                if detected.is_empty() {
                    detected = t.detected.clone();
                }
                t.text
            }));
        }
    }
    let out = out.into_iter().map(|r| r.unwrap_or_else(|| Err("not translated".into()))).collect();
    (out, detected)
}
