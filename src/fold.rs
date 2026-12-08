//! Case- and accent-insensitive search ("cafe" finds "Café") with offsets mapped
//! back to the original text.

use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, Default)]
pub struct Folded {
    pub s: String,
    /// For each byte of `s`: byte range of the source character in the original text.
    map: Vec<(u32, u32)>,
}

pub fn fold_str(text: &str) -> String {
    fold(text).s
}

pub fn fold(text: &str) -> Folded {
    let mut s = String::with_capacity(text.len());
    let mut map = Vec::with_capacity(text.len());
    let mut buf = [0u8; 4];
    for (i, ch) in text.char_indices() {
        let range = (i as u32, (i + ch.len_utf8()) as u32);
        for d in std::iter::once(ch).nfd().filter(|c| !is_combining_mark(*c)) {
            for l in d.to_lowercase() {
                let l = match l {
                    '\u{2019}' | '\u{2018}' => '\'',
                    '\u{201c}' | '\u{201d}' | '«' | '»' => '"',
                    c if c.is_whitespace() => ' ',
                    c => c,
                };
                let enc = l.encode_utf8(&mut buf);
                s.push_str(enc);
                for _ in 0..enc.len() {
                    map.push(range);
                }
            }
        }
    }
    Folded { s, map }
}

impl Folded {
    /// All matches of an already-folded needle, as byte ranges in the original text.
    pub fn find_all(&self, needle: &str) -> Vec<(usize, usize)> {
        let mut out = Vec::new();
        if needle.is_empty() {
            return out;
        }
        let mut from = 0;
        while let Some(p) = self.s[from..].find(needle) {
            let a = from + p;
            let b = a + needle.len();
            let start = self.map[a].0 as usize;
            let end = self.map[b - 1].1 as usize;
            if out.last().is_none_or(|&(_, e)| start >= e) {
                out.push((start, end));
            }
            from = b;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accents_and_case() {
        let t = "Le Café de l'Été, CAFÉ!";
        let f = fold(t);
        let m = f.find_all(&fold_str("cafe"));
        assert_eq!(m.len(), 2);
        assert_eq!(&t[m[0].0..m[0].1], "Café");
        assert_eq!(&t[m[1].0..m[1].1], "CAFÉ");
        let m = f.find_all(&fold_str("ete"));
        assert_eq!(&t[m[0].0..m[0].1], "Été");
    }
}
