//! Documents: turning text, files (PDF, DOCX, ODT, HTML, SRT, TXT...) and OCR output into paragraphs.

use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug)]
pub enum Source {
    Text,
    File(PathBuf),
    /// Screen region (x, y, w, h) in root-window pixels; can be re-captured (live mode).
    Region((i32, i32, i32, i32)),
    Image,
}

#[derive(Clone, Debug)]
pub struct Doc {
    pub key: String,
    pub title: String,
    pub source: Source,
    pub paras: Vec<String>,
    /// Where each paragraph is on screen (root-window pixels), for documents read from the screen.
    pub rects: Vec<Option<(i32, i32, i32, i32)>>,
}

fn hash(s: &str) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

pub fn from_text(title: &str, text: &str) -> Doc {
    Doc {
        key: format!("text:{}", hash(text)),
        title: title.to_string(),
        source: Source::Text,
        paras: split_paragraphs(text),
        rects: Vec::new(),
    }
}

/// Split long paragraphs so each stays fast to translate and readable side by side.
fn limit(p: String, out: &mut Vec<String>) {
    for c in crate::translate::chunks(&p, 2400) {
        let c = c.trim();
        if !c.is_empty() {
            out.push(c.to_string());
        }
    }
}

fn ends_sentence(l: &str) -> bool {
    l.trim_end().ends_with(['.', '!', '?', ':', ';', '。', '！', '？', '"', '”', '»', ')'])
}

/// Blank lines separate paragraphs. Inside a block, hard-wrapped prose is re-joined,
/// while short lines (lists, UI text, verses) stay separate.
pub fn split_paragraphs(text: &str) -> Vec<String> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n").replace('\u{c}', "\n\n");
    let mut out = Vec::new();
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        let avg = lines.iter().map(|l| l.chars().count()).sum::<usize>() / lines.len();
        let widest = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0);
        let wrapped = lines.len() > 1 && avg >= 45;
        if wrapped {
            let mut cur = String::new();
            for l in &lines {
                if cur.is_empty() {
                    cur.push_str(l);
                } else if cur.ends_with('-') && l.chars().next().is_some_and(|c| c.is_lowercase()) {
                    cur.pop();
                    cur.push_str(l);
                } else {
                    let a = cur.chars().last().unwrap_or(' ');
                    let b = l.chars().next().unwrap_or(' ');
                    if !(crate::langs::is_cjk(a) && crate::langs::is_cjk(b)) {
                        cur.push(' ');
                    }
                    cur.push_str(l);
                }
                // a line that ends a sentence well before the wrap width closes the paragraph
                if ends_sentence(l) && l.chars().count() * 5 < widest * 4 {
                    limit(std::mem::take(&mut cur), &mut out);
                }
            }
            if !cur.is_empty() {
                limit(cur, &mut out);
            }
        } else {
            for l in lines {
                limit(l.to_string(), &mut out);
            }
        }
    }
    out
}

/// `origin` = screen position of the OCR'd image, used to map paragraphs back onto the screen.
pub fn from_ocr(title: &str, paras: Vec<crate::ocr::Para>, source: Source, origin: Option<(i32, i32)>) -> Doc {
    let rects = paras
        .iter()
        .map(|p| origin.map(|(ox, oy)| (ox + p.rect.0, oy + p.rect.1, p.rect.2, p.rect.3)))
        .collect();
    Doc {
        key: format!("ocr:{}", crate::store::new_id()),
        title: title.to_string(),
        source,
        paras: paras.into_iter().map(|p| p.text).collect(),
        rects,
    }
}

fn run(cmd: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .output()
        .map_err(|e| format!("cannot run {cmd}: {e} (is it installed?)"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{cmd} failed: {}", err.lines().last().unwrap_or("")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Load a file. `progress` gets (done, total) for slow operations (OCR of scanned PDFs).
pub fn load_file(path: &Path, progress: &dyn Fn(usize, usize)) -> Result<Doc, String> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    let title = path.file_name().and_then(|n| n.to_str()).unwrap_or("Document").to_string();
    let p = path.as_os_str();
    let paras = match ext.as_str() {
        "pdf" => {
            let blocks = pdf_blocks(path).unwrap_or_default();
            let letters: usize = blocks.iter().map(|b| b.chars().filter(|c| c.is_alphabetic()).count()).sum();
            if letters >= 40 {
                blocks
            } else {
                let text = run("pdftotext", &[std::ffi::OsStr::new("-enc"), "UTF-8".as_ref(), p, "-".as_ref()])?;
                if text.chars().filter(|c| c.is_alphabetic()).count() >= 40 {
                    split_paragraphs(&text)
                } else {
                    ocr_pdf(path, progress)?
                }
            }
        }
        "docx" => office(path, "word/document.xml", &["</w:p>"])?,
        "odt" => office(path, "content.xml", &["</text:p>", "</text:h>"])?,
        "html" | "htm" | "xhtml" => split_html(&read_text(path)?),
        "srt" | "vtt" => subtitles(&read_text(path)?),
        "png" | "jpg" | "jpeg" | "webp" | "bmp" | "tif" | "tiff" | "gif" => {
            let img = crate::capture::Image::from_file(path).ok_or("cannot read image")?;
            let words = crate::ocr::run(&img, &crate::ocr::choose_langs())?;
            crate::ocr::paragraphs(&words).into_iter().map(|p| p.text).collect()
        }
        _ => split_paragraphs(&read_text(path)?),
    };
    if paras.is_empty() {
        return Err("No text found in this file.".into());
    }
    let canon = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    Ok(Doc { key: format!("file:{}", canon.display()), title, source: Source::File(canon), paras, rects: Vec::new() })
}

/// Join words or lines: no space between CJK characters, re-join hyphenated words.
fn join_pieces(pieces: &[String]) -> String {
    let mut s = String::new();
    for p in pieces {
        let p = p.trim();
        if p.is_empty() {
            continue;
        }
        if s.is_empty() {
            s.push_str(p);
            continue;
        }
        let a = s.chars().last().unwrap_or(' ');
        let b = p.chars().next().unwrap_or(' ');
        if a == '-' && s.chars().rev().nth(1).is_some_and(|c| c.is_alphabetic()) && b.is_lowercase() {
            s.pop();
        } else if !(crate::langs::is_cjk(a) && crate::langs::is_cjk(b)) {
            s.push(' ');
        }
        s.push_str(p);
    }
    s
}

/// Paragraphs from Poppler's layout analysis (one <block> = one paragraph).
fn pdf_blocks(path: &Path) -> Result<Vec<String>, String> {
    let html = run("pdftotext", &["-enc".as_ref(), "UTF-8".as_ref(), "-bbox-layout".as_ref(), path.as_os_str(), "-".as_ref()])?;
    let mut out = Vec::new();
    for block in html.split("<block").skip(1) {
        let block = block.split("</block>").next().unwrap_or("");
        let mut lines = Vec::new();
        for line in block.split("<line").skip(1) {
            let words: Vec<String> = line
                .split("<word")
                .skip(1)
                .filter_map(|w| {
                    let s = w.find('>')?;
                    let e = w.find("</word>")?;
                    (e > s).then(|| decode_entities(&w[s + 1..e]))
                })
                .collect();
            if !words.is_empty() {
                lines.push(join_pieces(&words));
            }
        }
        let text = join_pieces(&lines);
        if !text.trim().is_empty() {
            limit(text, &mut out);
        }
    }
    Ok(out)
}

fn read_text(path: &Path) -> Result<String, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    if meta.len() > 60 * 1024 * 1024 {
        return Err("File is too large (over 60 MB).".into());
    }
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn ocr_pdf(path: &Path, progress: &dyn Fn(usize, usize)) -> Result<Vec<String>, String> {
    if !crate::ocr::available() {
        return Err("This PDF is scanned (no text layer). Install tesseract-ocr to read it.".into());
    }
    let info = run("pdfinfo", &[path.as_os_str()]).unwrap_or_default();
    let pages: usize = info
        .lines()
        .find(|l| l.starts_with("Pages:"))
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|n| n.parse().ok())
        .unwrap_or(1);
    let pages = pages.min(300);
    let dir = crate::settings::cache_dir().join(format!("pdf-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let langs = crate::ocr::choose_langs();
    let mut out = Vec::new();
    for page in 1..=pages {
        progress(page - 1, pages);
        let prefix = dir.join("page");
        let n = page.to_string();
        run(
            "pdftoppm",
            &["-r".as_ref(), "200".as_ref(), "-gray".as_ref(), "-png".as_ref(), "-singlefile".as_ref(), "-f".as_ref(), n.as_ref(), "-l".as_ref(), n.as_ref(), path.as_os_str(), prefix.as_os_str()],
        )?;
        let png = dir.join("page.png");
        let words = crate::ocr::run_file(&png, &langs);
        let _ = std::fs::remove_file(&png);
        for p in crate::ocr::paragraphs(&words?) {
            out.push(p.text);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    progress(pages, pages);
    Ok(out)
}

fn office(path: &Path, inner: &str, para_end: &[&str]) -> Result<Vec<String>, String> {
    let xml = run("unzip", &["-p".as_ref(), path.as_os_str(), inner.as_ref()])?;
    let mut s = xml;
    for tag in para_end {
        s = s.replace(tag, "\n\n");
    }
    s = s.replace("<w:tab/>", "\t").replace("<text:tab/>", "\t").replace("<w:br/>", "\n").replace("<text:line-break/>", "\n");
    let text = decode_entities(&strip_tags(&s));
    Ok(text.split("\n\n").map(|p| p.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|p| !p.is_empty()).collect())
}

fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|&e| e <= 10);
        let Some(end) = end else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let ent = &rest[1..end];
        let ch = match ent {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            "eacute" => Some('é'),
            "egrave" => Some('è'),
            "ecirc" => Some('ê'),
            "agrave" => Some('à'),
            "acirc" => Some('â'),
            "aacute" => Some('á'),
            "iacute" => Some('í'),
            "oacute" => Some('ó'),
            "uacute" => Some('ú'),
            "ccedil" => Some('ç'),
            "ntilde" => Some('ñ'),
            "auml" => Some('ä'),
            "ouml" => Some('ö'),
            "uuml" => Some('ü'),
            "Auml" => Some('Ä'),
            "Ouml" => Some('Ö'),
            "Uuml" => Some('Ü'),
            "szlig" => Some('ß'),
            "hellip" => Some('…'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "laquo" => Some('«'),
            "raquo" => Some('»'),
            "lsquo" => Some('‘'),
            "rsquo" => Some('’'),
            "ldquo" => Some('“'),
            "rdquo" => Some('”'),
            "euro" => Some('€'),
            "copy" => Some('©'),
            e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match ch {
            Some(c) => {
                out.push(c);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn split_html(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    // drop script/style/head content
    let mut s = String::with_capacity(html.len());
    let mut i = 0;
    while i < html.len() {
        let rest = &lower[i..];
        let skip = ["<script", "<style", "<head", "<noscript", "<svg"].iter().find(|t| rest.starts_with(**t)).copied();
        if let Some(t) = skip {
            let close = format!("</{}", &t[1..]);
            match rest.find(&close) {
                Some(e) => {
                    // skip past the closing tag's '>'
                    let after = e + close.len();
                    i += after + rest[after..].find('>').map(|g| g + 1).unwrap_or(0);
                    continue;
                }
                None => break,
            }
        }
        let c = html[i..].chars().next().unwrap_or(' ');
        s.push(c);
        i += c.len_utf8();
    }
    let mut marked = String::with_capacity(s.len());
    let low = s.to_ascii_lowercase();
    let mut j = 0;
    let blocks = ["<p", "</p", "<div", "</div", "<br", "<li", "<h1", "<h2", "<h3", "<h4", "<h5", "<h6", "<tr", "<blockquote", "<section", "<article", "<pre", "<td"];
    while j < s.len() {
        if blocks.iter().any(|b| low[j..].starts_with(b)) {
            marked.push_str("\n\n");
        }
        let c = s[j..].chars().next().unwrap_or(' ');
        marked.push(c);
        j += c.len_utf8();
    }
    let text = decode_entities(&strip_tags(&marked));
    text.split("\n\n")
        .map(|p| p.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|p| !p.is_empty())
        .collect()
}

fn subtitles(s: &str) -> Vec<String> {
    let s = s.replace("\r\n", "\n");
    let mut out = Vec::new();
    for cue in s.split("\n\n") {
        let text: Vec<&str> = cue
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.contains("-->") && l.parse::<u64>().is_err() && *l != "WEBVTT")
            .collect();
        if !text.is_empty() {
            out.push(strip_tags(&text.join(" ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_lines_separate_paragraphs() {
        let p = split_paragraphs("Titre\n\nPremier paragraphe.\n\nDeuxième paragraphe.");
        assert_eq!(p, vec!["Titre", "Premier paragraphe.", "Deuxième paragraphe."]);
    }

    #[test]
    fn hard_wrapped_prose_is_joined_and_dehyphenated() {
        let t = "Die Stadt liegt am Ufer eines großen Flusses und jeden Morgen gehen die\nMenschen zum Markt, um frisches Brot und Gemüse zu kau-\nfen, bevor die Sonne aufgeht und es heiß wird in der Stadt am Fluss.\nKurz.\nIm Sommer ist das Wetter warm und sonnig, und viele Touristen besuchen die\nalte Kirche und das Museum im Zentrum der schönen alten Stadt am Fluss.";
        let p = split_paragraphs(t);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].contains("kaufen, bevor"));
        assert!(p[0].ends_with("Kurz."));
    }

    #[test]
    fn short_lines_stay_separate() {
        let p = split_paragraphs("Fichier\nÉdition\nAffichage");
        assert_eq!(p.len(), 3);
    }

    #[test]
    fn cjk_lines_join_without_spaces() {
        assert_eq!(join_pieces(&["今日は".into(), "いい天気".into()]), "今日はいい天気");
        assert_eq!(join_pieces(&["infor-".into(), "mation".into()]), "information");
    }

    #[test]
    fn html_and_entities() {
        let p = split_html("<html><head><style>p{}</style></head><body><p>Caf&eacute; &amp; th&#233;</p><script>x()</script><p>Deux</p></body>");
        assert_eq!(p, vec!["Café & thé", "Deux"]);
    }

    #[test]
    fn subtitles_drop_numbers_and_times() {
        let p = subtitles("1\n00:00:01,000 --> 00:00:02,000\nBonjour <i>tout</i> le monde\n\n2\n00:00:03,000 --> 00:00:04,000\nÇa va ?");
        assert_eq!(p, vec!["Bonjour tout le monde", "Ça va ?"]);
    }
}
