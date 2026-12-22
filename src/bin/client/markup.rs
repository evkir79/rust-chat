//! Emoji-snarveier, enkel markdown og linjebryting.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use rust_chat::protocol::NEWLINE;
use serde_json::Value;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::theme::Theme;

pub use rust_chat::commands::emojify;

/// Fjerner styretegn (og dermed ANSI-koder) og tegn som snur leseretningen, så tekst
/// fra andre aldri kan styre terminalen. Linjeskift blir til [`NEWLINE`].
pub fn clean(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' => Some(NEWLINE),
            '\t' => Some(' '),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// [`clean`] på alle tekster i en hendelse.
pub fn clean_value(value: &mut Value) {
    match value {
        Value::String(s) => {
            if s.chars()
                .any(|c| c.is_control() || ('\u{202a}'..='\u{2069}').contains(&c))
            {
                *s = clean(s);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(clean_value),
        Value::Object(map) => map.values_mut().for_each(clean_value),
        _ => {}
    }
}

/// `||skjult||` blir til en skravert flate, eller bare teksten når `reveal` er satt.
/// Markører inne i `` `kode` `` står som de er.
pub fn spoilers(text: &str, reveal: bool) -> String {
    if !text.contains("||") {
        return text.to_string();
    }
    let mut out = String::new();
    let mut rest = text;
    let mut code = false;
    while let Some(c) = rest.chars().next() {
        if !code
            && let Some(inner) = rest.strip_prefix("||")
            && let Some(end) = inner.find("||").filter(|e| *e > 0)
        {
            let hidden = &inner[..end];
            if reveal {
                out.push_str(hidden);
            } else {
                out.extend(hidden.chars().map(mask));
            }
            rest = &inner[end + 2..];
            continue;
        }
        code ^= c == '`';
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn mask(c: char) -> char {
    if c == ' ' || c == NEWLINE { c } else { '▒' }
}

/// Sitatet serveren sender er avkortet, så en spoiler kan mangle slutten. Da skjules
/// resten av det.
pub fn quote_spoilers(text: &str) -> String {
    let hidden = spoilers(text, false);
    match hidden.split_once("||") {
        Some((before, after)) => format!("{before}{}", after.chars().map(mask).collect::<String>()),
        None => hidden,
    }
}

/// Sjekker om teksten nevner `name` med `@name`, uten hensyn til store og små bokstaver.
pub fn mentions(text: &str, name: &str) -> bool {
    let needle = format!("@{}", name.to_lowercase());
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '@' || c == '-' || c == '_'))
        .any(|w| w == needle)
}

/// Gjør `**fet**`, `*kursiv*`, `` `kode` ``, lenker og `@nevninger` om til stilte biter.
/// En markør gjelder bare hvis den har en partner senere i teksten.
pub fn render(text: &str, base: Style, theme: &Theme, me: Option<&str>) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let closes = |from: usize, marker: &[char]| -> bool {
        (from..chars.len()).any(|j| chars[j..].starts_with(marker))
    };
    let mut out = Vec::new();
    let mut buf = String::new();
    let (mut bold, mut italic, mut code) = (false, false, false);
    let mut i = 0;

    while i < chars.len() {
        let style_now = |bold: bool, italic: bool, code: bool| {
            let mut s = base;
            if bold {
                s = s.add_modifier(Modifier::BOLD);
            }
            if italic {
                s = s.add_modifier(Modifier::ITALIC);
            }
            if code {
                s = s.fg(theme.accent);
            }
            s
        };
        let c = chars[i];
        let toggle = if c == '`' && (code || closes(i + 1, &['`'])) {
            Some(1)
        } else if !code
            && c == '*'
            && chars.get(i + 1) == Some(&'*')
            && (bold || closes(i + 2, &['*', '*']))
        {
            Some(2)
        } else if !code && c == '*' && (italic || closes(i + 1, &['*'])) {
            Some(3)
        } else {
            None
        };
        match toggle {
            Some(kind) => {
                flush(
                    &mut buf,
                    &mut out,
                    style_now(bold, italic, code),
                    code,
                    theme,
                    me,
                );
                match kind {
                    1 => code = !code,
                    2 => bold = !bold,
                    _ => italic = !italic,
                }
                i += if kind == 2 { 2 } else { 1 };
            }
            None => {
                buf.push(c);
                i += 1;
            }
        }
    }
    let mut s = base;
    if bold {
        s = s.add_modifier(Modifier::BOLD);
    }
    flush(&mut buf, &mut out, s, code, theme, me);
    out
}

/// Legger ut teksten i `buf` som biter, med lenker og nevninger markert.
fn flush(
    buf: &mut String,
    out: &mut Vec<Span<'static>>,
    style: Style,
    code: bool,
    theme: &Theme,
    me: Option<&str>,
) {
    if buf.is_empty() {
        return;
    }
    if code {
        out.push(Span::styled(std::mem::take(buf), style.fg(theme.accent)));
        return;
    }
    for word in buf.split_inclusive(char::is_whitespace) {
        let bare = word.trim_end();
        let s = if bare.starts_with("http://") || bare.starts_with("https://") {
            style.fg(theme.accent).add_modifier(Modifier::UNDERLINED)
        } else if let Some(name) = bare.strip_prefix('@') {
            let name = name.trim_end_matches(|c: char| !c.is_alphanumeric());
            if me.is_some_and(|me| me.eq_ignore_ascii_case(name)) {
                style
                    .fg(theme.accent)
                    .bg(theme.mention)
                    .add_modifier(Modifier::BOLD)
            } else {
                style.add_modifier(Modifier::BOLD)
            }
        } else {
            style
        };
        out.push(Span::styled(word.to_string(), s));
    }
    buf.clear();
}

/// Bryter biter over flere linjer på ordgrenser. Linje 2 og utover rykkes inn `indent` kolonner.
pub fn wrap(spans: Vec<Span<'static>>, width: usize, indent: usize) -> Vec<Line<'static>> {
    let width = width.max(4);
    let indent = indent.min(width / 2);
    let mut lines = Vec::new();
    let mut line: Vec<Span<'static>> = Vec::new();
    let mut used = 0;

    // Del opp i ord (med mellomrommet etter), og del ord som er lengre enn en linje.
    let mut words: Vec<Span<'static>> = Vec::new();
    for span in spans {
        for word in span.content.split_inclusive(' ') {
            let mut part = String::new();
            let mut used = 0;
            for ch in word.chars() {
                let w = ch.width().unwrap_or(0);
                if used + w > width - indent {
                    words.push(Span::styled(std::mem::take(&mut part), span.style));
                    used = 0;
                }
                part.push(ch);
                used += w;
            }
            if !part.is_empty() {
                words.push(Span::styled(part, span.style));
            }
        }
    }

    for word in words {
        let w = word.content.width();
        let trimmed = word.content.trim_end().width();
        if used + trimmed > width && used > indent {
            lines.push(Line::from(std::mem::take(&mut line)));
            line.push(Span::raw(" ".repeat(indent)));
            used = indent;
            if word.content.trim().is_empty() {
                continue;
            }
        }
        used += w;
        line.push(word);
    }
    if !line.is_empty() {
        lines.push(Line::from(line));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(spans: &[Span]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }

    #[test]
    fn emoji_and_mentions() {
        assert_eq!(emojify("rust er :fire: :rust:"), "rust er 🔥 🦀");
        assert!(mentions("hei @Even!", "even"));
        assert!(!mentions("hei @evenx", "even"));
        assert!(!mentions("hei even", "even"));
    }

    #[test]
    fn markdown_markers_are_removed() {
        let t = Theme::default();
        let spans = render(
            "dette er **fett**, *skrått* og `kode`",
            Style::new(),
            &t,
            None,
        );
        assert_eq!(text(&spans), "dette er fett, skrått og kode");
        assert!(
            spans
                .iter()
                .any(|s| s.content == "fett" && s.style.add_modifier.contains(Modifier::BOLD))
        );
        // Uten partner er stjerna bare en stjerne.
        assert_eq!(
            text(&render("2 * 3 = 6", Style::new(), &t, None)),
            "2 * 3 = 6"
        );
    }

    #[test]
    fn spoilers_are_hidden_until_revealed() {
        assert_eq!(spoilers("a ||bc de|| f", false), "a ▒▒ ▒▒ f");
        assert_eq!(spoilers("a ||bc de|| f", true), "a bc de f");
        assert_eq!(spoilers("`x || y || z`", false), "`x || y || z`");
        assert_eq!(spoilers("bare || her", false), "bare || her");
        assert_eq!(quote_spoilers("hun dør ||på slutt"), "hun dør ▒▒ ▒▒▒▒▒");
    }

    #[test]
    fn control_characters_are_removed() {
        assert_eq!(clean("a\x1b[31mrød\x07\u{9b}2J\u{202e}b"), "a[31mrød2Jb");
        assert_eq!(clean("en\nto\r"), "en\u{2028}to");
    }

    #[test]
    fn wraps_on_words() {
        let lines = wrap(vec![Span::raw("en to tre fire fem seks")], 10, 2);
        let rows: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(rows, ["en to tre ", "  fire fem ", "  seks"]);
    }
}
