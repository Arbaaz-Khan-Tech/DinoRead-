//! Language list (Google Translate codes) and mappings to Tesseract / speech codes.

/// (code, English name, tesseract traineddata name)
pub const LANGS: &[(&str, &str, &str)] = &[
    ("af", "Afrikaans", "afr"),
    ("sq", "Albanian", "sqi"),
    ("am", "Amharic", "amh"),
    ("ar", "Arabic", "ara"),
    ("hy", "Armenian", "hye"),
    ("az", "Azerbaijani", "aze"),
    ("eu", "Basque", "eus"),
    ("be", "Belarusian", "bel"),
    ("bn", "Bengali", "ben"),
    ("bs", "Bosnian", "bos"),
    ("bg", "Bulgarian", "bul"),
    ("ca", "Catalan", "cat"),
    ("zh-CN", "Chinese (Simplified)", "chi_sim"),
    ("zh-TW", "Chinese (Traditional)", "chi_tra"),
    ("hr", "Croatian", "hrv"),
    ("cs", "Czech", "ces"),
    ("da", "Danish", "dan"),
    ("nl", "Dutch", "nld"),
    ("en", "English", "eng"),
    ("eo", "Esperanto", "epo"),
    ("et", "Estonian", "est"),
    ("tl", "Filipino", "tgl"),
    ("fi", "Finnish", "fin"),
    ("fr", "French", "fra"),
    ("gl", "Galician", "glg"),
    ("ka", "Georgian", "kat"),
    ("de", "German", "deu"),
    ("el", "Greek", "ell"),
    ("gu", "Gujarati", "guj"),
    ("ht", "Haitian Creole", "hat"),
    ("iw", "Hebrew", "heb"),
    ("hi", "Hindi", "hin"),
    ("hu", "Hungarian", "hun"),
    ("is", "Icelandic", "isl"),
    ("id", "Indonesian", "ind"),
    ("ga", "Irish", "gle"),
    ("it", "Italian", "ita"),
    ("ja", "Japanese", "jpn"),
    ("kn", "Kannada", "kan"),
    ("kk", "Kazakh", "kaz"),
    ("km", "Khmer", "khm"),
    ("ko", "Korean", "kor"),
    ("ku", "Kurdish", "kmr"),
    ("ky", "Kyrgyz", "kir"),
    ("lo", "Lao", "lao"),
    ("la", "Latin", "lat"),
    ("lv", "Latvian", "lav"),
    ("lt", "Lithuanian", "lit"),
    ("mk", "Macedonian", "mkd"),
    ("ms", "Malay", "msa"),
    ("ml", "Malayalam", "mal"),
    ("mt", "Maltese", "mlt"),
    ("mr", "Marathi", "mar"),
    ("mn", "Mongolian", "mon"),
    ("my", "Myanmar (Burmese)", "mya"),
    ("ne", "Nepali", "nep"),
    ("no", "Norwegian", "nor"),
    ("fa", "Persian", "fas"),
    ("pl", "Polish", "pol"),
    ("pt", "Portuguese", "por"),
    ("pa", "Punjabi", "pan"),
    ("ro", "Romanian", "ron"),
    ("ru", "Russian", "rus"),
    ("sr", "Serbian", "srp"),
    ("si", "Sinhala", "sin"),
    ("sk", "Slovak", "slk"),
    ("sl", "Slovenian", "slv"),
    ("so", "Somali", ""),
    ("es", "Spanish", "spa"),
    ("sw", "Swahili", "swa"),
    ("sv", "Swedish", "swe"),
    ("ta", "Tamil", "tam"),
    ("te", "Telugu", "tel"),
    ("th", "Thai", "tha"),
    ("tr", "Turkish", "tur"),
    ("uk", "Ukrainian", "ukr"),
    ("ur", "Urdu", "urd"),
    ("uz", "Uzbek", "uzb"),
    ("vi", "Vietnamese", "vie"),
    ("cy", "Welsh", "cym"),
    ("yi", "Yiddish", "yid"),
    ("zu", "Zulu", ""),
];

pub fn name(code: &str) -> String {
    if code == "auto" {
        return "Detect language".into();
    }
    LANGS
        .iter()
        .find(|l| l.0.eq_ignore_ascii_case(code))
        .map(|l| l.1.to_string())
        .unwrap_or_else(|| code.to_string())
}

pub fn index_of(code: &str) -> Option<usize> {
    LANGS.iter().position(|l| l.0.eq_ignore_ascii_case(code))
}

/// Normalise codes returned by engines (e.g. "he" -> "iw", "zh" -> "zh-CN").
pub fn normalize(code: &str) -> String {
    match code {
        "he" => "iw".into(),
        "zh" | "zh-Hans" | "zh-cn" => "zh-CN".into(),
        "zh-Hant" | "zh-tw" => "zh-TW".into(),
        "fil" => "tl".into(),
        "nb" | "nn" => "no".into(),
        c => c.to_string(),
    }
}

pub fn tesseract(code: &str) -> Option<&'static str> {
    LANGS
        .iter()
        .find(|l| l.0.eq_ignore_ascii_case(code))
        .map(|l| l.2)
        .filter(|t| !t.is_empty())
}

/// All tesseract codes we know a name for: (tess code, language name)
pub fn tesseract_langs() -> Vec<(&'static str, &'static str)> {
    LANGS
        .iter()
        .filter(|l| !l.2.is_empty())
        .map(|l| (l.2, l.1))
        .collect()
}

/// Two-letter code for speech-dispatcher.
pub fn speech(code: &str) -> String {
    match code {
        "iw" => "he".into(),
        "zh-CN" | "zh-TW" => "zh".into(),
        "tl" => "fil".into(),
        c => c.split('-').next().unwrap_or(c).to_string(),
    }
}

pub fn is_cjk(c: char) -> bool {
    matches!(c as u32,
        0x3040..=0x30FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF |
        0xFF66..=0xFF9F | 0x20000..=0x2FA1F | 0x0E00..=0x0E7F /* Thai */ | 0x0E80..=0x0EFF /* Lao */ |
        0x1780..=0x17FF /* Khmer */ | 0x1000..=0x109F /* Myanmar */)
}
