//! OCR through the `tesseract` command (installed separately: tesseract-ocr).
//! We keep our own tessdata folder: system language files are linked in, and
//! extra languages can be downloaded there without root.

use crate::capture::Image;
use crate::settings::{self, cache_dir, data_dir, which};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Word {
    pub block: u32,
    pub par: u32,
    pub line: u32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub conf: f32,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Para {
    pub text: String,
    /// Bounding box in the image's pixels (x, y, w, h).
    pub rect: (i32, i32, i32, i32),
}

pub fn available() -> bool {
    which("tesseract")
}

pub fn tessdata_dir() -> PathBuf {
    data_dir().join("tessdata")
}

/// Link the system's language files into our folder so one --tessdata-dir sees everything.
pub fn prepare_tessdata() {
    let dir = tessdata_dir();
    let _ = std::fs::create_dir_all(&dir);
    let mut sys_dirs: Vec<PathBuf> = vec!["/usr/share/tessdata".into(), "/usr/local/share/tessdata".into()];
    if let Ok(rd) = std::fs::read_dir("/usr/share/tesseract-ocr") {
        for e in rd.flatten() {
            sys_dirs.push(e.path().join("tessdata"));
        }
    }
    if let Ok(p) = std::env::var("TESSDATA_PREFIX") {
        sys_dirs.push(PathBuf::from(&p));
        sys_dirs.push(PathBuf::from(p).join("tessdata"));
    }
    for d in sys_dirs {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "traineddata") {
                if let Some(name) = p.file_name() {
                    let target = dir.join(name);
                    if std::fs::symlink_metadata(&target).is_err() {
                        let _ = std::os::unix::fs::symlink(&p, &target);
                    } else if std::fs::metadata(&target).is_err() {
                        // dangling link (package removed): replace it
                        let _ = std::fs::remove_file(&target);
                        let _ = std::os::unix::fs::symlink(&p, &target);
                    }
                }
            }
        }
    }
}

pub fn installed_langs() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(tessdata_dir())
        .map(|rd| {
            rd.flatten()
                .filter(|e| std::fs::metadata(e.path()).is_ok())
                .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".traineddata")).map(String::from))
                .filter(|n| n != "osd" && n != "equ")
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Which tesseract languages to use for the current settings.
pub fn choose_langs() -> String {
    let s = settings::get();
    let installed = installed_langs();
    let has = |c: &str| installed.iter().any(|i| i == c);
    if !s.ocr_langs.trim().is_empty() {
        let v: Vec<&str> = s.ocr_langs.split(['+', ',', ' ']).map(str::trim).filter(|c| has(c)).collect();
        if !v.is_empty() {
            return v.join("+");
        }
    }
    let mut v: Vec<String> = Vec::new();
    if let Some(t) = crate::langs::tesseract(&s.source_lang) {
        if has(t) {
            v.push(t.to_string());
        }
    }
    if v.is_empty() {
        // Automatic: every installed language except the target (max 3, best first).
        let target = crate::langs::tesseract(&s.target_lang).unwrap_or("");
        for l in installed.iter().filter(|l| l.as_str() != target && l.as_str() != "eng") {
            if v.len() < 3 {
                v.push(l.clone());
            }
        }
    }
    if has("eng") && !v.iter().any(|l| l == "eng") {
        v.push("eng".into());
    }
    if v.is_empty() {
        installed.first().cloned().unwrap_or_else(|| "eng".into())
    } else {
        v.join("+")
    }
}

/// OCR an image. Coordinates in the result are in the image's pixels.
pub fn run(img: &Image, langs: &str) -> Result<Vec<Word>, String> {
    if !available() {
        return Err("Tesseract is not installed. Install it with:  sudo apt install tesseract-ocr".into());
    }
    if img.w < 4 || img.h < 4 {
        return Ok(vec![]);
    }
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = cache_dir();
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join(format!("ocr-{}-{}.pgm", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let scale = img.write_for_ocr(&file).map_err(|e| format!("cannot write temp image: {e}"))?;
    let pixels = (img.w as f64 * img.h as f64 * (scale as f64).powi(2)) as u64;
    let out = run_tesseract(&file, langs, pixels);
    let _ = std::fs::remove_file(&file);
    let tsv = out?;
    let mut words = parse_tsv(&tsv);
    if scale != 1.0 {
        for w in words.iter_mut() {
            w.x = (w.x as f32 / scale) as i32;
            w.y = (w.y as f32 / scale) as i32;
            w.w = (w.w as f32 / scale).ceil() as i32;
            w.h = (w.h as f32 / scale).ceil() as i32;
        }
    }
    Ok(words)
}

/// OCR an image file as-is (used for PDF pages).
pub fn run_file(path: &std::path::Path, langs: &str) -> Result<Vec<Word>, String> {
    Ok(parse_tsv(&run_tesseract(path, langs, 4_000_000)?))
}

fn run_tesseract(file: &std::path::Path, langs: &str, pixels: u64) -> Result<String, String> {
    let mut cmd = Command::new("tesseract");
    cmd.arg(file)
        .arg("stdout")
        .args(["-l", langs, "--psm", "3", "--tessdata-dir"])
        .arg(tessdata_dir())
        .args(["-c", "tessedit_create_tsv=1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if pixels < 2_000_000 {
        cmd.env("OMP_THREAD_LIMIT", "1"); // threads only slow small images down
    }
    let mut child = cmd.spawn().map_err(|e| format!("cannot run tesseract: {e}"))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut o) = stdout {
            let _ = std::io::Read::read_to_string(&mut o, &mut s);
        }
        s
    });
    let err_reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut o) = stderr {
            let _ = std::io::Read::read_to_string(&mut o, &mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() > Duration::from_secs(90) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("OCR timed out".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => return Err(format!("tesseract: {e}")),
        }
    };
    let out = reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if !status.success() {
        let msg = err.lines().filter(|l| !l.trim().is_empty()).last().unwrap_or("failed").to_string();
        return Err(format!("tesseract: {msg}"));
    }
    Ok(out)
}

fn parse_tsv(tsv: &str) -> Vec<Word> {
    let mut words = Vec::new();
    for line in tsv.lines().skip(1) {
        let f: Vec<&str> = line.splitn(12, '\t').collect();
        if f.len() < 12 || f[0] != "5" {
            continue;
        }
        let text = f[11].trim();
        let conf: f32 = f[10].parse().unwrap_or(-1.0);
        if text.is_empty() || conf < 0.0 {
            continue;
        }
        let num = |i: usize| f[i].parse::<i32>().unwrap_or(0);
        words.push(Word {
            block: num(2) as u32,
            par: num(3) as u32,
            line: num(4) as u32,
            x: num(6),
            y: num(7),
            w: num(8),
            h: num(9),
            conf,
            text: text.to_string(),
        });
    }
    words
}

fn join_words(words: &[&Word]) -> String {
    let mut s = String::new();
    for w in words {
        if !s.is_empty() {
            let a = s.chars().last().unwrap_or(' ');
            let b = w.text.chars().next().unwrap_or(' ');
            if !(crate::langs::is_cjk(a) && crate::langs::is_cjk(b)) {
                s.push(' ');
            }
        }
        s.push_str(&w.text);
    }
    s
}

/// Group words into lines, then lines into paragraphs (tesseract's block/paragraph numbers).
pub fn paragraphs(words: &[Word]) -> Vec<Para> {
    let mut paras: Vec<Para> = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let (b, p) = (words[i].block, words[i].par);
        let mut j = i;
        while j < words.len() && words[j].block == b && words[j].par == p {
            j += 1;
        }
        let group = &words[i..j];
        let avg_conf = group.iter().map(|w| w.conf).sum::<f32>() / group.len() as f32;
        let mut text = String::new();
        let mut k = 0;
        while k < group.len() {
            let l = group[k].line;
            let mut m = k;
            while m < group.len() && group[m].line == l {
                m += 1;
            }
            let line_words: Vec<&Word> = group[k..m].iter().collect();
            let line = join_words(&line_words);
            if text.is_empty() {
                text = line;
            } else if text.ends_with('-')
                && text.chars().rev().nth(1).is_some_and(|c| c.is_alphabetic())
                && line.chars().next().is_some_and(|c| c.is_lowercase())
            {
                text.pop();
                text.push_str(&line);
            } else {
                let a = text.chars().last().unwrap_or(' ');
                let b = line.chars().next().unwrap_or(' ');
                if !(crate::langs::is_cjk(a) && crate::langs::is_cjk(b)) {
                    text.push(' ');
                }
                text.push_str(&line);
            }
            k = m;
        }
        let x0 = group.iter().map(|w| w.x).min().unwrap_or(0);
        let y0 = group.iter().map(|w| w.y).min().unwrap_or(0);
        let x1 = group.iter().map(|w| w.x + w.w).max().unwrap_or(0);
        let y1 = group.iter().map(|w| w.y + w.h).max().unwrap_or(0);
        let alnum = text.chars().filter(|c| c.is_alphanumeric()).count();
        // drop OCR noise: very low confidence or no letters at all
        if alnum > 0 && !(avg_conf < 30.0 && alnum < 4) {
            paras.push(Para { text, rect: (x0, y0, x1 - x0, y1 - y0) });
        }
        i = j;
    }
    let mut heights: Vec<i32> = words.iter().map(|w| w.h).filter(|h| *h > 0).collect();
    heights.sort_unstable();
    let line_h = heights.get(heights.len() / 2).copied().unwrap_or(16).max(6);
    merge_broken(paras, line_h)
}

/// Tesseract sometimes starts a new paragraph in the middle of a sentence. Re-join a paragraph
/// with the next one when it ends mid-sentence and the next continues right below in lowercase.
fn merge_broken(paras: Vec<Para>, line_h: i32) -> Vec<Para> {
    let mut out: Vec<Para> = Vec::with_capacity(paras.len());
    for p in paras {
        if let Some(last) = out.last_mut() {
            let ends = last.text.trim_end().ends_with(['.', '!', '?', ':', ';', '。', '！', '？', '"', '”', '»', ')']);
            let lower = p.text.chars().find(|c| c.is_alphabetic()).is_some_and(|c| c.is_lowercase());
            let gap = p.rect.1 - (last.rect.1 + last.rect.3);
            let aligned = (p.rect.0 - last.rect.0).abs() <= line_h * 2;
            if !ends && lower && gap > -line_h && gap < line_h * 3 / 2 && aligned {
                if last.text.ends_with('-') && last.text.chars().rev().nth(1).is_some_and(|c| c.is_alphabetic()) {
                    last.text.pop();
                } else {
                    last.text.push(' ');
                }
                last.text.push_str(&p.text);
                let x0 = last.rect.0.min(p.rect.0);
                let y0 = last.rect.1.min(p.rect.1);
                let x1 = (last.rect.0 + last.rect.2).max(p.rect.0 + p.rect.2);
                let y1 = (last.rect.1 + last.rect.3).max(p.rect.1 + p.rect.3);
                last.rect = (x0, y0, x1 - x0, y1 - y0);
                continue;
            }
        }
        out.push(p);
    }
    out
}

/// The text line nearest to point (x, y) and the word under it.
pub fn line_at(words: &[Word], x: i32, y: i32) -> Option<(String, String)> {
    let mut best: Option<(i64, (u32, u32, u32))> = None;
    for w in words {
        let dx = if x < w.x { w.x - x } else if x > w.x + w.w { x - w.x - w.w } else { 0 };
        let dy = if y < w.y { w.y - y } else if y > w.y + w.h { y - w.y - w.h } else { 0 };
        let d = (dy as i64) * 4 + dx as i64; // prefer the same line over the closest column
        if dy > 40 {
            continue;
        }
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, (w.block, w.par, w.line)));
        }
    }
    let (_, key) = best?;
    let line: Vec<&Word> = words.iter().filter(|w| (w.block, w.par, w.line) == key).collect();
    let word = line
        .iter()
        .min_by_key(|w| {
            if x < w.x {
                w.x - x
            } else if x > w.x + w.w {
                x - w.x - w.w
            } else {
                0
            }
        })
        .map(|w| w.text.trim_matches(|c: char| !c.is_alphanumeric()).to_string())
        .unwrap_or_default();
    Some((join_words(&line), word))
}

/// Download a language model (tessdata_fast, a few MB) into our tessdata folder.
pub fn download(code: &str) -> Result<(), String> {
    if !code.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || code.is_empty() {
        return Err("invalid language code".into());
    }
    let url = format!("https://github.com/tesseract-ocr/tessdata_fast/raw/main/{code}.traineddata");
    let resp = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(180))
        .build()
        .get(&url)
        .call()
        .map_err(|e| format!("download failed: {e}"))?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut resp.into_reader().take(80 * 1024 * 1024), &mut bytes)
        .map_err(|e| format!("download failed: {e}"))?;
    if bytes.len() < 10_000 {
        return Err("download failed: file too small".into());
    }
    let dir = tessdata_dir();
    let target = dir.join(format!("{code}.traineddata"));
    let _ = std::fs::remove_file(&target); // may be a link to a system file
    settings::write_atomic(&target, &bytes).map_err(|e| format!("cannot save: {e}"))
}

use std::io::Read as _;

#[cfg(test)]
mod tests {
    use super::*;

    const TSV: &str = "level\tpage_num\tblock_num\tpar_num\tline_num\tword_num\tleft\ttop\twidth\theight\tconf\ttext
1\t1\t0\t0\t0\t0\t0\t0\t900\t220\t-1\t
5\t1\t1\t1\t1\t1\t20\t25\t40\t14\t96\tThe
5\t1\t1\t1\t1\t2\t64\t25\t50\t14\t95\tquick
5\t1\t1\t1\t2\t1\t20\t50\t60\t14\t93\tinfor-
5\t1\t1\t1\t3\t1\t20\t75\t40\t14\t94\tmation
5\t1\t2\t1\t1\t1\t20\t120\t70\t14\t91\tSecond
5\t1\t2\t1\t1\t2\t95\t120\t40\t14\t90\tone.
";

    #[test]
    fn groups_words_into_paragraphs() {
        let w = parse_tsv(TSV);
        assert_eq!(w.len(), 6);
        let p = paragraphs(&w);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].text, "The quick information");
        assert_eq!(p[1].text, "Second one.");
    }

    #[test]
    fn rejoins_paragraph_split_mid_sentence() {
        let p = vec![
            Para { text: "Et comme je n'avais avec moi ni".into(), rect: (30, 100, 400, 16) },
            Para { text: "mécanicien, ni passagers.".into(), rect: (30, 124, 300, 16) },
            Para { text: "Chapitre trois".into(), rect: (30, 180, 120, 16) },
        ];
        let m = merge_broken(p, 16);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].text, "Et comme je n'avais avec moi ni mécanicien, ni passagers.");
        assert_eq!(m[0].rect, (30, 100, 400, 40));
    }

    #[test]
    fn finds_line_and_word_under_point() {
        let w = parse_tsv(TSV);
        let (line, word) = line_at(&w, 100, 128).unwrap();
        assert_eq!(line, "Second one.");
        assert_eq!(word, "one");
    }
}
