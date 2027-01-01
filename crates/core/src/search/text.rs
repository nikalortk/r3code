//! How typed words fit into a text.

use std::ops::Range;

use unicode_normalization::char::{decompose_compatible, is_combining_mark};

pub const WHOLE_WORD: f64 = 1.;
/// Whole words that were typed without a space between them.
const JOINED_WORDS: f64 = 0.6;
const TYPO: f64 = 0.45;
const INSIDE_WORD: f64 = 0.3;
/// A phrase may leave these out.
const FILLERS: [&str; 10] = ["a", "an", "and", "for", "in", "of", "on", "the", "to", "with"];

/// A text without case and accents.
#[derive(Debug, Default)]
pub struct Folded {
    letters: Vec<char>,
    /// Where words start. In "useThreadSearch" there are three.
    starts: Vec<bool>,
    /// Where each letter is in the text itself, and where the last one ends.
    places: Vec<u32>,
    /// Which letters there are. Most texts don't have those of a word, so nothing else is compared.
    kinds: u64,
}

impl Folded {
    pub fn new(text: &str) -> Self {
        let mut folded = Self {
            letters: Vec::with_capacity(text.len()),
            starts: Vec::with_capacity(text.len()),
            places: Vec::with_capacity(text.len() + 1),
            kinds: 0,
        };
        let mut letters = text.char_indices().filter(|(_, c)| !is_accent(*c)).peekable();
        let (mut before_last, mut last) = (None, None);
        while let Some((place, c)) = letters.next() {
            folded.letters.push(fold(c));
            folded.starts.push(starts_word(before_last, last, c, letters.peek().map(|(_, next)| *next)));
            folded.places.push(place as u32);
            (before_last, last) = (last, Some(c));
        }
        folded.places.push(text.len() as u32);
        folded.kinds = kinds(&folded.letters);
        folded
    }

    pub fn len(&self) -> usize {
        self.letters.len()
    }

    /// Whether this is exactly the query.
    pub fn is(&self, query: &str) -> bool {
        self.letters.iter().copied().eq(query.chars())
    }

    /// Whether the query is anywhere in here.
    pub fn has(&self, query: &str) -> bool {
        let mut starts = 0..=self.len().saturating_sub(query.chars().count());
        starts.any(|start| self.letters[start..].iter().copied().take(query.chars().count()).eq(query.chars()))
    }

    fn finds(&self, token: &[char]) -> impl Iterator<Item = usize> {
        let (first, count) = (token[0], token.len());
        let hits = self.letters.windows(count).enumerate();
        hits.filter(move |(_, window)| window[0] == first && *window == token).map(|(start, _)| start)
    }

    fn is_letter(&self, at: usize) -> bool {
        self.letters.get(at).is_some_and(|c| is_letter(*c))
    }

    fn starts_at(&self, at: usize) -> bool {
        self.starts.get(at).copied().unwrap_or(false)
    }

    /// Whether a word is over before this letter.
    fn ends_word(&self, at: usize) -> bool {
        self.starts_at(at) || !self.is_letter(at)
    }

    fn word_end(&self, start: usize) -> usize {
        (start + 1..self.len()).find(|at| self.ends_word(*at)).unwrap_or(self.len())
    }

    /// Where the letters end, over the joints of words like "GitHub".
    fn run_end(&self, start: usize) -> usize {
        (start..self.len()).find(|at| !self.is_letter(*at)).unwrap_or(self.len())
    }

    /// Whether this is inside of a long number, such as the name of a commit.
    fn is_inside_hex(&self, range: &Range<usize>) -> bool {
        let start = (0..range.start).rev().take_while(|at| self.is_letter(*at)).last().unwrap_or(range.start);
        let run = &self.letters[start..self.run_end(range.end)];
        start < range.start
            && run.len() >= 7
            && run.iter().all(char::is_ascii_hexdigit)
            && run.iter().any(char::is_ascii_digit)
    }
}

/// Accents that are letters of their own in a text, and the marks that voice a Japanese syllable.
fn is_accent(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{fe20}'..='\u{fe2f}' | '\u{3099}' | '\u{309a}')
}

/// Vowel signs, for example. Those that only choose how an emoji looks belong to no word.
fn is_mark(c: char) -> bool {
    !c.is_ascii()
        && (is_combining_mark(c) && !matches!(c, '\u{fe00}'..='\u{fe0f}') || matches!(c, '\u{200c}' | '\u{200d}'))
}

fn is_alphanumeric(c: char) -> bool {
    c.is_alphanumeric() && !is_mark(c)
}

/// Whether a word goes on with this.
fn is_letter(c: char) -> bool {
    c.is_ascii_alphanumeric() || !c.is_ascii() && (c.is_alphanumeric() || is_mark(c))
}

/// Emoji can be searched for, too.
fn is_symbol(c: char) -> bool {
    matches!(c, '©' | '®' | '°' | '™' | '\u{2190}'..='\u{21ff}' | '\u{2300}'..='\u{27bf}' | '\u{2b00}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}')
}

/// Every character can be a word of its own.
fn is_ideograph(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}')
}

/// Thai, Lao, Burmese and Khmer have no spaces between words.
fn has_no_spaces(c: char) -> bool {
    matches!(c, '\u{e00}'..='\u{eff}' | '\u{1000}'..='\u{109f}' | '\u{1780}'..='\u{17ff}')
}

fn starts_word(before_last: Option<char>, last: Option<char>, c: char, next: Option<char>) -> bool {
    if !is_alphanumeric(c) && !is_symbol(c) {
        return false;
    }
    let Some(last) = last else { return true };
    if matches!(last, '\'' | '’') && before_last.is_some_and(is_alphanumeric) {
        return false;
    }
    let goes_on = is_alphanumeric(last) || is_mark(last) && is_alphanumeric(c) && !has_no_spaces(c);
    !goes_on
        || last.is_lowercase() && c.is_uppercase()
        // The last capital of an acronym starts the next word, as in "JSONSchema".
        || last.is_uppercase() && c.is_uppercase() && next.is_some_and(char::is_lowercase)
        || is_alphanumeric(last) && last.is_numeric() != c.is_numeric()
        || is_ideograph(c)
}

/// One letter always stays one letter, so that places in the text stay the same.
fn fold(c: char) -> char {
    if c.is_ascii() {
        return c.to_ascii_lowercase();
    }
    let (mut first, mut count) = (c, 0);
    decompose_compatible(c, |part| {
        for part in part.to_lowercase().filter(|part| !is_combining_mark(*part)) {
            if count == 0 {
                first = part;
            }
            count += 1;
        }
    });
    match if count == 1 { first } else { c } {
        'ς' => 'σ',
        '‘' | '’' => '\'',
        'ł' => 'l',
        'ø' => 'o',
        'đ' | 'ð' => 'd',
        'ħ' => 'h',
        'ı' => 'i',
        c => c,
    }
}

/// One bit for each letter. Some share theirs.
fn kinds(letters: &[char]) -> u64 {
    letters.iter().fold(0, |kinds, c| kinds | 1 << (u32::from(*c) % 64))
}

/// Whether messages can be searched for this. Two characters are a word in Chinese, Japanese and
/// Korean, and noise in other languages.
pub fn is_long(token: &[char]) -> bool {
    let is_word = |c: &char| is_ideograph(*c) || matches!(*c, '\u{ac00}'..='\u{d7af}');
    token.len() >= 3 || token.len() == 2 && token.iter().any(is_word)
}

/// One typed word, folded.
#[derive(Debug)]
pub struct Token {
    pub letters: Vec<char>,
    pub is_filler: bool,
    kinds: u64,
}

impl Token {
    /// One that begins with something like a dot can also be in the middle of a word.
    fn has_own_start(&self) -> bool {
        !is_alphanumeric(self.letters[0]) && !is_symbol(self.letters[0])
    }

    /// How well it fits into a text, or 0. A title can also have it inside of a word, which would be
    /// noise in other texts.
    pub fn score(&self, text: &Folded, is_title: bool, has_typos: bool) -> f64 {
        let missing = (self.kinds & !text.kinds).count_ones();
        // One mistake is at most one letter that is not there.
        if missing > u32::from(has_typos) {
            return 0.;
        }
        let count = self.letters.len();
        let mut best = 0_f64;
        for start in text.finds(&self.letters) {
            let end = start + count;
            if text.starts[start] || self.has_own_start() {
                if text.ends_word(end) {
                    return WHOLE_WORD;
                }
                let length = text.run_end(end) - start;
                best = best.max(0.7 + 0.2 * count as f64 / length as f64);
            } else if is_title && count >= 4 {
                best = best.max(INSIDE_WORD);
            }
        }
        if best <= INSIDE_WORD && is_title && self.is_joined(text) {
            return JOINED_WORDS;
        }
        // Another number is another pull request.
        let can_be_typo = has_typos && count >= 3 && self.letters.iter().any(|c| c.is_alphabetic());
        if best <= INSIDE_WORD && can_be_typo && self.is_nearly(text) {
            return TYPO;
        }
        best
    }

    /// Whether the token is several words in a row, of which the last may only have begun.
    fn is_joined(&self, text: &Folded) -> bool {
        let token = &*self.letters;
        let first_word = text.starts.iter().position(|is_start| *is_start);
        let begins = |rest: &[char], at: usize| {
            let end = text.word_end(at);
            rest.len() <= end - at && text.letters[at..].starts_with(rest)
        };
        let starts = (0..text.len()).filter(|at| text.starts[*at] && text.letters[*at] == token[0]);
        for start in starts {
            let mut words: Vec<Range<usize>> = Vec::new();
            let (mut rest, mut at) = (token, start);
            while !rest.is_empty() && at < text.len() {
                let end = text.word_end(at);
                if begins(rest, at) {
                    words.push(at..at + rest.len());
                    rest = &[];
                    break;
                }
                let Some(more) = rest.strip_prefix(&text.letters[at..end]) else { break };
                words.push(at..end);
                rest = more;
                // "dont" is "don't".
                let is_apostrophe = text.letters.get(end) == Some(&'\'') && end + 1 < text.len();
                at = if is_apostrophe && begins(rest, end + 1) {
                    end + 1
                } else {
                    (end..text.len()).find(|at| text.starts[*at]).unwrap_or(text.len())
                };
            }
            let [earlier @ .., last] = &*words else { continue };
            if !rest.is_empty() || earlier.is_empty() {
                continue;
            }
            // A short word with one more letter is noise, such as "inth" in "in thread".
            if last.end == text.word_end(last.start)
                || last.len() >= 3
                || Some(start) == first_word
                || earlier.iter().all(|word| word.len() >= 3)
            {
                return true;
            }
        }
        false
    }

    /// Whether a word begins with this, but for one mistake.
    fn is_nearly(&self, text: &Folded) -> bool {
        let token = &*self.letters;
        let count = token.len();
        let is_short = count <= 4;
        let starts = (0..text.len()).filter(|at| text.starts[*at]);
        starts.into_iter().any(|start| {
            // Nobody gets the first letter wrong, but it can come second.
            let word = &text.letters[start..text.run_end(start)];
            let is_swapped = count > 3 && word.first() == token.get(1) && word.get(1) == token.first();
            if word.first() != token.first() && !is_swapped {
                return false;
            }
            let fits = |length: usize, only_swapped| {
                word.get(..length).is_some_and(|word| is_one_edit(token, word, only_swapped))
            };
            fits(count, is_short) || !is_short && fits(count - 1, false) || fits(count + 1, false)
        })
    }
}

/// Whether one letter is missing, too much or wrong, or two are swapped.
fn is_one_edit(token: &[char], word: &[char], only_swapped: bool) -> bool {
    let same = token.iter().zip(word).take_while(|(a, b)| a == b).count();
    let (token, word) = (&token[same..], &word[same..]);
    let is_swapped = match (token, word) {
        ([a, b, token @ ..], [c, d, word @ ..]) => a == d && b == c && token == word,
        _ => false,
    };
    if only_swapped || is_swapped {
        return is_swapped;
    }
    match token.len().cmp(&word.len()) {
        std::cmp::Ordering::Equal => token.is_empty() || token[1..] == word[1..],
        std::cmp::Ordering::Greater => token[1..] == *word,
        std::cmp::Ordering::Less => *token == word[1..],
    }
}

/// What was typed.
#[derive(Debug)]
pub struct Words {
    pub tokens: Vec<Token>,
    /// In double quotes, only the words together count, just as they are.
    pub is_exact: bool,
    /// Whether there is more than fillers.
    has_content: bool,
}

impl Words {
    pub fn new(typed: &str) -> Self {
        let is_quote = |c: char| matches!(c, '"' | '“' | '”');
        let trimmed = typed.trim();
        let is_exact = trimmed.chars().count() > 2 && trimmed.starts_with(is_quote) && trimmed.ends_with(is_quote);
        let inner = typed.trim_matches(|c: char| is_quote(c) || c.is_whitespace() || "'`‘’".contains(c));
        let mut words = Self { tokens: Vec::new(), is_exact, has_content: false };
        words.set(&Folded::new(inner).letters.iter().collect::<String>());
        words
    }

    /// Looks for other words. They are already folded.
    pub fn set(&mut self, words: &str) {
        let token = |word: &str| {
            let letters: Vec<_> = word.chars().collect();
            Token { kinds: kinds(&letters), letters, is_filler: FILLERS.contains(&word) }
        };
        self.tokens = words.split_whitespace().map(token).collect();
        self.has_content = self.tokens.iter().any(|token| !token.is_filler);
    }

    /// The words with one space between them.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for token in &self.tokens {
            if !text.is_empty() {
                text.push(' ');
            }
            text.extend(&token.letters);
        }
        text
    }

    /// Whether a text fits without this word.
    pub fn is_optional(&self, token: &Token) -> bool {
        token.is_filler && self.has_content
    }

    /// Where the words are together, as whole words.
    pub fn find_in(&self, text: &Folded, from: usize) -> Option<Range<usize>> {
        let first = self.tokens.first()?;
        (from..text.len()).filter(|start| text.starts[*start] || first.has_own_start()).find_map(|start| {
            let mut end = start;
            for (index, token) in self.tokens.iter().enumerate() {
                if index > 0 {
                    let gap = text.letters[end..].iter().take_while(|c| c.is_whitespace()).count();
                    if gap == 0 {
                        return None;
                    }
                    end += gap;
                }
                if !text.letters[end..].starts_with(&token.letters) {
                    return None;
                }
                end += token.letters.len();
            }
            text.ends_word(end).then_some(start..end)
        })
    }
}

/// Where a message has the words that were typed. Short ones would be everywhere.
pub fn marks(message: &str, typed: &str) -> Vec<Range<usize>> {
    let words = Words::new(typed);
    let text = Folded::new(message);
    let mut found: Vec<Range<usize>> = Vec::new();
    if words.is_exact {
        let mut from = 0;
        while let Some(range) = words.find_in(&text, from) {
            from = range.end;
            found.push(range);
        }
    } else {
        for token in words.tokens.iter().filter(|token| is_long(&token.letters)) {
            let count = token.letters.len();
            let fits = |start: &usize| count > 3 || token.has_own_start() || text.starts[*start];
            let ranges = text.finds(&token.letters).filter(fits).map(|start| start..start + count);
            found.extend(ranges.filter(|range| !text.is_inside_hex(range)));
        }
    }
    found.sort_by_key(|range| range.start);
    let mut marks: Vec<Range<usize>> = Vec::new();
    for Range { start, mut end } in found {
        // A letter keeps its vowel sign.
        while text.letters.get(end).is_some_and(|c| is_mark(*c)) {
            end += 1;
        }
        let (start, end) = (text.places[start] as usize, text.places[end] as usize);
        match marks.last_mut() {
            Some(last) if start <= last.end => last.end = last.end.max(end),
            _ => marks.push(start..end),
        }
    }
    marks
}
