//! What the user says and what is written instead: "colon" and ":". The words are the user's own, so it works in every
//! language. The rules here are only about the spaces and the marks around, and they follow the sign that is written.

use icu_properties::props::{ChangesWhenTitlecased, GeneralCategory, QuotationMark, SentenceTerminal, TerminalPunctuation};
use icu_properties::{CodePointMapData, CodePointSetData};
use serde::{Deserialize, Serialize};

use crate::dictionary::{is_written_without_spaces, plain};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Replacement {
    pub said: String,
    pub written: String,
}

/// How a sign stands between words. Unicode knows most of it, for every script.
#[derive(Clone, Copy, PartialEq)]
enum Sign {
    /// Right after a word: . , ? 。
    Mark,
    Opening,
    Closing,
    /// Opens or closes, depending on the language: “ ” » «
    Quote,
    /// Between spaces.
    Dash,
    /// Without spaces: - / @
    Joining,
    NewLine,
    /// Like a word: + 🙂
    Other,
}

fn category(c: char) -> GeneralCategory {
    CodePointMapData::<GeneralCategory>::new().get(c)
}

fn sign(c: char) -> Sign {
    match c {
        '\n' => return Sign::NewLine,
        '-' | '\u{2010}' | '\u{2011}' | '/' | '\\' | '@' => return Sign::Joining,
        '…' => return Sign::Mark,
        '%' | '‰' | '°' => return Sign::Closing,
        '¿' | '¡' | '#' => return Sign::Opening,
        _ => {}
    }
    match category(c) {
        GeneralCategory::OpenPunctuation => Sign::Opening,
        GeneralCategory::ClosePunctuation => Sign::Closing,
        GeneralCategory::DashPunctuation => Sign::Dash,
        GeneralCategory::ConnectorPunctuation => Sign::Joining,
        _ if is_quote(c) => Sign::Quote,
        _ if is_mark(c) => Sign::Mark,
        _ => Sign::Other,
    }
}

fn is_quote(c: char) -> bool {
    CodePointSetData::new::<QuotationMark>().contains(c)
}

fn is_sentence_end(c: char) -> bool {
    CodePointSetData::new::<SentenceTerminal>().contains(c)
}

/// Those that the model writes when a sentence just ends.
fn is_full_stop(c: char) -> bool {
    matches!(c, '.' | '։' | '۔' | '।' | '။' | '።' | '។' | '。')
}

fn is_mark(c: char) -> bool {
    c == '…' || CodePointSetData::new::<TerminalPunctuation>().contains(c)
}

/// The model writes a comma where the user has only paused before or after the name of a sign.
fn is_pause(c: char) -> bool {
    is_mark(c) && !is_sentence_end(c) && !matches!(c, '…' | ':' | ';' | '：' | '；' | '؛')
}

/// Written without spaces between words. Not Korean.
pub(crate) fn is_east_asian(c: char) -> bool {
    matches!(c, '\u{3000}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{ff01}'..='\u{ff65}' | '\u{20000}'..='\u{3ffff}')
}

/// The signs over, under and around letters, which are a part of the word: न्.
fn is_combining(c: char) -> bool {
    use GeneralCategory::{EnclosingMark, NonspacingMark, SpacingMark};
    matches!(category(c), EnclosingMark | NonspacingMark | SpacingMark)
}

fn is_in_word(c: char) -> bool {
    c.is_alphanumeric() || is_combining(c)
}

/// Whether a word can begin or end between these two.
fn is_border(left: Option<char>, right: Option<char>) -> bool {
    let (Some(left), Some(right)) = (left, right) else { return true };
    if !is_in_word(left) || !is_in_word(right) {
        return true;
    }
    // Many combining signs count as letters too.
    !is_combining(right) && (is_written_without_spaces(left) || is_written_without_spaces(right))
}

/// The same for letters that only differ in their case. The Turkish ones count as one, because the model of any
/// language may write them.
fn folded(c: char) -> char {
    match c {
        '’' | '‘' | 'ʼ' => '\'',
        '\u{2010}'..='\u{2015}' => '-',
        'ı' => 'i',
        c => c.to_lowercase().next().unwrap_or(c),
    }
}

/// Where the words end, if they are at this place of the text. Between them there may be marks.
fn find(text: &[char], start: usize, said: &str) -> Option<usize> {
    let mut at = start;
    for (number, word) in said.split_whitespace().enumerate() {
        if number > 0 {
            let gap = text[at..].iter().take_while(|&&c| !is_in_word(c)).count();
            if gap == 0 {
                return None;
            }
            at += gap;
        }
        for c in word.chars() {
            if folded(*text.get(at)?) != folded(c) {
                return None;
            }
            at += 1;
        }
    }
    let ends = at > start && is_border(Some(text[at - 1]), text.get(at).copied());
    ends.then_some(at)
}

/// The text as it is typed, with a space for the next phrase.
pub fn write(text: &str, replacements: &[Replacement]) -> String {
    let text: Vec<char> = text.trim().chars().collect();
    let mut pairs: Vec<_> = replacements.iter().map(|r| (plain(&r.said), r.written.as_str())).collect();
    pairs.retain(|(_, written)| !written.is_empty());
    // "Question mark" before "question".
    pairs.sort_by_key(|(said, _)| std::cmp::Reverse(said.chars().count()));
    let mut out = String::new();
    // Up to here it is not from the model, so nothing is taken away.
    let mut kept = 0;
    // The last thing written does not want a space after it.
    let mut joins = false;
    let mut capital = false;
    let mut quoted = false;
    let mut at = 0;
    while at < text.len() {
        let begins = is_border(at.checked_sub(1).map(|i| text[i]), Some(text[at]));
        let found = pairs.iter().filter(|_| begins).find_map(|(said, written)| Some((find(&text, at, said)?, *written)));
        let Some((end, written)) = found else {
            let c = text[at];
            at += 1;
            if capital && c.is_alphanumeric() {
                capital = false;
                // Georgian has capitals, but not at the beginning of a sentence.
                if CodePointSetData::new::<ChangesWhenTitlecased>().contains(c) {
                    out.extend(c.to_uppercase());
                } else {
                    out.push(c);
                }
            } else {
                out.push(c);
            }
            joins = false;
            continue;
        };
        at = end;
        // The spaces that the user has typed around it.
        let (before, after) = (written.starts_with(' '), written.ends_with(' '));
        let written = written.trim_matches(' ');
        if written.contains(char::is_alphanumeric) {
            // Words, even if they begin or end with a sign: C#, .NET, etc.
            if written.starts_with('\n') {
                out.truncate(out.trim_end_matches(' ').len());
            } else if before {
                separate(&mut out);
            }
            out.push_str(written);
            joins = written.ends_with('\n');
            capital = false;
            // The marks of the model that say nothing new: a comma after a line break, a second full stop.
            let ends = written.ends_with(is_sentence_end);
            let is_extra = |c| joins && is_mark(c) || ends && (is_full_stop(c) || written.ends_with(c) && is_mark(c));
            at += text[at..].iter().take_while(|&&c| is_extra(c)).count();
        } else {
            let more = text[at..].iter().any(|c| c.is_alphanumeric());
            let mut exact = |c| match sign(c) {
                Sign::Quote => {
                    // The first one opens and the second one closes, whatever they look like.
                    quoted = !quoted && more;
                    if quoted { Sign::Opening } else { Sign::Closing }
                }
                Sign::Opening if is_quote(c) => {
                    quoted = true;
                    Sign::Opening
                }
                sign => sign,
            };
            let mut signs = written.chars().map(&mut exact);
            let first = signs.next().unwrap_or(Sign::Other);
            let last = signs.last().unwrap_or(first);
            let ends = matches!(first, Sign::Mark | Sign::Closing | Sign::Dash | Sign::Joining);
            let left = out[kept..].trim_end_matches(|c| c == ' ' || is_pause(c) || ends && is_mark(c)).len();
            let space = out[kept + left..].ends_with(' ');
            out.truncate(kept + left);
            if before || space && !matches!(first, Sign::Mark | Sign::Closing | Sign::Joining | Sign::NewLine) {
                separate(&mut out);
            }
            out.push_str(written);
            let ends = !matches!(last, Sign::Closing | Sign::Other);
            at += text[at..].iter().take_while(|&&c| is_pause(c) || ends && is_mark(c)).count();
            joins = matches!(last, Sign::Opening | Sign::Joining | Sign::NewLine);
            capital |= written.trim_end().ends_with(is_sentence_end);
        }
        // The next sign may take the space away again.
        kept = out.len();
        if after && !written.ends_with('\n') {
            joins = false;
            if text.get(at).is_some_and(|&c| is_in_word(c)) {
                separate(&mut out);
            }
        }
        if joins {
            at += text[at..].iter().take_while(|c| c.is_whitespace()).count();
        }
    }
    if !joins && out.chars().next_back().is_some_and(|c| !is_east_asian(c) && !c.is_whitespace()) {
        out.push(' ');
    }
    out
}

/// Adds a space, unless there is nothing to separate.
fn separate(text: &mut String) {
    if text.ends_with(|c: char| !c.is_whitespace()) {
        text.push(' ');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_with(pairs: &[(&str, &str)], text: &str) -> String {
        let pair = |&(said, written): &(&str, &str)| Replacement { said: said.to_owned(), written: written.to_owned() };
        write(text, &pairs.iter().map(pair).collect::<Vec<_>>())
    }

    #[test]
    fn separates_phrases() {
        let write = |text| write_with(&[], text);
        assert_eq!(write("Выглядит.") + &write("Да! "), "Выглядит. Да! ");
        assert_eq!(write("안녕하세요."), "안녕하세요. ");
        assert_eq!(write("你好。") + &write("元気ですか？"), "你好。元気ですか？");
        assert_eq!(write("用 Windows"), "用 Windows ");
        assert_eq!(write(" "), "");
    }

    #[test]
    fn writes_signs() {
        let pairs = [
            ("двоеточие", ":"),
            ("запятая", ","),
            ("точка", "."),
            ("вопросительный знак", "?"),
            ("открыть скобку", "("),
            ("закрыть скобку", ")"),
            ("дефис", "-"),
            ("тире", "—"),
            ("кавычка", "\""),
            ("новая строка", "\n"),
            ("абзац", ".\n"),
        ];
        let same = |text, expected: &str| assert_eq!(write_with(&pairs, text), expected, "{text}");
        same("Он сказал, двоеточие, я приду завтра.", "Он сказал: я приду завтра. ");
        same("Купить двоеточие молоко.", "Купить: молоко. ");
        same("Привет, запятая, как дела, вопросительный знак.", "Привет, как дела? ");
        same("Первый пункт. Точка. второй пункт", "Первый пункт. Второй пункт ");
        same("Первый пункт. Новая строка. Второй пункт.", "Первый пункт.\nВторой пункт. ");
        same("Первый пункт точка новая строка второй пункт", "Первый пункт.\nВторой пункт ");
        same("Первый абзац, второй", "Первый.\nВторой ");
        same("Один, новая, строка, новая строка, два", "Один\n\nдва ");
        same("Слово, открыть скобку, примерно, закрыть скобку.", "Слово (примерно). ");
        same("Кто, тире, друг", "Кто — друг ");
        same("Кто. Тире. Друг", "Кто — Друг ");
        same("Кое. Дефис. кто", "Кое-кто ");
        same("Слово кавычка, да кавычка, нет", "Слово \"да\" нет ");
        same("Поставь точка точка", "Поставь.. ");
        same("Новая строка.", "\n");
        same("Двоеточием, запятаями и точками.", "Двоеточием, запятаями и точками. ");
    }

    #[test]
    fn writes_words() {
        let pairs = [("моя почта", "me@example.org"), ("смайлик", "🙂"), ("знак", "x"), ("пусто", ""), ("си шарп", "C#")];
        let same = |text, expected: &str| assert_eq!(write_with(&pairs, text), expected, "{text}");
        same("Пиши: моя почта, жду. Знак.", "Пиши: me@example.org, жду. x. ");
        same("Рад, смайлик, очень", "Рад 🙂 очень ");
        same("Тут пусто.", "Тут пусто. ");
        same("Пишу на си шарп код, си шарп, Java", "Пишу на C# код, C#, Java ");
        let pairs = [("дотнет", ".NET"), ("мой ник", "@ivan"), ("и так далее", "и т. д."), ("подпись", "\nИван\n")];
        let same = |text, expected: &str| assert_eq!(write_with(&pairs, text), expected, "{text}");
        same("Люблю дотнет, напиши мой ник", "Люблю .NET, напиши @ivan ");
        same("Яблоки и так далее лежат", "Яблоки и т. д. лежат ");
        same("Пока. Подпись", "Пока.\nИван\n");
        same("Пока, подпись, а потом", "Пока,\nИван\nа потом ");
        same("Хлеб, молоко и так далее.", "Хлеб, молоко и т. д. ");
        same("Хлеб, молоко и так далее?", "Хлеб, молоко и т. д.? ");
        same("Хлеб и так далее, потом домой", "Хлеб и т. д., потом домой ");
    }

    #[test]
    fn keeps_typed_spaces() {
        let pairs = [("тире", " - "), ("дефис", "-"), ("пункт", "\n- "), ("стрелка", " -> "), ("%", " процентов"), ("ява", "Java "), ("запятая", ","), ("точка", ".")];
        let same = |text, expected: &str| assert_eq!(write_with(&pairs, text), expected, "{text}");
        same("Кто, тире, друг", "Кто - друг ");
        same("Тире друг тире", "- друг - ");
        same("Кое дефис кто", "Кое-кто ");
        same("Купить: пункт, молоко, пункт, хлеб", "Купить:\n- молоко\n- хлеб ");
        same("Файл, стрелка, печать", "Файл -> печать ");
        same("Рост 5% и 7 %.", "Рост 5 процентов и 7 процентов. ");
        same("Пишу на ява, люблю ява.", "Пишу на Java, люблю Java. ");
        same("Ява код", "Java код ");
        same("Люблю ява запятая код точка", "Люблю Java, код. ");
        same("«Ява» и ява-код", "«Java» и Java-код ");
    }

    #[test]
    fn writes_one_full_stop() {
        let same = |pair, text, expected: &str| assert_eq!(write_with(&[pair], text), expected);
        same(("et cetera", "etc."), "Apples, et cetera.", "Apples, etc. ");
        same(("und so weiter", "usw."), "Äpfel und so weiter.", "Äpfel usw. ");
        same(("und so weiter", "usw."), "Äpfel und so weiter?", "Äpfel usw.? ");
        same(("आदि", "इत्यादि।"), "सेब आदि।", "सेब इत्यादि। ");
        same(("greeting", "Hello!"), "Greeting.", "Hello! ");
    }

    #[test]
    fn works_in_other_languages() {
        let same = |pairs: &[(&str, &str)], text, expected: &str| assert_eq!(write_with(pairs, text), expected);
        same(&[("Doppelpunkt", ":")], "Er sagte Doppelpunkt ja.", "Er sagte: ja. ");
        same(&[("冒号", "：")], "他说冒号，明天来。", "他说：明天来。");
        same(&[("问号", "？")], "你好吗问号？", "你好吗？");
        same(&[("पूर्ण विराम", "।")], "नमस्ते पूर्ण विराम।", "नमस्ते। ");
        same(&[("คน", "x")], "คนึง คน", "คนึง x ");
        same(&[("कम", "-")], "कम्प्यूटर", "कम्प्यूटर ");
        same(&[("ختمہ", "۔")], "ہاں ختمہ", "ہاں۔ ");
        same(&[("Zitat", "„"), ("Ende", "“")], "Er sagt Zitat ja Ende.", "Er sagt „ja“. ");
        same(&[("auf", "»"), ("zu", "«")], "Er sagt auf ja zu und geht", "Er sagt »ja« und geht ");
        same(&[("открыть", "«"), ("закрыть", "»")], "Фильм открыть Сталкер закрыть и", "Фильм «Сталкер» и ");
        same(&[("закрыть", "»")], "Сталкер закрыть.", "Сталкер». ");
        same(&[("citattecken", "”")], "Han sa citattecken ja citattecken", "Han sa ”ja” ");
        same(&[("წერტილი", ".")], "გამარჯობა წერტილი როგორ ხარ", "გამარჯობა. როგორ ხარ ");
        same(&[("iki nokta", ":")], "Dedi. İki nokta. Gel", "Dedi: Gel ");
        same(&[("point d’exclamation", "!")], "Oui point d'exclamation", "Oui! ");
    }
}
