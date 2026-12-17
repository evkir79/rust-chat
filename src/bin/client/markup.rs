//! Emoji-snarveier, enkel markdown og linjebryting.

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

use crate::theme::Theme;

/// `:navn:` blir til emoji før meldingen sendes.
pub const EMOJI: [(&str, &str); 24] = [
    (":fire:", "🔥"),
    (":rust:", "🦀"),
    (":krabbe:", "🦀"),
    (":heart:", "❤️"),
    (":hjerte:", "❤️"),
    (":smile:", "😄"),
    (":lol:", "😂"),
    (":wink:", "😉"),
    (":cool:", "😎"),
    (":think:", "🤔"),
    (":cry:", "😢"),
    (":wow:", "😮"),
    (":+1:", "👍"),
    (":-1:", "👎"),
    (":clap:", "👏"),
    (":wave:", "👋"),
    (":party:", "🎉"),
    (":rocket:", "🚀"),
    (":star:", "⭐"),
    (":skull:", "💀"),
    (":eyes:", "👀"),
    (":100:", "💯"),
    (":coffee:", "☕"),
    (":pizza:", "🍕"),
];

pub fn emojify(text: &str) -> String {
    if !text.contains(':') {
        return text.to_string();
    }
    let mut out = text.to_string();
    for (code, emoji) in EMOJI {
        out = out.replace(code, emoji);
    }
    out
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
            for ch in word.chars() {
                if (part.clone() + &ch.to_string()).width() > width - indent {
                    words.push(Span::styled(std::mem::take(&mut part), span.style));
                }
                part.push(ch);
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
    fn wraps_on_words() {
        let lines = wrap(vec![Span::raw("en to tre fire fem seks")], 10, 2);
        let rows: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
        assert_eq!(rows, ["en to tre ", "  fire fem ", "  seks"]);
    }
}
