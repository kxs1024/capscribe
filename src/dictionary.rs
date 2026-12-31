//! The user's own words: names and terms that the model would otherwise write wrongly. It gets a hint to prefer them.

use std::collections::{HashMap, HashSet};

use tinyasr::ContextGraph;
use windows_sys::Win32::Globalization::{NormalizationC, NormalizeString};

/// More words are not worth it: each one may also be heard where it was not said.
pub const MAX_WORDS: usize = 300;

/// The bonus for every token of a word. If it is too high, words appear where they were not said.
const BONUS: f32 = 2.0;

/// Something longer was pasted by mistake, and it would take long to cut into tokens.
const MAX_LETTERS: usize = 100;

/// The graph numbers its nodes with 16 bits, and one of them is the root.
const MAX_NODES: usize = u16::MAX as usize - 1;

/// Marks the start of a word in the tokens.
const START: &str = "▁";

/// Cuts a word into tokens the way the texts were cut on which the model was trained. The function for this in tinyasr
/// looks for the fewest tokens: it cuts some words differently, and the hint does not work for them.
struct Tokenizer<'a>(HashMap<&'a str, u32>);

impl Tokenizer<'_> {
    /// Byte pair encoding: always joins the neighbours that make the token with the lowest number, which was learned
    /// first. `None` if the language has no token for a letter. `start` marks the start of every word.
    fn cut(&self, phrase: &str, start: &str) -> Option<Vec<u32>> {
        let mut tokens = Vec::new();
        for word in phrase.split_whitespace() {
            let word = format!("{start}{word}");
            // Where the parts begin, and the end.
            let mut bounds: Vec<_> = word.char_indices().map(|(at, _)| at).chain([word.len()]).collect();
            while let Some((_, joined)) = (1..bounds.len() - 1)
                .filter_map(|i| Some((*self.0.get(&word[bounds[i - 1]..bounds[i + 1]])?, i)))
                .min()
            {
                bounds.remove(joined);
            }
            for part in bounds.windows(2) {
                tokens.push(*self.0.get(&word[part[0]..part[1]])?);
            }
        }
        Some(tokens)
    }
}

/// The word without its last letter. In most languages words have other forms, and the model finds the ending by itself.
fn beginning(word: &str) -> Option<&str> {
    let (last, _) = word.char_indices().next_back()?;
    (!word.contains(is_written_without_spaces)).then(|| &word[..last])
}

/// What the recognizer should expect to be said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entries {
    /// Names and terms, also in other forms and with the capitals of the user.
    pub words: Vec<String>,
    /// What is replaced. Only this very form is, so nothing else should be heard more often because of it.
    pub said: Vec<String>,
}

/// Everything the recognizer needs to know about the user's words.
#[derive(Default)]
pub struct Dictionary {
    hint: Option<ContextGraph>,
    /// The first letter of each entry that the user writes with a small one, by the same entry with a capital.
    small: HashMap<String, char>,
    /// The number of words in the longest of them.
    longest: usize,
    /// The entries with a capital.
    names: HashSet<String>,
}

impl Dictionary {
    /// `tokens`: those of the language `lang`, out of a vocabulary of `size`.
    pub fn new<'a>(all: &Entries, lang: &str, size: usize, tokens: impl Iterator<Item = (u32, &'a str)>) -> Self {
        let entries = || all.words.iter().map(String::as_str).filter(|entry| !is_too_long(entry));
        let said = all.said.iter().map(String::as_str).filter(|entry| !is_too_long(entry));
        // The entries themselves come first, in case there is no place for everything.
        let hinted = entries().chain(said).chain(entries().flat_map(|entry| entry.split(' ')).filter_map(beginning));
        let hint = hint(&hinted.map(|text| (capitalized(text, lang), text)).collect::<Vec<_>>(), size, tokens);
        let (names, small): (Vec<_>, Vec<_>) =
            entries().map(|entry| (capitalized(entry, lang), entry)).partition(|(capitalized, entry)| capitalized == entry);
        Self {
            hint,
            longest: small.iter().map(|(_, entry)| entry.split(' ').count()).max().unwrap_or(0),
            small: small.into_iter().filter_map(|(capitalized, entry)| Some((capitalized, entry.chars().next()?))).collect(),
            names: names.into_iter().map(|(name, _)| name).collect(),
        }
    }

    pub fn hint(&self) -> Option<ContextGraph> {
        self.hint.clone()
    }

    /// The small first letter, if the user writes this so. Other forms are left alone, because they may be names:
    /// "александрит" says nothing about "Александрии".
    fn small_letter(&self, text: &str) -> Option<char> {
        // Роза may be there next to роза.
        self.small.get(text).filter(|_| !self.names.contains(text)).copied()
    }

    /// The model likes to give rare words a capital. Inside a sentence they are written as in the dictionary.
    pub fn respell(&self, text: &str) -> String {
        let is_mark = |c: char| !c.is_alphanumeric();
        let words: Vec<_> = text.split(' ').collect();
        let mut sentence_start = true;
        let mut speech = false;
        let mut respelled = Vec::with_capacity(words.len());
        for (i, &word) in words.iter().enumerate() {
            let quoted = speech && word.starts_with(['«', '“', '„', '"', '\'', '‘', '‚', '»', '”']);
            let small = (1..=self.longest.min(words.len() - i))
                .filter(|_| !sentence_start && !quoted)
                .find_map(|count| self.small_letter(words[i..i + count].join(" ").trim_matches(is_mark)));
            let mut letters = word.trim_start_matches(is_mark).chars();
            respelled.push(match (small, letters.next()) {
                (Some(small), Some(_)) => {
                    let marks = &word[..word.len() - word.trim_start_matches(is_mark).len()];
                    format!("{marks}{small}{}", letters.as_str())
                }
                _ => word.to_owned(),
            });
            let marks = &word[word.trim_end_matches(is_mark).len()..];
            speech = marks.contains([':', '：']);
            if marks.contains(SENTENCE_ENDS) {
                sentence_start = true;
            } else if marks.len() < word.len() {
                sentence_start = false; // a dash alone changes nothing
            }
        }
        respelled.join(" ")
    }
}

/// Of all languages. In doubt a capital stays, so it does no harm that ";" is only a question in Greek.
const SENTENCE_ENDS: [char; 16] =
    ['.', '!', '?', '…', ';', '\u{37e}', '։', '؟', '۔', '।', '။', '።', '។', '。', '！', '？'];

/// `forms`: with a capital and as they are. `None` if there is nothing to hint at.
fn hint<'a>(
    forms: &[(String, &str)],
    size: usize,
    tokens: impl Iterator<Item = (u32, &'a str)>,
) -> Option<ContextGraph> {
    if forms.is_empty() {
        return None;
    }
    // Those like "<eou>" are not text.
    let tokenizer = Tokenizer(tokens.filter(|(_, text)| !text.starts_with('<')).map(|(id, text)| (text, id)).collect());
    let spellings = forms.iter().flat_map(|(capitalized, form)| {
        let inside = form.contains(is_written_without_spaces).then_some((*form, ""));
        [(*form, START), (capitalized.as_str(), START)].into_iter().chain(inside)
    });
    // Counts the nodes as the graph makes them: by the node before and the token.
    let mut nodes = HashMap::new();
    let mut hints = Vec::new();
    for (spelling, start) in spellings {
        // The model knows a word of one token well enough.
        let tokens = tokenizer.cut(spelling, start).or_else(|| tokenizer.cut(&plain(spelling), start));
        let Some(tokens) = tokens.filter(|tokens| tokens.len() > 1) else { continue };
        if nodes.len() + tokens.len() > MAX_NODES {
            break;
        }
        let mut node = 0;
        for &token in &tokens {
            let next = nodes.len() + 1;
            node = *nodes.entry((node, token)).or_insert(next);
        }
        hints.push(tokens);
    }
    (!hints.is_empty()).then(|| ContextGraph::from_token_seqs(&hints, size, BONUS))
}

/// Thai, Lao, Burmese, Khmer, Chinese and Japanese: a word inside a text has no mark of its start.
pub fn is_written_without_spaces(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}' | '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}')
}

/// The signs that texts are copied with, as the models write them.
pub fn plain(text: &str) -> String {
    let text = composed(text);
    let signs = text.chars().filter_map(|c| match c {
        '’' | '‘' | 'ʼ' | '`' | '´' => Some('\''),
        '\u{2010}'..='\u{2015}' => Some('-'),
        '«' | '»' | '“' | '”' | '„' | '"' | '\u{ad}' | '\u{200b}' | '\u{feff}' => None,
        c => Some(c),
    });
    signs.collect()
}

/// With letters like "й" as one character each, not as "и" and a sign over it.
fn composed(text: &str) -> String {
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut composed = vec![0; wide.len() * 3]; // the most it can grow
    // SAFETY: both buffers come with their sizes.
    let len = unsafe {
        NormalizeString(
            NormalizationC,
            wide.as_ptr(),
            wide.len() as i32,
            composed.as_mut_ptr(),
            composed.len() as i32,
        )
    };
    match usize::try_from(len) {
        Ok(len @ 1..) => String::from_utf16_lossy(&composed[..len]),
        _ => text.to_owned(),
    }
}

pub fn is_too_long(entry: &str) -> bool {
    entry.chars().nth(MAX_LETTERS).is_some()
}

fn capitalized(word: &str, lang: &str) -> String {
    if let ("tr" | "az", Some(rest)) = (lang, word.strip_prefix('i')) {
        return format!("İ{rest}");
    }
    let mut letters = word.chars();
    letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
}

/// The words in what the user has typed or pasted.
pub fn split(text: &str) -> Vec<String> {
    let separators = [',', ';', '\n', '\t', '，', '；', '、', '،', '؛'];
    // A dictated word ends like a sentence.
    let words = text.split(separators).map(|word| word.trim_end().trim_end_matches(['.', '!', '?', '…', '。']));
    let words = words.map(|word| word.split_whitespace().collect::<Vec<_>>().join(" "));
    words.filter(|word| !word.is_empty()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(words: &[&str]) -> Entries {
        Entries { words: words.iter().map(|&word| word.to_owned()).collect(), said: Vec::new() }
    }

    fn tokenizer(tokens: &[&'static str]) -> Tokenizer<'static> {
        Tokenizer(tokens.iter().zip(0..).map(|(&token, id)| (token, id)).collect())
    }

    #[test]
    fn cuts_like_the_model() {
        let tokenizer = tokenizer(&["▁", "а", "к", "т", "и", "в", "н", "о", "м", "ти", "но", "▁а", "▁ак", "вно", "тив", "ном"]);
        let cut = |word| tokenizer.cut(word, START);
        assert_eq!(cut("активном"), Some(vec![12, 9, 13, 8])); // ▁ак|ти|вно|м, not ▁ак|тив|ном
        assert_eq!(cut("но  ак"), Some(vec![0, 10, 12]));
        assert_eq!(cut("акт"), Some(vec![12, 3]));
        assert_eq!(cut("факт"), None);
    }

    #[test]
    fn hints_only_at_what_can_be_written() {
        let tokens = || ["<eou>", "▁", "a", "b", "A"].into_iter().zip(0..).map(|(text, id)| (id, text));
        let hint = |words: &[&str]| Dictionary::new(&entries(words), "en", 5, tokens()).hint();
        assert!(hint(&[]).is_none() && hint(&["я", "<eou>", ""]).is_none());
        let graph = hint(&["я", "ab"]).unwrap();
        let (state, bonus) = graph.step(0, 1);
        assert_eq!(bonus, BONUS);
        assert_eq!(graph.step(state, 2).1, BONUS); // "ab"
        assert_eq!(graph.step(state, 4).1, BONUS); // "Ab"
        assert_eq!(graph.step(state, 3).1, -BONUS);
    }

    #[test]
    fn finds_words_in_a_text_without_spaces() {
        let tokens = ["▁", "北", "京"].into_iter().zip(0..).map(|(text, id)| (id, text));
        let graph = Dictionary::new(&entries(&["北京"]), "zh-Hans", 3, tokens).hint().unwrap();
        let (state, bonus) = graph.step(0, 1);
        assert_eq!((bonus, graph.step(state, 2).1), (BONUS, BONUS));
    }

    #[test]
    fn a_full_dictionary_does_not_overflow() {
        let words: Vec<_> = (0..MAX_WORDS * 4).map(|n| "ab".repeat(12) + &format!("{n:011b}").replace('0', "a").replace('1', "b")).collect();
        let tokens = ["▁", "a", "b", "A", "B"].into_iter().zip(0..).map(|(text, id)| (id, text));
        assert!(Dictionary::new(&Entries { words, said: Vec::new() }, "en", 5, tokens).hint().is_some());
    }

    #[test]
    fn spells_like_the_user() {
        let dictionary = |words: &[&str], lang: &str| Dictionary::new(&entries(words), lang, 0, std::iter::empty());
        let ours = dictionary(&["палисандр", "бином Ньютона", "роза", "Роза", "вена", "бином"], "ru");
        let same = |text: &str| assert_eq!(ours.respell(text), text);
        assert_eq!(ours.respell("Запах Палисандра, а «Палисандр» нет."), "Запах Палисандра, а «палисандр» нет.");
        assert_eq!(ours.respell("Это «Бином Ньютона» и Вена"), "Это «бином Ньютона» и вена");
        same("Палисандр. Палисандр! «Да?» Палисандр");
        same("Да. — Палисандр");
        same("Он спросил: «Бином сложный?»");
        same("Закон Ньютоны у Розы и две розы в Вене.");
        same("Другое  слово и ");
        let ours = dictionary(&["александрит", "географ", "Географика", "любовь и голуби"], "ru");
        let same = |text: &str| assert_eq!(ours.respell(text), text);
        same("Мы были в Александрии, это Любовь Орлова, магазин Географика");
        assert_eq!(ours.respell("Фильм Любовь и голуби"), "Фильм любовь и голуби");
        assert_eq!(dictionary(&[], "ru").respell("Запах Палисандра"), "Запах Палисандра");
        let turkish = dictionary(&["internet"], "tr");
        assert_eq!(turkish.respell("Bir İnternet. İnterneti"), "Bir internet. İnterneti");
    }

    #[test]
    fn understands_copied_signs() {
        let tokens = ["▁", "o", "'", "-", "й"].into_iter().zip(0..).map(|(text, id)| (id, text)).collect::<Vec<_>>();
        for entry in ["o'o", "o’o", "o\u{2011}o", "«oo»", "oи\u{306}"] {
            let graph = Dictionary::new(&entries(&[entry]), "en", 5, tokens.iter().copied()).hint();
            assert!(graph.is_some(), "{entry}");
        }
    }

    #[test]
    fn leaves_out_what_is_too_long() {
        let tokens = ["▁", "a"].into_iter().zip(0..).map(|(text, id)| (id, text));
        assert!(!is_too_long(&"я".repeat(100)) && is_too_long(&"я".repeat(101)));
        assert!(Dictionary::new(&entries(&[&"a".repeat(1_000_000)]), "en", 2, tokens).hint().is_none());
    }

    #[test]
    fn hints_at_the_beginning_too() {
        assert_eq!(beginning("библиотека"), Some("библиотек"));
        assert_eq!((beginning("北京国家图书馆"), beginning("")), (None, None));
        let tokens = ["▁", "a", "b", "c", "d", "e", "f", "g", "h"].into_iter().zip(0..).map(|(text, id)| (id, text));
        let total = |entries: &Entries, spoken: &[u32]| {
            let graph = Dictionary::new(entries, "en", 9, tokens.clone()).hint().unwrap();
            let (state, sum) = spoken.iter().fold((0, 0.0), |(state, sum), &token| {
                let (state, bonus) = graph.step(state, token);
                (state, sum + bonus)
            });
            sum + graph.finalize(state)
        };
        let word = entries(&["abcdefgh"]);
        assert_eq!(total(&word, &[0, 1, 2, 3, 4, 5, 6, 7, 8]), 9.0 * BONUS);
        assert_eq!(total(&word, &[0, 1, 2, 3, 4, 5, 6, 7, 1]), 8.0 * BONUS); // another ending
        assert_eq!(total(&word, &[0, 1, 2, 3, 4, 5, 6, 1]), 0.0);
        let said = Entries { words: Vec::new(), said: word.words };
        assert_eq!(total(&said, &[0, 1, 2, 3, 4, 5, 6, 7, 8]), 9.0 * BONUS);
        assert_eq!(total(&said, &[0, 1, 2, 3, 4, 5, 6, 7, 1]), 0.0);
    }

    #[test]
    fn splits_what_was_pasted() {
        assert_eq!(split(" бином   Ньютона, палисандр;\r\n,МГУ. "), ["бином Ньютона", "палисандр", "МГУ"]);
        assert_eq!(split("北京，上海、广州；深圳"), ["北京", "上海", "广州", "深圳"]);
        assert!(split(" ,").is_empty());
    }
}
