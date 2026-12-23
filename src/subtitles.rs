//! Subtitles: tracks of timed captions, one language each.
//!
//! Tracks are saved in the project, can be read from / written to SubRip
//! (`.srt`) and WebVTT (`.vtt`), which YouTube, VLC and every player read, and
//! are embedded in exported videos as selectable subtitle streams with their
//! language tag (MP4: mov_text, MKV: SubRip, WebM: WebVTT) or burned in.

use crate::model::{Id, new_id};
use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    /// Timeline seconds.
    pub start: f64,
    pub end: f64,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubStyle {
    /// Text height in project pixels.
    pub size: f32,
    pub color: [f32; 4],
    pub outline: f32,
    /// Background box (alpha 0 = none).
    pub box_color: [f32; 4],
    /// Vertical position of the text block (0 top … 1 bottom).
    pub pos_y: f32,
}

impl Default for SubStyle {
    fn default() -> Self {
        Self { size: 46.0, color: [1.0; 4], outline: 2.5, box_color: [0.0, 0.0, 0.0, 0.55], pos_y: 0.9 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SubtitleTrack {
    pub id: Id,
    /// Language tag: ISO 639-1 ("en") or a BCP-47 regional variant
    /// ("fr-CA", "en-GB"…), "und" when unknown.
    pub language: String,
    pub name: String,
    pub cues: Vec<Cue>,
    /// Draw the captions over the Monitor while editing.
    pub show: bool,
    /// Draw the captions into the picture (preview and export).
    pub burn_in: bool,
    /// Include as a selectable subtitle stream / sidecar file on export.
    pub export: bool,
    pub style: SubStyle,
    /// Track this one translates (its text is shown as a guide while editing).
    pub translated_from: Option<Id>,
}

impl Default for SubtitleTrack {
    fn default() -> Self {
        Self { id: new_id(), language: "en".into(), name: String::new(), cues: Vec::new(), show: true, burn_in: false, export: true, style: SubStyle::default(), translated_from: None }
    }
}

impl SubtitleTrack {
    pub fn new(language: &str) -> Self {
        Self { language: language.to_string(), ..Default::default() }
    }

    /// Display name: the user's name or the language.
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() { lang_name(&self.language) } else { self.name.clone() }
    }

    /// The cue shown at timeline time `t`.
    pub fn cue_at(&self, t: f64) -> Option<&Cue> {
        self.cues.iter().find(|c| t >= c.start && t < c.end)
    }

    /// A new track in `language` with the same timing as this one, to be
    /// translated cue by cue (the original text stays as a guide).
    pub fn translation(&self, language: &str) -> SubtitleTrack {
        SubtitleTrack {
            language: language.to_string(),
            cues: self.cues.iter().map(|c| Cue { start: c.start, end: c.end, text: String::new() }).collect(),
            style: self.style.clone(),
            translated_from: Some(self.id),
            show: false,
            ..Default::default()
        }
    }

    pub fn sort(&mut self) {
        self.cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    }

    /// Cues overlapping [start, end), shifted so `start` becomes 0.
    pub fn range(&self, start: f64, end: f64) -> Vec<Cue> {
        let mut v: Vec<Cue> = self
            .cues
            .iter()
            .filter(|c| c.end > start && c.start < end && !c.text.trim().is_empty())
            .map(|c| Cue { start: (c.start.max(start) - start), end: (c.end.min(end) - start), text: c.text.clone() })
            .filter(|c| c.end - c.start > 0.01)
            .collect();
        v.sort_by(|a, b| a.start.total_cmp(&b.start));
        v
    }
}

// ------------------------------------------------------------------ languages

/// (ISO 639-1, ISO 639-2/B as used by MP4 / MKV / FFmpeg, English name).
pub const LANGUAGES: &[(&str, &str, &str)] = &[
    ("en", "eng", "English"),
    ("fr", "fre", "French"),
    ("es", "spa", "Spanish"),
    ("de", "ger", "German"),
    ("it", "ita", "Italian"),
    ("pt", "por", "Portuguese"),
    ("nl", "dut", "Dutch"),
    ("ru", "rus", "Russian"),
    ("uk", "ukr", "Ukrainian"),
    ("pl", "pol", "Polish"),
    ("cs", "cze", "Czech"),
    ("sk", "slo", "Slovak"),
    ("sl", "slv", "Slovenian"),
    ("hr", "hrv", "Croatian"),
    ("sr", "srp", "Serbian"),
    ("bs", "bos", "Bosnian"),
    ("bg", "bul", "Bulgarian"),
    ("ro", "rum", "Romanian"),
    ("hu", "hun", "Hungarian"),
    ("el", "gre", "Greek"),
    ("tr", "tur", "Turkish"),
    ("sv", "swe", "Swedish"),
    ("no", "nor", "Norwegian"),
    ("da", "dan", "Danish"),
    ("fi", "fin", "Finnish"),
    ("is", "ice", "Icelandic"),
    ("et", "est", "Estonian"),
    ("lv", "lav", "Latvian"),
    ("lt", "lit", "Lithuanian"),
    ("ga", "gle", "Irish"),
    ("cy", "wel", "Welsh"),
    ("ca", "cat", "Catalan"),
    ("eu", "baq", "Basque"),
    ("gl", "glg", "Galician"),
    ("ar", "ara", "Arabic"),
    ("he", "heb", "Hebrew"),
    ("fa", "per", "Persian"),
    ("ur", "urd", "Urdu"),
    ("hi", "hin", "Hindi"),
    ("bn", "ben", "Bengali"),
    ("pa", "pan", "Punjabi"),
    ("ta", "tam", "Tamil"),
    ("te", "tel", "Telugu"),
    ("mr", "mar", "Marathi"),
    ("gu", "guj", "Gujarati"),
    ("kn", "kan", "Kannada"),
    ("ml", "mal", "Malayalam"),
    ("th", "tha", "Thai"),
    ("vi", "vie", "Vietnamese"),
    ("id", "ind", "Indonesian"),
    ("ms", "may", "Malay"),
    ("tl", "tgl", "Tagalog"),
    ("zh", "chi", "Chinese"),
    ("ja", "jpn", "Japanese"),
    ("ko", "kor", "Korean"),
    ("sw", "swa", "Swahili"),
    ("af", "afr", "Afrikaans"),
    ("am", "amh", "Amharic"),
    ("yo", "yor", "Yoruba"),
    ("ha", "hau", "Hausa"),
    ("az", "aze", "Azerbaijani"),
    ("kk", "kaz", "Kazakh"),
    ("uz", "uzb", "Uzbek"),
    ("hy", "arm", "Armenian"),
    ("ka", "geo", "Georgian"),
    ("mk", "mac", "Macedonian"),
    ("sq", "alb", "Albanian"),
    ("be", "bel", "Belarusian"),
    ("mn", "mon", "Mongolian"),
    ("ne", "nep", "Nepali"),
    ("si", "sin", "Sinhala"),
    ("km", "khm", "Khmer"),
    ("lo", "lao", "Lao"),
    ("my", "bur", "Burmese"),
    ("la", "lat", "Latin"),
    ("eo", "epo", "Esperanto"),
    ("und", "und", "Unknown language"),
];

/// Regional variants (BCP-47 tags), shown under their language.
pub const REGIONS: &[(&str, &str)] = &[
    ("en-US", "English (United States)"),
    ("en-GB", "English (United Kingdom)"),
    ("en-CA", "English (Canada)"),
    ("en-AU", "English (Australia)"),
    ("en-NZ", "English (New Zealand)"),
    ("en-IE", "English (Ireland)"),
    ("en-IN", "English (India)"),
    ("en-ZA", "English (South Africa)"),
    ("fr-FR", "French (France)"),
    ("fr-CA", "French (Canada)"),
    ("fr-BE", "French (Belgium)"),
    ("fr-CH", "French (Switzerland)"),
    ("es-ES", "Spanish (Spain)"),
    ("es-MX", "Spanish (Mexico)"),
    ("es-419", "Spanish (Latin America)"),
    ("es-AR", "Spanish (Argentina)"),
    ("es-CO", "Spanish (Colombia)"),
    ("es-US", "Spanish (United States)"),
    ("pt-PT", "Portuguese (Portugal)"),
    ("pt-BR", "Portuguese (Brazil)"),
    ("de-DE", "German (Germany)"),
    ("de-AT", "German (Austria)"),
    ("de-CH", "German (Switzerland)"),
    ("it-IT", "Italian (Italy)"),
    ("it-CH", "Italian (Switzerland)"),
    ("nl-NL", "Dutch (Netherlands)"),
    ("nl-BE", "Dutch (Belgium, Flemish)"),
    ("zh-CN", "Chinese (Simplified, China)"),
    ("zh-SG", "Chinese (Simplified, Singapore)"),
    ("zh-TW", "Chinese (Traditional, Taiwan)"),
    ("zh-HK", "Chinese (Traditional, Hong Kong)"),
    ("ar-SA", "Arabic (Saudi Arabia)"),
    ("ar-EG", "Arabic (Egypt)"),
    ("ar-MA", "Arabic (Morocco)"),
    ("sv-SE", "Swedish (Sweden)"),
    ("sv-FI", "Swedish (Finland)"),
    ("ko-KR", "Korean (South Korea)"),
    ("ja-JP", "Japanese (Japan)"),
    ("ru-RU", "Russian (Russia)"),
    ("hi-IN", "Hindi (India)"),
    ("bn-BD", "Bengali (Bangladesh)"),
    ("bn-IN", "Bengali (India)"),
    ("ta-IN", "Tamil (India)"),
    ("ta-LK", "Tamil (Sri Lanka)"),
    ("ms-MY", "Malay (Malaysia)"),
    ("sw-KE", "Swahili (Kenya)"),
    ("sw-TZ", "Swahili (Tanzania)"),
];

/// The language part of a tag: "fr-CA" → "fr".
pub fn base(code: &str) -> &str {
    code.split(['-', '_']).next().unwrap_or(code)
}

/// "fr_ca", "FR-ca" → "fr-CA"; unknown tags are returned trimmed.
pub fn normalize(code: &str) -> String {
    let c = code.trim().replace('_', "-");
    REGIONS
        .iter()
        .map(|r| r.0)
        .chain(LANGUAGES.iter().map(|l| l.0))
        .find(|k| k.eq_ignore_ascii_case(&c))
        .map(|k| k.to_string())
        // 3-letter codes ("fre", "eng") → 2-letter
        .or_else(|| LANGUAGES.iter().find(|l| l.1.eq_ignore_ascii_case(&c)).map(|l| l.0.to_string()))
        .unwrap_or(c)
}

/// Is this a tag we know (language or regional variant)?
pub fn is_known(code: &str) -> bool {
    REGIONS.iter().any(|r| r.0.eq_ignore_ascii_case(code)) || LANGUAGES.iter().any(|l| l.0.eq_ignore_ascii_case(code) || l.1.eq_ignore_ascii_case(code))
}

/// English name: "French (Canada)", "Japanese", or the tag itself.
pub fn lang_name(code: &str) -> String {
    if let Some(r) = REGIONS.iter().find(|r| r.0 == code) {
        return r.1.to_string();
    }
    if let Some(l) = LANGUAGES.iter().find(|l| l.0 == code) {
        return l.2.to_string();
    }
    match LANGUAGES.iter().find(|l| l.0 == base(code)) {
        Some(l) => format!("{} ({})", l.2, &code[base(code).len() + 1..]),
        None => code.to_string(),
    }
}

/// Three-letter code for container metadata (MP4 / MOV can't hold regions).
pub fn lang3(code: &str) -> &'static str {
    LANGUAGES.iter().find(|l| l.0 == base(code)).map(|l| l.1).unwrap_or("und")
}

/// Every language followed by its regional variants: (tag, name, is_region).
pub fn language_list() -> Vec<(&'static str, String, bool)> {
    let mut v = Vec::new();
    for (c, _, n) in LANGUAGES {
        v.push((*c, n.to_string(), false));
        for (rc, rn) in REGIONS.iter().filter(|r| base(r.0) == *c) {
            v.push((*rc, rn.to_string(), true));
        }
    }
    v
}

// ------------------------------------------------------------------ SRT / VTT

fn stamp(t: f64, sep: char) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    format!("{:02}:{:02}:{:02}{sep}{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

pub fn to_srt(cues: &[Cue]) -> String {
    let mut s = String::new();
    for (i, c) in cues.iter().enumerate() {
        s.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, stamp(c.start, ','), stamp(c.end, ','), c.text.trim()));
    }
    s
}

pub fn to_vtt(cues: &[Cue], language: &str) -> String {
    let mut s = format!("WEBVTT\nLanguage: {language}\n\n");
    for c in cues {
        // "-->" may not appear in a cue's text
        s.push_str(&format!("{} --> {}\n{}\n\n", stamp(c.start, '.'), stamp(c.end, '.'), c.text.trim().replace("-->", "→")));
    }
    s
}

/// "01:02:03,456", "01:02:03.456", "02:03.456" (VTT short form).
fn parse_stamp(s: &str) -> Option<f64> {
    let s = s.trim().replace(',', ".");
    let (hms, ms) = s.split_once('.').unwrap_or((&s, "0"));
    let parts: Vec<&str> = hms.split(':').collect();
    let (h, m, sec) = match parts.as_slice() {
        [h, m, s] => (h.trim().parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        [m, s] => (0.0, m.trim().parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    let frac: String = ms.chars().take_while(|c| c.is_ascii_digit()).collect();
    let f = if frac.is_empty() { 0.0 } else { frac.parse::<f64>().ok()? / 10f64.powi(frac.len() as i32) };
    Some(h * 3600.0 + m * 60.0 + sec + f)
}

/// Read SubRip or WebVTT text. Simple formatting tags are removed.
pub fn parse(text: &str) -> Result<Vec<Cue>> {
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    for block in text.split("\n\n") {
        let lines: Vec<&str> = block.lines().filter(|l| !l.trim().is_empty()).collect();
        let Some(ti) = lines.iter().position(|l| l.contains("-->")) else { continue };
        let (a, b) = lines[ti].split_once("-->").unwrap();
        // VTT cue settings follow the end time ("00:01.000 --> 00:02.000 align:start")
        let b = b.split_whitespace().next().unwrap_or("");
        let (Some(start), Some(end)) = (parse_stamp(a), parse_stamp(b)) else { continue };
        let body = lines[ti + 1..].join("\n");
        cues.push(Cue { start, end: end.max(start + 0.05), text: strip_tags(&body) });
    }
    if cues.is_empty() {
        bail!("no subtitles found (expected SubRip .srt or WebVTT .vtt)");
    }
    cues.sort_by(|a, b| a.start.total_cmp(&b.start));
    Ok(cues)
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for ch in s.chars() {
        match ch {
            '<' => depth += 1,
            '>' if depth > 0 => depth -= 1,
            '{' if s.contains("{\\") => depth += 1,
            '}' if depth > 0 => depth -= 1,
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ")
}

/// Break long lines (about `max` characters) for readability.
pub fn wrap(text: &str, max: usize) -> String {
    let mut out = Vec::new();
    for para in text.lines() {
        let mut line = String::new();
        for w in para.split_whitespace() {
            if !line.is_empty() && line.chars().count() + 1 + w.chars().count() > max {
                out.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(w);
        }
        out.push(line);
    }
    out.join("\n")
}

// ------------------------------------------------------------------ burn-in

/// Draw the cue at `t` of every burned-in track onto `img` (`scale` = output
/// px per project px).
pub fn burn(p: &crate::model::Project, img: &mut crate::img::Img, t: f64, scale: f32) {
    let ph = p.settings.height.max(1) as f32;
    // vertical spans (project px) already used, so languages burned at the
    // same place stack instead of overlapping
    let mut taken: Vec<(f32, f32)> = Vec::new();
    for tr in p.subtitles.iter().filter(|t| t.burn_in) {
        let Some(cue) = tr.cue_at(t) else { continue };
        let st = &tr.style;
        let text = wrap(&cue.text, 48);
        let h = text.lines().count().max(1) as f32 * st.size * 1.25 + st.size * 0.6;
        let mut cy = st.pos_y * ph;
        for _ in 0..16 {
            let Some(o) = taken.iter().find(|o| cy - h / 2.0 < o.1 - 0.5 && cy + h / 2.0 > o.0 + 0.5) else { break };
            cy = if st.pos_y > 0.5 { o.0 - h / 2.0 } else { o.1 + h / 2.0 };
        }
        taken.push((cy - h / 2.0, cy + h / 2.0));
        let td = crate::model::TitleData {
            text,
            size: st.size,
            color: st.color,
            outline_color: [0.0, 0.0, 0.0, if st.outline > 0.0 { 1.0 } else { 0.0 }],
            outline_width: st.outline,
            shadow: false,
            box_color: st.box_color,
            box_padding: st.size * 0.3,
            box_radius: st.size * 0.15,
            pos_x: 0.5,
            pos_y: cy / ph,
            align: crate::model::TextAlign::Center,
            animation: crate::model::TextAnimation::None,
            ..Default::default()
        };
        let anim = crate::text::TitleAnimState { scale: 1.0, alpha: 1.0, ..Default::default() };
        let layer = crate::text::render_title(&td, img.w, img.h, scale, &anim);
        crate::img::composite(img, &layer, crate::img::BlendMode::Normal, 1.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_and_vtt_round_trip() {
        let cues = vec![
            Cue { start: 1.5, end: 3.25, text: "Hello, world!".into() },
            Cue { start: 3661.001, end: 3662.0, text: "Two\nlines".into() },
        ];
        let srt = to_srt(&cues);
        assert!(srt.contains("00:00:01,500 --> 00:00:03,250"));
        assert!(srt.contains("01:01:01,001 --> 01:01:02,000"));
        assert_eq!(parse(&srt).unwrap(), cues);
        let vtt = to_vtt(&cues, "en");
        assert!(vtt.starts_with("WEBVTT"));
        assert_eq!(parse(&vtt).unwrap(), cues);
    }

    #[test]
    fn reads_real_world_files() {
        let vtt = "\u{feff}WEBVTT\r\nKind: captions\r\n\r\nNOTE hi\r\n\r\n00:01.000 --> 00:02.500 align:start position:0%\r\n<v Bob>Hi <b>there</b> &amp; you\r\n\r\n";
        let c = parse(vtt).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].start, c[0].end), (1.0, 2.5));
        assert_eq!(c[0].text, "Hi there & you");
        assert!(parse("nothing here").is_err());
    }

    #[test]
    fn ranges_shift_and_clip() {
        let tr = SubtitleTrack {
            cues: vec![Cue { start: 0.0, end: 2.0, text: "a".into() }, Cue { start: 5.0, end: 7.0, text: "b".into() }],
            ..Default::default()
        };
        let r = tr.range(1.0, 6.0);
        assert_eq!(r, vec![Cue { start: 0.0, end: 1.0, text: "a".into() }, Cue { start: 4.0, end: 5.0, text: "b".into() }]);
        assert_eq!(tr.cue_at(5.5).unwrap().text, "b");
        assert_eq!(lang3("fr"), "fre");
        assert_eq!(lang3("fr-CA"), "fre");
        assert_eq!(lang_name("fr-CA"), "French (Canada)");
        assert_eq!(lang_name("en-AU"), "English (Australia)");
        assert_eq!(lang_name("de-LU"), "German (LU)");
        assert_eq!(normalize("pt_br"), "pt-BR");
        assert_eq!(normalize("FRE"), "fr");
        let list = language_list();
        let en = list.iter().position(|l| l.0 == "en").unwrap();
        assert_eq!(list[en + 1].0, "en-US", "regions follow their language");
        assert_eq!(wrap("one two three four", 9), "one two\nthree\nfour");
    }
}
