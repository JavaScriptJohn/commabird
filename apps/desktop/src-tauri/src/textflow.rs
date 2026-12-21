//! Pure text rules for a dictation's journey from transcript to screen:
//! joining pieces, checking the cleanup model's answer, and working out what
//! to type or take back after live typing. No platform code here, so every
//! rule is tested on any machine (see apps/desktop/engine-tests).

/// Lowercase words only, so "My address." matches "my address".
pub fn normalize(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '\'' { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn word_count(s: &str) -> usize {
    s.split_whitespace().count()
}

/// What Whisper says when it hears nothing at all.
pub fn is_hallucination(s: &str) -> bool {
    let t = s.trim().trim_end_matches(['.', '!']).to_lowercase();
    matches!(t.as_str(), "thank you" | "thanks for watching" | "you" | "bye" | "thank you for watching")
}

/// How many of the spelling-hint `terms` (the dictionary, plus names read off
/// the screen) make up `text`, or None when `text` has any word of its own.
/// Whisper is handed those terms as a prompt, and on silence it tends to read
/// them back as if they had been said.
pub fn prompt_echo(text: &str, terms: &[String]) -> Option<usize> {
    let said = normalize(text);
    let words: Vec<&str> = said.split(' ').filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return None;
    }
    let terms: Vec<String> = terms.iter().map(|t| normalize(t)).filter(|t| !t.is_empty()).collect();
    if !words.iter().all(|w| terms.iter().any(|t| t.split(' ').any(|tw| tw == *w))) {
        return None;
    }
    Some(terms.iter().filter(|t| t.split(' ').all(|tw| words.contains(&tw))).count().max(1))
}

/// Whether a transcript is only the spelling hints read back, not speech.
/// Three or more hint terms and nothing else is an echo. One or two could be
/// names the person said on their own, so those count only when there was
/// next to no talking (`voiced_ms`, when known): dropping real words is worse
/// than letting a rare echo through.
pub fn is_prompt_echo(text: &str, terms: &[String], voiced_ms: Option<u32>) -> bool {
    match (prompt_echo(text, terms), voiced_ms) {
        (None, _) => false,
        (Some(n), _) if n >= 3 => true,
        (Some(2), Some(v)) => v < 1000,
        (Some(_), Some(v)) => v < 400,
        (Some(_), None) => false,
    }
}

/// What Whisper writes for audio with nobody talking, besides "thank you":
/// subtitle credits and bracketed sound labels from the videos it learned on.
fn is_filler(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    let inner = t.trim_matches(|c: char| !c.is_alphanumeric());
    let bracketed = (t.starts_with('[') && t.ends_with(']')) || (t.starts_with('(') && t.ends_with(')'));
    if bracketed && word_count(inner) <= 3 {
        return true;
    }
    let n = normalize(t);
    is_hallucination(t)
        || ["subtitles by", "captions by", "transcribed by", "amara org", "please subscribe", "like and subscribe"]
            .iter()
            .any(|p| n.starts_with(p))
}

/// Takes out of a transcript what the speech model read back from its prompt
/// instead of hearing, and returns what is left ("" when nothing was said).
/// `terms` are the spelling hints it was given (in prompt order), `before`
/// the words it was given as context, and `voiced_ms` how much talking the
/// audio held, when known.
///
/// On quiet audio Whisper tends to "hear" its prompt: the hint list, in
/// order, sometimes with a stray word, a misspelling or the context after
/// it. Real speech almost never says three dictionary terms back to back in
/// the dictionary's own order, nor mostly dictionary terms and nothing else.
pub fn strip_echo(text: &str, terms: &[String], before: Option<&str>, voiced_ms: Option<u32>) -> String {
    let t = text.trim();
    if is_filler(t) || is_prompt_echo(t, terms, voiced_ms) || repeats_context(t, before) {
        return String::new();
    }
    let terms: Vec<Vec<String>> = terms
        .iter()
        .map(|t| normalize(t).split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect::<Vec<_>>())
        .filter(|t: &Vec<String>| !t.is_empty())
        .collect();
    // Each word of the transcript, with the token (word plus punctuation) it came from.
    let tokens: Vec<&str> = t.split_whitespace().collect();
    let words: Vec<(String, usize)> = tokens
        .iter()
        .enumerate()
        .flat_map(|(i, tok)| normalize(tok).split(' ').filter(|w| !w.is_empty()).map(|w| (w.to_string(), i)).collect::<Vec<_>>())
        .collect();
    if words.is_empty() {
        return String::new();
    }
    let term_at = |i: usize| -> Option<(usize, usize)> {
        // The longest term starting at word i: (term index, words long).
        terms
            .iter()
            .enumerate()
            .filter(|(_, term)| i + term.len() <= words.len() && term.iter().zip(&words[i..]).all(|(a, (b, _))| a == b))
            .max_by_key(|(_, term)| term.len())
            .map(|(k, term)| (k, term.len()))
    };

    // Mostly hint terms: four or more of them, and three words in four.
    let mut hinted = 0;
    let mut found = std::collections::BTreeSet::new();
    let mut i = 0;
    while i < words.len() {
        match term_at(i) {
            Some((k, len)) => {
                found.insert(k);
                hinted += len;
                i += len;
            }
            None => i += 1,
        }
    }
    if found.len() >= 4 && hinted * 4 >= words.len() * 3 {
        return String::new();
    }

    let mut gone = vec![false; words.len()];
    // Three or more terms back to back, in the order the prompt lists them.
    let mut i = 0;
    while i < words.len() {
        let mut j = i;
        let mut last: Option<usize> = None;
        let mut count = 0;
        while let Some((k, len)) = term_at(j) {
            if last.is_some_and(|l| k <= l) {
                break;
            }
            last = Some(k);
            count += 1;
            j += len;
        }
        if count >= 3 {
            gone[i..j].iter_mut().for_each(|g| *g = true);
            i = j;
        } else {
            i += 1;
        }
    }
    // Six or more words of the context, in order.
    if let Some(b) = before {
        let ctx: Vec<String> = normalize(b).split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect();
        let mut i = 0;
        while i < words.len() {
            let longest = (0..ctx.len())
                .map(|c| (0..).take_while(|&n| i + n < words.len() && c + n < ctx.len() && words[i + n].0 == ctx[c + n]).count())
                .max()
                .unwrap_or(0);
            if longest >= 6 {
                gone[i..i + longest].iter_mut().for_each(|g| *g = true);
                i += longest;
            } else {
                i += 1;
            }
        }
    }

    let kept_words = gone.iter().filter(|g| !**g).count();
    // A sentence from a click: more than three words with at most one 100 ms
    // window above the room's noise, which no one can say. Only at that
    // extreme: the talking measure runs low on short dictations that are
    // talking from start to end, and real words must never be thrown away.
    if voiced_ms.is_some_and(|v| v <= 100) && kept_words > 3 {
        return String::new();
    }
    if kept_words == words.len() {
        return t.to_string();
    }
    // Keep the tokens that still have a word of their own.
    let keep: Vec<bool> = (0..tokens.len()).map(|ti| words.iter().zip(&gone).any(|((_, wt), g)| *wt == ti && !g)).collect();
    let rest = tokens.iter().zip(&keep).filter(|(_, k)| **k).map(|(t, _)| *t).collect::<Vec<_>>().join(" ");
    let rest = rest.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string();
    if is_filler(&rest) {
        return String::new();
    }
    let starts_upper = t.chars().find(|c| c.is_alphabetic()).is_some_and(char::is_uppercase);
    let mut chars = rest.chars();
    match chars.next() {
        Some(c) if starts_upper => c.to_uppercase().chain(chars).collect(),
        _ => rest,
    }
}

// ---- the hint list read back at the start ------------------------------------
//
// With a dictionary, Whisper is prompted with the hint list ("Luvee, Decks,
// Deckolino, ..."), and now and then it starts its transcript by reading the
// start of that list back before the real words: "Luvee, Degenerate for my
// CommaBird app..." ("Dess", "Dessert" and "Degenerate" were its
// tries at "Decks"). Glued onto speech like that, nothing in the text alone
// tells it from a name said on purpose, so when a transcript starts with a
// hint, the same audio is heard again with no prompt and the two compared.

/// The words of `s` for lining two transcripts up, each with the token it
/// came from: lowercase letters and digits ("Sign-off," is "signoff").
fn bare_words(s: &str) -> Vec<(&str, String)> {
    s.split_whitespace().map(|t| (t, normalize(t).replace([' ', '\''], ""))).filter(|(_, w)| !w.is_empty()).collect()
}

/// How far into a transcript a spelling hint makes it worth hearing the
/// audio again without hints: the model doesn't always read the list back
/// from its first name ("Taddecko, Winterford, Fairchild. Show me how...",
/// a partial match for "Deckolino", then two names said in order).
const HINT_LEAD_WORDS: usize = 3;

/// Whether one of the spelling hints, as whole words, starts within the
/// first few words of a transcript.
pub fn hint_near_start(text: &str, terms: &[String]) -> bool {
    let said = normalize(text);
    let words: Vec<&str> = said.split(' ').filter(|w| !w.is_empty()).collect();
    (0..words.len().min(HINT_LEAD_WORDS)).any(|i| terms.iter().any(|t| term_at(&words[i..], t)))
}

/// Whether `words` start with the hint `term` (as whole words).
fn term_at(words: &[&str], term: &str) -> bool {
    let term = normalize(term);
    let tw: Vec<&str> = term.split(' ').filter(|w| !w.is_empty()).collect();
    !tw.is_empty() && tw.len() <= words.len() && tw.iter().zip(words).all(|(a, b)| a == b)
}

/// Levenshtein distance between two short strings.
fn edit_distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (prev + usize::from(ca != cb)).min(row[j] + 1).min(row[j + 1] + 1);
            prev = row[j + 1];
            row[j + 1] = next;
        }
    }
    row[b.len()]
}

/// A rough sound of a word: its first letter, then its consonants, with
/// letters that sound the same made one ("Decks" and "Dex" are both "dks").
fn sound_key(word: &str) -> String {
    let w = word.replace("ck", "k").replace('x', "ks").replace("ph", "f");
    let mut out = String::new();
    for (i, c) in w.chars().enumerate() {
        let c = match c {
            'c' | 'q' => 'k',
            'z' => 's',
            _ => c,
        };
        if (i > 0 && "aeiouyhw".contains(c)) || out.ends_with(c) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Whether `heard` could be the model's own spelling of the name `name`
/// ("Luvi" or "Luvy" for "Luvee", "Dex" for "Decks").
fn sounds_alike(name: &str, heard: &str) -> bool {
    let (a, b) = (sound_key(name), sound_key(heard));
    if a.is_empty() || b.is_empty() || a.chars().next() != b.chars().next() {
        return false;
    }
    let longest = name.chars().count().max(heard.chars().count());
    a == b || edit_distance(name, heard) * 2 <= longest || (a.chars().count() >= 3 && edit_distance(&a, &b) <= 1)
}

/// The first `n` characters of `s`.
fn first_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// What [`unheard_lead`] found at the start of a hinted transcript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lead {
    /// Nothing was heard without the prompt: a short transcript was all made up.
    AllMadeUp,
    /// The hinted transcript's first `n` words weren't heard; the plain
    /// one's first `m` words were heard and lost by the hinted one.
    Cut { n: usize, m: usize },
}

/// `hinted` is what the model wrote with the hints as its prompt, `plain`
/// what it wrote for the same audio with no prompt at all. When the plain one
/// starts where the hinted one goes on after its first few words, and a hint
/// is among those words, they were read off the prompt, not heard: returns
/// the transcript without them (with the plain one's own first word when it
/// heard one the hinted one lost). `None` leaves `hinted` as it is: the plain
/// one heard the name too, spelled its own way, the two don't line up well
/// enough to tell, or they only differ in a first word or two with no hint
/// among them ("I need" and "Hi, need"), as two hearings of the same audio
/// often do. Dropping a real word is worse than keeping a made-up one.
pub fn drop_read_back_lead(hinted: &str, plain: &str, terms: &[String]) -> Option<String> {
    let lead = unheard_lead(hinted, plain)?;
    let said = bare_words(hinted);
    let cut = match lead {
        Lead::AllMadeUp => said.len(),
        Lead::Cut { n, .. } => n,
    };
    let gone = said[..cut].iter().map(|(t, _)| *t).collect::<Vec<_>>().join(" ");
    let gone = normalize(&gone);
    let words: Vec<&str> = gone.split(' ').filter(|w| !w.is_empty()).collect();
    let has_hint = (0..words.len()).any(|i| terms.iter().any(|t| term_at(&words[i..], t)));
    has_hint.then(|| without_lead(hinted, plain, lead))
}

fn unheard_lead(hinted: &str, plain: &str) -> Option<Lead> {
    let hinted_words = bare_words(hinted);
    let plain_words = bare_words(plain);
    if hinted_words.is_empty() {
        return None;
    }
    if is_filler(plain) || plain_words.is_empty() {
        // Nothing heard without the prompt: a short transcript was all made up.
        return (hinted_words.len() <= 4).then_some(Lead::AllMadeUp);
    }
    let hw: Vec<&str> = hinted_words.iter().map(|(_, w)| w.as_str()).collect();
    let pw: Vec<&str> = plain_words.iter().map(|(_, w)| w.as_str()).collect();
    // The plain transcript heard the name too: it was said.
    if sounds_alike(hw[0], pw[0]) || sounds_alike(hw[0], &first_chars(&pw.concat(), hw[0].chars().count())) {
        return None;
    }
    for n in 1..hw.len().min(5) {
        let rest = hw[n..].concat();
        for m in 0..pw.len().min(2) {
            let theirs = pw[m..].concat();
            let len = rest.chars().count().min(theirs.chars().count()).min(16);
            let same = if len < 6 {
                // Too little left to compare loosely: all of it must agree.
                rest == theirs
            } else {
                edit_distance(&first_chars(&rest, len), &first_chars(&theirs, len)) <= len / 8
            };
            if same {
                // A word only the plain one has up front that sounds like
                // one of those it would take off: the name was heard after
                // all ("Luvi lights..." for "So Luvee lights...").
                if pw[..m].iter().any(|p| hw[..n].iter().any(|h| sounds_alike(h, p))) {
                    return None;
                }
                return Some(Lead::Cut { n, m });
            }
        }
    }
    None
}

/// `hinted` without the start [`unheard_lead`] found.
fn without_lead(hinted: &str, plain: &str, lead: Lead) -> String {
    let Lead::Cut { n, m } = lead else { return String::new() };
    let (hinted_words, plain_words) = (bare_words(hinted), bare_words(plain));
    let kept = plain_words[..m].iter().chain(&hinted_words[n..]).map(|(t, _)| *t).collect::<Vec<_>>().join(" ");
    let kept = kept.trim_start_matches(|c: char| !c.is_alphanumeric()).to_string();
    let starts_upper = hinted.chars().find(|c| c.is_alphabetic()).is_some_and(char::is_uppercase);
    let mut chars = kept.chars();
    match chars.next() {
        Some(c) if starts_upper => c.to_uppercase().chain(chars).collect(),
        Some(c) => std::iter::once(c).chain(chars).collect(),
        None => String::new(),
    }
}

// ---- other writing systems ---------------------------------------------------
//
// With the language left on auto, Whisper guesses the language of each piece
// on its own. On a quiet tail or a breath it often guesses Japanese, Chinese,
// Korean or Russian and writes the sign-off line of the videos it learned on:
// "ありがとうございました。", "ご視聴ありがとうございました", "谢谢观看",
// "시청해주셔서 감사합니다", "Продолжение следует". Those land at the end of an
// English dictation. The rules below drop a short sentence written in another
// alphabet than the rest of the dictation.

/// A writing system, told apart by letters (not digits or punctuation).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Script {
    Latin,
    /// Chinese characters and Japanese kana: Japanese mixes them, so one group.
    Cjk,
    Hangul,
    Cyrillic,
    Greek,
    Arabic,
    Hebrew,
    Thai,
    Devanagari,
    Other,
}

fn script_of(c: char) -> Option<Script> {
    if !c.is_alphabetic() {
        return None;
    }
    let u = c as u32;
    Some(match u {
        0x0041..=0x024F | 0x1E00..=0x1EFF | 0xFF21..=0xFF5A => Script::Latin,
        0x0370..=0x03FF | 0x1F00..=0x1FFF => Script::Greek,
        0x0400..=0x052F => Script::Cyrillic,
        0x0590..=0x05FF => Script::Hebrew,
        0x0600..=0x06FF | 0x0750..=0x077F | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => Script::Arabic,
        0x0900..=0x097F => Script::Devanagari,
        0x0E00..=0x0E7F => Script::Thai,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xAC00..=0xD7AF => Script::Hangul,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0xFF66..=0xFF9F | 0x20000..=0x2FFFF => {
            Script::Cjk
        }
        _ => Script::Other,
    })
}

/// The writing system most of `s`'s letters are in, with how many letters it has.
fn main_script(s: &str) -> Option<(Script, usize)> {
    let mut counts: Vec<(Script, usize)> = Vec::new();
    let mut total = 0;
    for sc in s.chars().filter_map(script_of) {
        total += 1;
        match counts.iter_mut().find(|(k, _)| *k == sc) {
            Some((_, n)) => *n += 1,
            None => counts.push((sc, 1)),
        }
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(k, _)| (k, total))
}

/// The writing system a Whisper language code is written in ("auto": unknown).
pub fn language_script(language: &str) -> Option<Script> {
    let l = language.split(['-', '_']).next().unwrap_or("").to_lowercase();
    Some(match l.as_str() {
        "" | "auto" => return None,
        "ja" | "zh" | "yue" => Script::Cjk,
        "ko" => Script::Hangul,
        "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk" | "mn" => Script::Cyrillic,
        "el" => Script::Greek,
        "ar" | "fa" | "ur" | "ps" => Script::Arabic,
        "he" | "yi" => Script::Hebrew,
        "th" => Script::Thai,
        "hi" | "mr" | "ne" | "sa" => Script::Devanagari,
        _ => Script::Latin,
    })
}

/// What Whisper writes on silence in other languages: the sign-off and
/// subtitle-credit lines of the videos it learned on.
fn is_foreign_filler(s: &str) -> bool {
    let t: String = s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    if t.is_empty() {
        return false;
    }
    const LINES: &[&str] = &[
        "ありがとうございました",
        "ありがとうございます",
        "ご視聴ありがとうございました",
        "おやすみなさい",
        "字幕",
        "谢谢观看",
        "謝謝觀看",
        "谢谢",
        "謝謝",
        "感谢观看",
        "請不吝點贊訂閱轉發打賞支持明鏡與點點欄目",
        "请不吝点赞订阅转发打赏支持明镜与点点栏目",
        "감사합니다",
        "고맙습니다",
        "시청해주셔서감사합니다",
        "продолжениеследует",
        "субтитры",
        "спасибо",
        "спасибозапросмотр",
    ];
    LINES.iter().any(|l| t == *l || (t.starts_with(*l) && t.chars().count() <= l.chars().count() + 12))
        || t.starts_with("字幕")
        || t.starts_with("субтитры")
        || t.starts_with("редактор субтитров")
        || t.contains("amaraorg")
}

/// Splits after sentence-ending punctuation (Latin and CJK), keeping it.
fn sentences(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = s.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(c, '.' | '!' | '?' | '。' | '！' | '？' | '…' | '\n') {
            // Keep a run of enders ("?!", "...", "。」") together.
            let mut end = i + c.len_utf8();
            while let Some(&(j, d)) = chars.peek() {
                if matches!(d, '.' | '!' | '?' | '。' | '！' | '？' | '…' | '」' | '』' | '"' | '\'' | ')') {
                    end = j + d.len_utf8();
                    chars.next();
                } else {
                    break;
                }
            }
            out.push(&s[start..end]);
            start = end;
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out.into_iter().filter(|p| !p.trim().is_empty()).collect()
}

/// The longest sentence in another writing system that still counts as a
/// made-up line (letters). Longer ones are someone switching language.
const STRAY_MAX_LETTERS: usize = 40;

/// Takes out of `text` the short sentences written in another writing system
/// than the dictation: the one `reference` (what was said before in this
/// dictation) is mostly in, else the one the chosen `language` is written in,
/// else the one most of `text` is in. A sign-off line Whisper is known to
/// make up ("ありがとうございました。") goes whatever its length. With nothing
/// to compare against (one sentence, language on auto, nothing before), only
/// such known lines are dropped. Returns what is left ("" when nothing).
pub fn drop_stray_script(text: &str, language: &str, reference: Option<&str>) -> String {
    let t = text.trim();
    let parts = sentences(t);
    let own = main_script(t);
    // The alphabet known from outside this transcript: what was said before,
    // else the language chosen in Settings.
    let known = reference
        .and_then(main_script)
        .filter(|(_, letters)| *letters >= 6)
        .map(|(s, _)| s)
        .or_else(|| language_script(language));
    let expected = known.or_else(|| if parts.len() >= 2 { own.map(|(s, _)| s) } else { None });
    let Some(expected) = expected else {
        return if is_foreign_filler(t) && own.is_some_and(|(s, _)| s != Script::Latin) {
            String::new()
        } else {
            drop_stray_edges(t, None)
        };
    };
    let keep: Vec<&str> = parts
        .iter()
        .copied()
        .filter(|p| match main_script(p) {
            Some((s, letters)) if s != expected => !(letters <= STRAY_MAX_LETTERS || is_foreign_filler(p)),
            _ => true,
        })
        .collect();
    let kept = if keep.len() == parts.len() { t.to_string() } else { keep.concat().trim().to_string() };
    drop_stray_edges(&kept, known)
}

/// Latin letters a transcript must hold, when nothing else says which
/// alphabet the dictation is in, before a word in another alphabet at its
/// start or end is judged made up.
const EDGE_MIN_LATIN: usize = 12;

/// Separators between a made-up word and the real ones next to it.
fn is_edge_separator(c: char) -> bool {
    c.is_whitespace() || ",.!?;:、。，！？；：…-–—".contains(c)
}

/// Takes a word or two in another alphabet off the very start of a Latin
/// transcript, and off its very end when punctuation sets them apart:
/// "はい OK, this is a side project." -> "OK, this is a side project." Whisper,
/// with the language on auto, guesses the language from the first sound it
/// hears, and a breath or a short "hi" or "hey" reads as Japanese "はい".
/// Not sentences of their own, so [`drop_stray_script`]'s sentence rule
/// can't see them. `known` is the alphabet the dictation is known to be in
/// (what came before, or the language chosen); without it, the transcript
/// itself must be plainly Latin. Only ever takes another alphabet out of a
/// Latin transcript: Japanese, Chinese or Russian text keeps its "OK" and
/// "iPhone". Words with digits stay ("3時").
fn drop_stray_edges(text: &str, known: Option<Script>) -> String {
    if known.is_some_and(|s| s != Script::Latin) {
        return text.to_string();
    }
    let is_latin = |c: char| script_of(c) == Some(Script::Latin);
    let (Some(first), Some(last)) = (text.find(is_latin), text.char_indices().rev().find(|(_, c)| is_latin(*c))) else {
        return text.to_string();
    };
    let body_end = last.0 + last.1.len_utf8();
    let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count();
    let has_digit = |s: &str| s.chars().any(|c| c.is_numeric());

    // The start: everything before the first Latin letter.
    let lead = &text[..first];
    let drop_lead = letters(lead) > 0 && !has_digit(lead);

    // The end: what follows the last Latin letter, once punctuation (not
    // just a space) has closed the Latin words: "done. はい", not "said こんにちは".
    let after = &text[body_end..];
    let gap_len = after.find(|c: char| !is_edge_separator(c)).unwrap_or(after.len());
    let (gap, trail) = after.split_at(gap_len);
    let drop_trail = letters(trail) > 0 && !has_digit(trail) && gap.chars().any(|c| !c.is_whitespace());

    if !drop_lead && !drop_trail {
        return text.to_string();
    }
    let start = if drop_lead { first } else { 0 };
    let end = if drop_trail { body_end + gap_len } else { text.len() };
    let body = &text[start..end];
    let dropped = if drop_lead { letters(lead) } else { 0 } + if drop_trail { letters(trail) } else { 0 };
    if dropped > STRAY_MAX_LETTERS || !main_script(body).is_some_and(|(s, _)| s == Script::Latin) {
        return text.to_string();
    }
    if known.is_none() {
        let latin = body.chars().filter(|c| is_latin(*c)).count();
        if latin < EDGE_MIN_LATIN || latin < 3 * dropped {
            return text.to_string();
        }
    }
    let mut kept = body.trim().to_string();
    if drop_trail {
        // Keep the Latin sentence's own end ("done."), not a comma before the cut.
        let end_mark = gap.trim().chars().next().filter(|c| matches!(c, '.' | '!' | '?' | '…'));
        kept = kept.trim_end_matches(is_edge_separator).to_string();
        if let Some(c) = end_mark {
            kept.push(c);
        }
    }
    kept
}

// ---- pauses ---------------------------------------------------------------------
//
// A long dictation is cut into pieces where the speaker pauses, and each piece
// is transcribed on its own. The speech model doesn't know more is coming, so
// it ends every piece as if the sentence were over: a period, a question mark
// when the voice rose, or "..." when it trailed off, and the next piece starts
// with a capital. Within a piece it also writes a thinking pause as "...".
// These rules put back the punctuation the words call for.

/// Joins the pieces of a long dictation in order, skipping empty ones, and
/// mends the punctuation where they meet. Also used on a single transcript to
/// turn its pause "..." into real punctuation.
pub fn join_parts(parts: &[String]) -> String {
    let mut j = Joiner::default();
    let mut out: String = parts.iter().filter_map(|p| j.push(p)).collect();
    out.push_str(&j.finish());
    out
}

/// Joins pieces one at a time, so live typing can type each as it arrives.
/// A piece's own end punctuation is held back until the next one shows
/// whether the sentence really ended there. `push` outputs, followed by
/// `finish`, add up to exactly [`join_parts`].
#[derive(Debug, Default, Clone)]
pub struct Joiner {
    text: String,
    held: String,
    started: bool,
}

impl Joiner {
    /// What to add for the next piece (starting with the separator from the
    /// one before), or None if it has no words.
    pub fn push(&mut self, piece: &str) -> Option<String> {
        let piece = smooth_pauses(piece);
        if !piece.chars().any(char::is_alphanumeric) {
            return None;
        }
        let (body, end) = split_end(&piece);
        let add = if self.started {
            let (sep, next) = join_at_pause(&self.text, &self.held, &body, true);
            format!("{sep}{next}")
        } else {
            body
        };
        self.started = true;
        self.held = end;
        self.text.push_str(&add);
        Some(add)
    }

    /// The end of the last piece: its own punctuation, with a trailing "..."
    /// (the speaker just stopped) made a period.
    pub fn finish(&self) -> String {
        if self.held.contains("..") {
            if self.held.contains('?') && asks(&self.text) { "?".into() } else { ".".into() }
        } else {
            self.held.clone()
        }
    }
}

/// The `prompt` for a Whisper-style model: the spelling hints, then the end
/// of what was said just before this piece, without its final punctuation.
/// Whisper reads the prompt as the text right before the audio, so a piece
/// that carries a sentence on comes back starting in lower case.
pub fn whisper_prompt(dictionary: &[String], before: Option<&str>) -> String {
    let hints = dictionary.iter().map(|t| t.trim()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(", ");
    let context = before.map(|b| {
        let (body, _) = split_end(&smooth_pauses(b));
        // About the last 40 words: Whisper only reads the end of a long prompt.
        let chars: Vec<char> = body.chars().collect();
        let from = chars.len().saturating_sub(240);
        let tail: String = chars[from..].iter().collect();
        let tail = if from > 0 { tail.split_once(' ').map_or(tail.clone(), |(_, t)| t.to_string()) } else { tail };
        tail.trim().to_string()
    });
    match (hints.is_empty(), context.filter(|c| !c.is_empty())) {
        (true, None) => String::new(),
        (false, None) => hints,
        (true, Some(c)) => c,
        (false, Some(c)) => format!("{hints}. {c}"),
    }
}

/// A transcript that only repeats the text it was given as context (three
/// words or more): the model read its prompt back instead of the audio.
pub fn repeats_context(text: &str, before: Option<&str>) -> bool {
    let said = normalize(text);
    if said.split(' ').filter(|w| !w.is_empty()).count() < 3 {
        return false;
    }
    before.is_some_and(|b| format!(" {} ", normalize(b)).contains(&format!(" {said} ")))
}

/// Turns each "..." inside a transcript into the punctuation the words call
/// for: nothing when the sentence carries on, a period (or question mark)
/// when a new one starts. A "..." at the very end is left for the next piece.
pub fn smooth_pauses(text: &str) -> String {
    let text = text.replace('…', "...");
    let mut rest = text.trim().trim_start_matches(|c: char| c == '.' || c.is_whitespace()).to_string();
    let mut out = String::new();
    while let Some(i) = rest.find("..") {
        let left = rest[..i].trim_end();
        let right = rest[i..].trim_start_matches('.').trim_start();
        if !right.chars().any(char::is_alphanumeric) {
            out.push_str(left);
            out.push_str("...");
            out.push_str(right);
            return out;
        }
        out.push_str(left);
        let held = if out.ends_with('?') {
            out.pop();
            "?..."
        } else {
            "..."
        };
        let (sep, next) = join_at_pause(&out, held, right, false);
        out.push_str(&sep);
        rest = next;
    }
    out.push_str(&rest);
    out
}

/// Splits a piece's end punctuation off: "We could go." -> ("We could go", ".").
/// An abbreviation keeps its period ("Mr.", "U.S.").
fn split_end(piece: &str) -> (String, String) {
    let is_end = |c: char| ".?!…,;:".contains(c) || c.is_whitespace();
    let body = piece.trim_end_matches(is_end);
    let mut end: String = piece[body.len()..].chars().filter(|c| !c.is_whitespace()).collect();
    let mut body = body.to_string();
    if end.starts_with('.') && !end.starts_with("..") {
        let last = body.rsplit(char::is_whitespace).next().unwrap_or("").to_lowercase();
        if last.contains('.') || ABBREVIATIONS.contains(&last.as_str()) {
            body.push('.');
            end.remove(0);
        }
    }
    (body, end)
}

/// The separator to put between `before` and `next` where the speaker paused
/// and the model wrote `held` ("." "?" "..." or nothing), and `next` with
/// its capital dropped when the sentence carries on. `seam`: the pause was a
/// cut between pieces, so the model never heard what came after it.
fn join_at_pause(before: &str, held: &str, next: &str, seam: bool) -> (String, String) {
    let trimmed = next.trim_start();
    // The model carried the sentence on itself (", and then...").
    if trimmed.starts_with([',', ';', ':']) {
        return (String::new(), trimmed.to_string());
    }
    let led_by_dots = trimmed.starts_with(['.', '…']);
    let next = trimmed.trim_start_matches(|c: char| c == '.' || c == '…' || c.is_whitespace());
    let dots = held.contains("..") || held.contains('…') || led_by_dots;
    let held_stop = held.replace("...", "").replace("..", "").replace('…', "");
    let soft: String = held_stop.chars().filter(|c| ",;:".contains(*c)).collect();
    let question = held.contains('?');
    let bang = held_stop.contains('!');
    let stops = question || bang || held_stop.contains('.');

    let first = first_word(next).to_lowercase().replace('’', "'");
    let last = last_word(before);
    let starts_lower = next.chars().next().is_some_and(char::is_lowercase);
    // Sure signs the sentence goes on: no full stop at all, a seam that
    // trailed off, a small word first, or a word nobody ends a sentence on.
    let sure = (!stops && !dots) || (dots && seam) || starts_lower || NO_END.contains(&last.as_str());
    // A word that usually links two parts of one sentence ("and", "because").
    let likely = CONTINUE.contains(&first.as_str());
    let meant = bang || (question && asks(before));
    if sure || (likely && !meant) {
        return (format!("{soft} "), lower_common(next));
    }
    // A sentence that trailed off ("what do you think...") can still be a question.
    let mark = if bang {
        "!"
    } else if (question || dots) && asks(before) {
        "?"
    } else {
        "."
    };
    (format!("{mark} "), capitalize_first(next))
}

/// Whether the last sentence of `text` reads as a question: it opens with a
/// question word ("what", "can", "did"...) or ends with a tag (", right",
/// ", isn't it"). A statement said with a rising voice doesn't count.
fn asks(text: &str) -> bool {
    let sentence = text.rsplit(['.', '?', '!']).next().unwrap_or(text);
    let words: Vec<String> = normalize(&sentence.replace('’', "'")).split(' ').filter(|w| !w.is_empty()).map(String::from).collect();
    let mut opening = words.iter().skip_while(|w| LEAD_IN.contains(&w.as_str()));
    if opening.next().is_some_and(|w| QUESTION_STARTS.contains(&w.as_str())) {
        return true;
    }
    let Some((_, tag)) = sentence.rsplit_once(',') else { return false };
    let tag: Vec<String> = normalize(&tag.replace('’', "'")).split(' ').filter(|w| !w.is_empty()).map(String::from).collect();
    match tag.as_slice() {
        [w] => TAGS.contains(&w.as_str()),
        [a, b] => QUESTION_STARTS.contains(&a.as_str()) && PRONOUNS.contains(&b.as_str()) || (a == "or" && b == "not"),
        _ => false,
    }
}

fn first_word(s: &str) -> &str {
    let end = s.find(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’')).unwrap_or(s.len());
    &s[..end]
}

fn last_word(s: &str) -> String {
    let t = s.trim_end_matches(|c: char| !c.is_alphanumeric());
    let start = t.rfind(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’')).map_or(0, |i| i + t[i..].chars().next().map_or(1, char::len_utf8));
    t[start..].to_lowercase().replace('’', "'")
}

/// Drops the capital the model gave a piece's first word, only for everyday
/// words (never "I", a name, or an acronym).
fn lower_common(s: &str) -> String {
    let word = first_word(s);
    let mut cs = word.chars();
    let Some(c) = cs.next() else { return s.to_string() };
    let lower = word.to_lowercase().replace('’', "'");
    if !c.is_uppercase() || cs.any(char::is_uppercase) || lower == "i" || lower.starts_with("i'") || !EVERYDAY.contains(&lower.as_str()) {
        return s.to_string();
    }
    c.to_lowercase().chain(s[c.len_utf8()..].chars()).collect()
}

fn capitalize_first(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) if c.is_lowercase() => c.to_uppercase().chain(cs).collect(),
        _ => s.to_string(),
    }
}

const ABBREVIATIONS: &[&str] = &["mr", "mrs", "ms", "dr", "st", "jr", "sr", "vs", "etc", "inc", "ltd", "co", "prof", "approx", "dept", "est"];

/// Words a sentence doesn't end on: when a piece ends on one, it was cut mid-sentence.
const NO_END: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "because", "cause", "of", "to", "with", "from", "into", "onto", "than", "my",
    "your", "our", "their", "its", "i", "if", "whether", "although", "unless", "um", "uh", "very",
];

/// Words that usually join two parts of one sentence.
const CONTINUE: &[&str] = &[
    "and", "or", "but", "because", "cause", "than", "of", "which", "nor", "plus", "whereas", "to", "with", "from", "into", "onto",
];

/// Filler that can come before a question word: "so what do we do".
const LEAD_IN: &[&str] = &["and", "but", "so", "or", "well", "okay", "ok", "then", "um", "uh", "also", "like", "hey", "now", "oh", "alright", "yeah"];

const QUESTION_STARTS: &[&str] = &[
    "who", "whom", "whose", "what", "what's", "when", "where", "where's", "why", "how", "how's", "which", "is", "isn't",
    "are", "aren't", "am", "was", "wasn't", "were", "weren't", "do", "don't", "does", "doesn't", "did", "didn't", "can",
    "can't", "could", "couldn't", "would", "wouldn't", "will", "won't", "should", "shouldn't", "shall", "may", "might",
    "have", "haven't", "has", "hasn't", "had", "hadn't", "any", "anyone", "anybody", "anything", "who's",
];

const TAGS: &[&str] = &["right", "okay", "ok", "yeah", "huh", "eh", "correct", "no", "yes", "true", "really"];

const PRONOUNS: &[&str] = &["it", "you", "we", "they", "he", "she", "i", "there", "that", "this"];

/// Everyday words whose capital, at the start of a piece, only came from the cut.
pub(crate) const EVERYDAY: &[&str] = &[
    "a", "an", "the", "and", "or", "but", "because", "cause", "so", "than", "then", "of", "to", "with", "without", "from",
    "into", "onto", "in", "on", "at", "by", "for", "about", "after", "before", "over", "under", "up", "down", "out", "off",
    "through", "around", "between", "if", "when", "while", "where", "which", "who", "what", "why", "how", "that", "this",
    "these", "those", "there", "here", "it", "it's", "its", "we", "we're", "we'll", "we've", "you", "you're", "you'll",
    "your", "they", "they're", "their", "them", "he", "he's", "she", "she's", "him", "her", "his", "me", "my", "us", "our",
    "is", "isn't", "are", "aren't", "was", "wasn't", "were", "be", "been", "being", "have", "has", "had", "do", "does",
    "did", "don't", "doesn't", "didn't", "will", "won't", "would", "can", "can't", "could", "should", "may", "might",
    "must", "not", "no", "just", "also", "still", "even", "only", "really", "actually", "maybe", "probably", "already",
    "all", "some", "any", "every", "each", "more", "most", "other", "another", "much", "many", "very", "too", "again",
    "now", "today", "tomorrow", "yesterday", "get", "got", "go", "going", "went", "come", "make", "made", "take", "put",
    "see", "say", "said", "tell", "told", "think", "know", "want", "need", "like", "look", "use", "try", "give", "keep",
    "let", "let's", "that's", "there's", "what's", "one", "two", "three", "first", "next", "last", "new", "good", "great",
    "nice", "well", "right", "okay", "yes", "yeah", "something", "anything", "everything", "nothing", "someone", "everyone",
    "people", "thing", "things", "time", "way", "day", "week", "year", "work", "plus", "nor", "whereas", "whether",
    "although", "unless", "since", "until", "once", "though",
];

/// Phrases that legitimately make the cleanup drop earlier words.
const EDIT_CUES: [&str; 9] =
    ["scratch that", "delete that", "strike that", "never mind", "nevermind", "no wait", "i mean", "actually", "sorry"];

/// Keeps the model's text only if it still looks like the dictation, not a
/// refusal, an answer to it, or a shortened version of it.
pub fn accept_cleanup(raw: &str, cleaned: String) -> String {
    let t = cleaned.replace("<dictation>", "").replace("</dictation>", "");
    let t = t.trim();
    if t.is_empty() {
        return raw.to_string();
    }
    let lower = t.to_lowercase().replace('’', "'");
    let raw_lower = raw.to_lowercase().replace('’', "'");
    const REPLIES: [&str; 8] = [
        "i'm sorry", "i am sorry", "sorry, but", "i can't", "i cannot", "i won't", "as an ai", "i'm unable",
    ];
    let reply = REPLIES.iter().any(|p| lower.starts_with(p) && !raw_lower.contains(p));
    let ballooned = t.chars().count() > raw.chars().count() * 2 + 60;
    if reply || ballooned || dropped_words(raw, t) {
        raw.to_string()
    } else {
        t.to_string()
    }
}

/// True when the cleanup threw away much more than filler words. Removing
/// "um", "like" and repeats rarely costs more than a third of the words; a
/// spoken correction ("scratch that", "I mean") can cost more, but never
/// almost everything.
pub fn dropped_words(raw: &str, cleaned: &str) -> bool {
    let before = content_words(raw);
    if before < 6 {
        return false;
    }
    let after = word_count(cleaned) as f32;
    let said = normalize(raw);
    let corrected = EDIT_CUES.iter().any(|c| said.contains(c));
    let keep = if corrected { 0.35 } else { 0.6 };
    after < before as f32 * keep
}

/// Words the cleanup is supposed to remove: fillers and stutters.
const FILLERS: [&str; 18] = [
    "um", "umm", "uh", "uhm", "erm", "er", "ah", "hmm", "mm", "like", "so", "well", "basically", "literally", "just",
    "okay", "yeah", "right",
];

/// Words that carry meaning: everything except fillers ("um", "you know")
/// and stutters ("we we").
pub fn content_words(raw: &str) -> usize {
    let said = normalize(raw).replace("you know", " ").replace("i mean", " ").replace("kind of", " ").replace("sort of", " ");
    let mut n = 0;
    let mut last = "";
    for w in said.split_whitespace() {
        if FILLERS.contains(&w) || w == last {
            continue;
        }
        n += 1;
        last = w;
    }
    n
}

/// One Backspace per grapheme. This also counts a Windows line break once.
pub fn backspaces_for(text: &str) -> usize {
    use unicode_segmentation::UnicodeSegmentation;
    text.graphemes(true).count()
}

pub(crate) fn line_endings(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// A matching byte suffix alone isn't enough. A combining mark or part of
/// an emoji may belong to a grapheme that starts in the user's own writing.
/// Don't discard invisible characters either, since those can take a key.
pub fn exact_suffix(before: &str, typed: &str) -> bool {
    use unicode_segmentation::UnicodeSegmentation;
    let before = line_endings(before);
    let typed = line_endings(typed);
    !typed.is_empty() && before.strip_suffix(&typed).is_some_and(|prefix| {
        before.grapheme_indices(true).any(|(i, _)| i == prefix.len())
    })
}

/// Rich text editors can render a space as a nonbreaking space. Compare
/// whole graphemes one for one and keep the actual suffix for the stricter
/// check immediately before each deletion. Never trim or drop characters.
pub fn live_suffix<'a>(before: &'a str, typed: &str) -> Option<&'a str> {
    use unicode_segmentation::UnicodeSegmentation;
    let mut screen = before.grapheme_indices(true).rev();
    let mut start = None;
    for expected in typed.graphemes(true).rev() {
        let (offset, actual) = screen.next()?;
        if actual != expected && !matches!((actual, expected),
            ("\u{a0}", " ") | ("\r" | "\r\n" | "\n", "\r" | "\r\n" | "\n")
        ) {
            return None;
        }
        start = Some(offset);
    }
    start.map(|i| &before[i..])
}

/// What's left of the joined dictation after the first `typed_pieces` pieces
/// were typed live: the separator first, then the rest, then the held end
/// punctuation. Typed text followed by this is exactly [`join_parts`].
pub fn untyped_after(parts: &[String], typed_pieces: usize) -> String {
    let mut j = Joiner::default();
    let mut out = String::new();
    for (i, p) in parts.iter().enumerate() {
        if let Some(add) = j.push(p) {
            if i >= typed_pieces {
                out.push_str(&add);
            }
        }
    }
    out.push_str(&j.finish());
    out
}

/// What to do at the end of a dictation that was typed live.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    /// Backspaces to send first (only after checking it's safe).
    pub erase: usize,
    pub text: String,
    /// What to add instead if erasing isn't safe: the words that were never
    /// typed, so nothing is lost and nothing of the user's is touched.
    pub fallback: String,
}

/// After live typing, the least change that turns what's in the app into the
/// final text: add the missing end, or replace only from the first change.
/// If the user moved to another app, only the untyped words are added, and
/// nothing is erased.
pub fn live_replacement(typed: &str, final_text: &str, untyped: &str, same_app: bool, space_after: bool) -> Replacement {
    // `untyped` already starts with its separator from the typed text.
    let mut fallback = untyped.to_string();
    if space_after && !fallback.is_empty() {
        fallback.push(' ');
    }
    if typed.is_empty() {
        return Replacement { erase: 0, text: final_text.to_string(), fallback };
    }
    if let Some(rest) = final_text.strip_prefix(typed) {
        return Replacement { erase: 0, text: rest.to_string(), fallback };
    }
    if !same_app {
        return Replacement { erase: 0, text: fallback.clone(), fallback };
    }
    // A comma near the end shouldn't require erasing paragraphs of text.
    // Compare complete graphemes so the cut can't split an accent or emoji.
    use unicode_segmentation::UnicodeSegmentation;
    let prefix = typed.graphemes(true).zip(final_text.graphemes(true))
        .take_while(|(a, b)| a == b)
        .map(|(g, _)| g.len())
        .sum::<usize>();
    Replacement { erase: backspaces_for(&typed[prefix..]), text: final_text[prefix..].to_string(), fallback }
}

/// Where the words typed while talking stand, judged from the text before
/// the cursor at the end of the dictation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnScreen {
    /// Exactly what was typed, right before the cursor.
    Exact,
    /// Some of it is there, but changed (the app reformatted it, or the user
    /// typed or moved since).
    Changed,
    /// None of it is there: the pastes never landed.
    Missing,
}

/// Compares the text before the cursor with what live typing typed.
/// `Missing` only when neither the first nor the last words typed can be
/// found, so a reformatted or edited line still counts as there.
pub fn live_text_state(before_cursor: &str, typed: &str) -> OnScreen {
    if live_suffix(before_cursor, typed).is_some() {
        return OnScreen::Exact;
    }
    let screen = format!(" {} ", normalize(before_cursor));
    let words: Vec<&str> = typed.split_whitespace().collect();
    let words: Vec<String> = words.iter().map(|w| normalize(w)).filter(|w| !w.is_empty()).collect();
    if words.is_empty() {
        return OnScreen::Changed;
    }
    let n = words.len().min(4);
    let first = format!(" {} ", words[..n].join(" "));
    let last = format!(" {} ", words[words.len() - n..].join(" "));
    if screen.contains(&first) || screen.contains(&last) {
        OnScreen::Changed
    } else {
        OnScreen::Missing
    }
}

/// The last step of a dictation that was typed live, once the screen has
/// been checked (`seen`; `None` when it couldn't be read). `whole` is the
/// final text. Erase `erase` characters, then paste `text`; if erasing isn't
/// possible after all, paste `fallback` instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndPlan {
    pub erase: usize,
    pub text: String,
    pub fallback: String,
    /// The live text stays as it is and only the rest is added.
    pub kept: bool,
    /// What the step does, for the diagnostics log.
    pub what: &'static str,
}

pub fn end_plan(r: Replacement, seen: Option<OnScreen>, whole: &str) -> EndPlan {
    match seen {
        // None of the live text made it into the app: type everything.
        Some(OnScreen::Missing) => {
            EndPlan { erase: 0, text: whole.to_string(), fallback: whole.to_string(), kept: false, what: "typed all of it" }
        }
        // Exactly there: safe to swap it for the polished version.
        Some(OnScreen::Exact) if r.erase > 0 => {
            EndPlan { erase: r.erase, text: r.text, fallback: r.fallback, kept: false, what: "erased and replaced" }
        }
        // Changed or unreadable: never erase, only add what's missing.
        _ if r.erase > 0 => EndPlan { erase: 0, text: r.fallback.clone(), fallback: r.fallback, kept: true, what: "kept it and added the rest" },
        // The live text is the start of the final text: add the end.
        _ => EndPlan { erase: 0, text: r.text, fallback: r.fallback, kept: false, what: "added the rest" },
    }
}

/// A stitched transcript far shorter than the talking in the recording
/// means a piece went missing: better to transcribe the whole recording
/// again than to type half of what was said. People speak about 2.5 words a
/// second; this only fires below a fifth of that.
pub fn looks_incomplete(transcript: &str, voiced_ms: u32) -> bool {
    let voiced_s = voiced_ms as f32 / 1000.0;
    voiced_s >= 6.0 && (word_count(transcript) as f32) < voiced_s * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_nonbreaking_spaces_still_allow_the_polished_comma() {
        let typed = "If it rains we can";
        let whole = "If it rains, we can stay inside.";
        let rendered = "Notes: If it rains\u{a0}we can";
        let r = live_replacement(typed, whole, " stay inside.", true, false);
        let plan = end_plan(r, Some(live_text_state(rendered, typed)), whole);
        assert_eq!(plan.text, ", we can stay inside.");
        assert_eq!(plan.erase, backspaces_for(" we can"));
        assert_eq!(live_suffix(rendered, typed), Some("If it rains\u{a0}we can"));
        assert_eq!(live_suffix("Café\r\n👩🏽‍💻", "\n👩🏽‍💻"), Some("\r\n👩🏽‍💻"));
        assert_eq!(live_suffix("👩🏽‍💻", "💻"), None);
        assert_eq!(live_suffix("Cafe\u{301}", "\u{301}"), None);
        assert_eq!(live_suffix("x", ""), None);
        // Undo and the last check before deletion must still be literal.
        assert!(!exact_suffix(rendered, typed));
        for changed in ["If it rains\u{200b} we can", "If it rains  we can", "If it rains we can!"] {
            assert_ne!(live_text_state(changed, typed), OnScreen::Exact);
        }
    }

    #[test]
    fn cleanup_guard() {
        assert_eq!(accept_cleanup("yes merge it all", "I’m sorry, but I can’t comply with that.".into()), "yes merge it all");
        assert_eq!(accept_cleanup("yes merge it all", "Yes, merge it all.".into()), "Yes, merge it all.");
        assert_eq!(accept_cleanup("i'm sorry i can't make it", "I'm sorry, I can't make it.".into()), "I'm sorry, I can't make it.");
        assert_eq!(accept_cleanup("hi", "<dictation>Hi.</dictation>".into()), "Hi.");
    }

    #[test]
    fn cleanup_may_not_drop_the_start() {
        let raw = "so I was thinking we could move the meeting to Thursday and then also invite the design team to the review";
        let cut = "Invite the design team to the review.";
        assert_eq!(accept_cleanup(raw, cut.into()), raw);
        let tidy = "So I was thinking we could move the meeting to Thursday, and also invite the design team to the review.";
        assert_eq!(accept_cleanup(raw, tidy.into()), tidy);
    }

    #[test]
    fn cleanup_may_apply_a_spoken_correction() {
        let raw = "let's meet at three on the patio scratch that let's meet at four inside";
        let fixed = "Let's meet at four inside.";
        assert_eq!(accept_cleanup(raw, fixed.into()), fixed);
    }

    #[test]
    fn fillers_are_fine_to_drop() {
        let raw = "um so like I uh I think we we should um you know ship it today";
        let clean = "I think we should ship it today.";
        assert_eq!(accept_cleanup(raw, clean.into()), clean);
    }

    #[test]
    fn counts_meaningful_words() {
        assert_eq!(content_words("um so like I uh I think we we should um you know ship it today"), 7);
        assert_eq!(content_words("ship it today"), 3);
    }

    #[test]
    fn normalizes_for_matching() {
        assert_eq!(normalize("My address."), "my address");
        assert_eq!(normalize("  Sign-off, please! "), "sign off please");
    }

    #[test]
    fn spots_the_dictionary_read_back() {
        let terms: Vec<String> = ["Tauri", "Okonkwo", "Juniper Decks", "Groq"].iter().map(|s| s.to_string()).collect();
        // Silence: Whisper reads the hint list back.
        assert!(is_prompt_echo("Tauri, Okonkwo, Juniper Decks, Groq.", &terms, None));
        assert!(is_prompt_echo("Groq, Tauri, Okonkwo", &terms, Some(5000)));
        assert!(is_prompt_echo("Okonkwo. Groq.", &terms, Some(600)));
        assert!(is_prompt_echo("Juniper Decks", &terms, Some(0)));
        // A name or two said on purpose stays.
        assert!(!is_prompt_echo("Juniper Decks", &terms, Some(900)));
        assert!(!is_prompt_echo("Okonkwo Groq", &terms, Some(1800)));
        assert!(!is_prompt_echo("Okonkwo Groq", &terms, None));
        assert!(!is_prompt_echo("Okonkwo", &terms, None));
        // Real sentences that use the words stay.
        assert!(!is_prompt_echo("Send the Tauri build to Okonkwo.", &terms, Some(0)));
        assert!(!is_prompt_echo("Juniper", &[], Some(0)));
        assert!(!is_prompt_echo("", &terms, Some(0)));
    }

    #[test]
    fn strips_what_the_model_read_back() {
        let terms: Vec<String> = ["Tauri", "Okonkwo", "Juniper Decks", "Groq", "CommaBird", "Wispr"].iter().map(|s| s.to_string()).collect();
        let s = |t: &str| strip_echo(t, &terms, None, None);
        // The whole list, or most of it, with a stray word or a misspelling.
        assert_eq!(s("Tauri, Okonkwo, Juniper Decks, Groq, CommaBird, Wispr."), "");
        assert_eq!(s("Tauri, Winterfrd, Juniper Decks, Groq, CommaBird."), "");
        assert_eq!(s("Words: Groq, Tauri, CommaBird, Wispr"), "");
        assert_eq!(s("Thank you. Tauri, Okonkwo, Groq."), "");
        // Read back, then real words: keep the real words.
        assert_eq!(s("Tauri, Okonkwo, Juniper Decks, Groq. Let's ship it today."), "Let's ship it today.");
        assert_eq!(s("so Tauri Okonkwo Groq CommaBird and then we ship"), "so and then we ship");
        // Real sentences with the words stay whole.
        for real in [
            "Send the Tauri build to Okonkwo.",
            "Groq and Tauri and CommaBird are all part of it.",
            "CommaBird uses Groq, which is fast.",
            "Tell Okonkwo that Juniper Decks needs the Groq key.",
            "Wispr, CommaBird and Groq",
        ] {
            assert_eq!(s(real), real, "{real}");
        }
        // Whisper's subtitle credits and sound labels.
        assert_eq!(s("[BLANK_AUDIO]"), "");
        assert_eq!(s("(silence)"), "");
        assert_eq!(s("Subtitles by the Amara.org community"), "");
        assert_eq!(s("Thanks for watching!"), "");
    }

    #[test]
    fn spots_a_hint_near_the_start() {
        let terms: Vec<String> = ["Luvee", "Decks", "Deckolino's", "Juniper Decks", "Winterford", "Fairchild"].iter().map(|s| s.to_string()).collect();
        assert!(hint_near_start("Luvee, Degenerate for my Comma Bird app", &terms));
        assert!(hint_near_start("Deckolino's railing is in.", &terms));
        assert!(hint_near_start("Juniper Decks needs the key", &terms));
        // Read back from a little way into the list.
        assert!(hint_near_start("Taddecko, Winterford, Fairchild. Show me how I connect the sample to this.", &terms));
        assert!(hint_near_start("Hi Luvee", &terms));
        assert!(!hint_near_start("For my CommaBird app, Luvee is fine", &terms));
        assert!(!hint_near_start("We should call Fairchild", &terms));
        assert!(!hint_near_start("Luvees are cheap", &terms));
        assert!(!hint_near_start("", &terms));
        assert!(!hint_near_start("Luvee", &[]));
    }

    #[test]
    fn drops_hints_read_back_ahead_of_what_was_said() {
        let terms: Vec<String> = ["Luvee", "Decks", "Deckolino's", "Deckolino", "Sunlinx", "ETWinterford", "Xubuntu", "Winterford", "Fairchild"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let d = |hinted: &str, plain: &str| drop_read_back_lead(hinted, plain, &terms);
        // A silent first piece came back as hint words, typed
        // live; heard again without hints it's nothing.
        assert_eq!(d("Taddecko, Winterford, Fairchild.", "").as_deref(), Some(""));
        assert_eq!(d("Taddecko, Winterford, Fairchild.", "Thank you.").as_deref(), Some(""));
        // The same, sent whole.
        assert_eq!(
            d("Taddecko, Winterford, Fairchild. Show me how I connect the sample to this.", "Show me how I connect the sample to this.").as_deref(),
            Some("Show me how I connect the sample to this.")
        );
        assert_eq!(d("Luvee, Dessert good morning, Betsy.", "Good morning, Betsy.").as_deref(), Some("Good morning, Betsy."));
        // A name that was said is kept, and so is a first word the two
        // hearings only spell differently.
        assert_eq!(d("Hi Fairchild, the deck is done.", "Hi Palacio's, the deck is done."), None);
        assert_eq!(d("I need Fairchild to call me.", "Hi, need Fairchild to call me."), None);
        assert_eq!(d("So Luvee lights are on sale.", "Luvi lights are on sale."), None);
        assert_eq!(d("Okay Winterford, send it.", "Okay, Wynterford, send it."), None);
        // Words with no hint among them are never what's taken.
        assert_eq!(d("Yes.", ""), None);
    }

    /// The start of `hinted` that `plain` didn't hear, whatever it holds.
    fn drop_unheard_lead(hinted: &str, plain: &str) -> Option<String> {
        unheard_lead(hinted, plain).map(|lead| without_lead(hinted, plain, lead))
    }

    #[test]
    fn drops_the_hint_list_read_back_at_the_start() {
        let d = |hinted: &str, plain: &str| drop_unheard_lead(hinted, plain);
        // A hint list appears before speech. The second pass gets just
        // the words in the recording.
        let said = "Luvee, Degenerate for my Comma Bird app, I asked them to test the new layout so I could try it on both office computers.";
        assert_eq!(
            d(said, "For my CommaBird app, I asked them to test the new layout so I could try it on both office computers.").as_deref(),
            Some("For my Comma Bird app, I asked them to test the new layout so I could try it on both office computers.")
        );
        assert_eq!(d("Luvee the boxes are perfect where they are.", "The boxes are perfect where they are.").as_deref(), Some("The boxes are perfect where they are."));
        assert_eq!(d("Luvee keep the boxes orientation the same", "Keep the box's orientation the same.").as_deref(), Some("Keep the boxes orientation the same"));
        assert_eq!(d("Luvee, Dessert good morning, Betsy.", "Good morning, Betsy.").as_deref(), Some("Good morning, Betsy."));
        // The plain one heard a word there that the hinted one lost.
        assert_eq!(d("Luvee, Degenerate for my Comma Bird app.", "So for my CommaBird app.").as_deref(), Some("So for my Comma Bird app."));
        // Nothing at all without the prompt: a short one was all made up.
        assert_eq!(d("Luvee, Dess.", "").as_deref(), Some(""));
        assert_eq!(d("Luvee, Desserts", "Thank you.").as_deref(), Some(""));
        assert_eq!(d("Luvee, I said we should get the lights for the porch.", ""), None);
    }

    #[test]
    fn keeps_a_hint_that_was_said() {
        let d = |hinted: &str, plain: &str| drop_unheard_lead(hinted, plain);
        // The plain one heard the name too, in its own spelling.
        assert_eq!(d("Luvee lights are on sale this week.", "Luvi lights are on sale this week."), None);
        assert_eq!(d("Luvee lights are on sale this week.", "Luvy lights are on sale this week."), None);
        assert_eq!(d("Decks for the Riverside job are done.", "Dex for the Riverside job are done."), None);
        assert_eq!(d("Deckolino's rails came in today.", "Decolino's rails came in today."), None);
        assert_eq!(d("ETWinterford, email.", "E.T. Winterford, email."), None);
        assert_eq!(d("Sunlinx is the clip system.", "Sun links is the clip system."), None);
        assert_eq!(d("Juniper Decks needs the key.", "Juniper decks needs the key."), None);
        // The two don't line up: leave it.
        assert_eq!(d("Luvee, we should order more.", "I think the order is fine."), None);
        assert_eq!(d("Luvee lights.", "Okay."), None);
    }

    #[test]
    fn strips_context_read_back() {
        let before = "I was thinking we could move the meeting to Thursday afternoon";
        let s = |t: &str| strip_echo(t, &[], Some(before), None);
        assert_eq!(s("move the meeting to Thursday afternoon"), "");
        assert_eq!(s("We could move the meeting to Thursday afternoon. And invite the team."), "And invite the team.");
        // A short phrase said again is real speech.
        assert_eq!(s("to Thursday, and the design team too"), "to Thursday, and the design team too");
    }

    #[test]
    fn too_many_words_for_the_talking() {
        let s = |t: &str, v| strip_echo(t, &[], None, Some(v));
        assert_eq!(s("I really think that we should all go to the store today", 100), "");
        assert_eq!(s("Yes, do it.", 100), "Yes, do it.");
        assert_eq!(s("I really think that we should all go to the store today", 1500), "I really think that we should all go to the store today");
        // Real dictations whose talking was measured low (Dec 6): never thrown away.
        assert_eq!(s("Can you check the deck plans for the Riverside job tomorrow morning please", 800), "Can you check the deck plans for the Riverside job tomorrow morning please");
        assert_eq!(s("Send it to the whole team.", 200), "Send it to the whole team.");
    }

    #[test]
    fn drops_lines_in_another_alphabet() {
        let d = |t: &str, lang: &str, said: Option<&str>| drop_stray_script(t, lang, said);
        // A Japanese sign-off made up on the quiet end.
        assert_eq!(
            d("Could you check that the example form asks the user for a color? ありがとうございました。", "auto", None),
            "Could you check that the example form asks the user for a color?"
        );
        // The quiet last piece on its own, judged by what came before.
        let said = Some("We recently made a few layout changes.");
        assert_eq!(d("ありがとうございました。", "auto", said), "");
        assert_eq!(d("ご視聴ありがとうございました", "auto", said), "");
        assert_eq!(d("谢谢观看。", "auto", said), "");
        assert_eq!(d("시청해주셔서 감사합니다.", "auto", said), "");
        assert_eq!(d("Продолжение следует...", "auto", said), "");
        // Or by the language chosen in Settings.
        assert_eq!(d("ありがとうございました。", "en", None), "");
        // Nothing to compare with: only known made-up lines go.
        assert_eq!(d("ありがとうございました。", "auto", None), "");
        assert_eq!(d("今日は会議があります。", "auto", None), "今日は会議があります。");
        // Japanese dictation stays Japanese, its thanks included.
        let ja = Some("明日の会議は三時からです。");
        assert_eq!(d("ありがとうございました。", "auto", ja), "ありがとうございました。");
        assert_eq!(d("資料を送ります。ありがとうございました。", "ja", None), "資料を送ります。ありがとうございました。");
        // A stray English line in a Japanese dictation is not touched by the
        // known-line list, but short lines in another alphabet are.
        assert_eq!(d("資料を送ります。 Thank you.", "ja", None), "資料を送ります。");
        // Words from another alphabet inside a sentence stay.
        assert_eq!(d("She said こんにちは to everyone at the meeting.", "auto", said), "She said こんにちは to everyone at the meeting.");
        assert_eq!(d("Send it to Café Москва tomorrow.", "en", None), "Send it to Café Москва tomorrow.");
        // Accented Latin is Latin.
        assert_eq!(d("Ça va très bien. Merci beaucoup.", "auto", said), "Ça va très bien. Merci beaucoup.");
        // A long sentence in another language is someone switching language.
        let long = "Привет, я хотел бы обсудить с тобой планы на следующую неделю и бюджет проекта.";
        assert_eq!(d(long, "auto", said), long);
        // Plain English is untouched.
        for real in ["Yes.", "Ship it today. Thanks!", "Call me at 5 p.m.", ""] {
            assert_eq!(d(real, "auto", said), real, "{real}");
        }
    }

    #[test]
    fn drops_a_word_in_another_alphabet_at_the_edge() {
        let d = |t: &str, lang: &str, said: Option<&str>| drop_stray_script(t, lang, said);
        // Japanese "yes" glued to the start of one
        // English sentence, with nothing before it and the language on auto.
        let sample = "はい OK, this is a side project we can try together after the meeting.";
        let fixed = "OK, this is a side project we can try together after the meeting.";
        assert_eq!(d(sample, "auto", None), fixed);
        assert_eq!(d(sample, "en", None), fixed);
        assert_eq!(d(sample, "auto", Some("We recently made a few layout changes.")), fixed);
        assert_eq!(d("はい、OK, this is a side project.", "auto", None), "OK, this is a side project.");
        assert_eq!(d("Да, so I was thinking we should ship it today.", "auto", None), "so I was thinking we should ship it today.");
        // A later piece, judged by what came before: short is enough.
        assert_eq!(d("はい so we go.", "auto", Some("We recently made a few layout changes.")), "so we go.");
        assert_eq!(d("はい OK.", "en", None), "OK.");
        // At the end, only once punctuation closed the English words.
        assert_eq!(d("Send the deck plans over tonight, はい", "auto", None), "Send the deck plans over tonight");
        assert_eq!(d("Send the deck plans over tonight. はい", "auto", None), "Send the deck plans over tonight.");
        assert_eq!(d("はい, OK we ship tonight, はい", "en", None), "OK we ship tonight");
        // A piece nobody talked in, alone, judged by this person's last
        // dictations (lib.rs recent_writing): English ones drop it, Japanese
        // ones keep it.
        let usual = Some("Can you check the deck plans for the Riverside job? Send it to the whole team.");
        assert_eq!(d("はい", "auto", usual), "");
        assert_eq!(d("はい。", "auto", usual), "");
        assert_eq!(d("はい", "auto", Some("明日の会議は三時からです。資料を送ります。")), "はい");
        // Kept: too little English to judge by, with nothing else to go on.
        assert_eq!(d("はい OK.", "auto", None), "はい OK.");
        assert_eq!(d("はい", "auto", None), "はい");
        assert_eq!(d("はい", "en", None), "");
        // Kept: a word in another alphabet the English sentence runs into.
        assert_eq!(d("She said こんにちは", "auto", None), "She said こんにちは");
        assert_eq!(d("Send it to Café Москва", "en", None), "Send it to Café Москва");
        // Kept: words with digits.
        assert_eq!(d("3時 is when we meet tomorrow morning.", "auto", None), "3時 is when we meet tomorrow morning.");
        // Never takes English out of Japanese, Chinese or Russian.
        for (t, lang) in [
            ("はい、OKです。", "auto"),
            ("iPhoneのケースを買いました。", "auto"),
            ("はい、OKです。", "ja"),
            ("明日の会議は三時から、OK", "auto"),
            ("Да, OK, давай завтра.", "auto"),
        ] {
            assert_eq!(d(t, lang, None), t, "{t}");
        }
        let ja = Some("明日の会議は三時からです。");
        assert_eq!(d("はい、iPhoneのケースです。", "auto", ja), "はい、iPhoneのケースです。");
        // A long run in another alphabet is someone switching language.
        let long = "Привет, я хотел бы обсудить с тобой планы на неделю, and then the budget for the whole project.";
        assert_eq!(d(long, "en", None), long);
    }

    #[test]
    fn spots_whisper_silence() {
        assert!(is_hallucination("Thank you."));
        assert!(!is_hallucination("Thank you for the update."));
    }

    #[test]
    fn counts_backspaces() {
        assert_eq!(backspaces_for("a\r\nb "), 4);
        assert_eq!(backspaces_for("héllo"), 5);
        assert_eq!(backspaces_for("e\u{301}👩🏽‍💻🇨🇦\r\n"), 4);
    }

    #[test]
    fn a_suffix_must_start_at_a_grapheme_boundary() {
        assert!(exact_suffix("Draft\r\n👩🏽‍💻", "\n👩🏽‍💻"));
        assert!(!exact_suffix("Cafe\u{301}", "\u{301}"));
        assert!(!exact_suffix("👩🏽‍💻", "💻"));
        assert!(!exact_suffix("🇨🇦", "🇦"));
        assert!(!exact_suffix("word\u{200b}", "word"));
        assert!(!exact_suffix("user", ""));
    }

    #[test]
    fn live_typing_end() {
        let r = live_replacement("", "Hello there. ", "hello there", true, true);
        assert_eq!((r.erase, r.text.as_str(), r.fallback.as_str()), (0, "Hello there. ", "hello there "));
        let r = live_replacement(" so we", " so we can go. ", "can go", true, true);
        assert_eq!((r.erase, r.text.as_str()), (0, " can go. "));
        let r = live_replacement(" um so we", " So we can go. ", " can go", true, true);
        assert_eq!((r.erase, r.text.as_str(), r.fallback.as_str()), (8, "So we can go. ", " can go "));
        let r = live_replacement(" um so we", " So we can go. ", " can go", false, false);
        assert_eq!((r.erase, r.text.as_str()), (0, " can go"));
    }

    #[test]
    fn live_text_on_screen() {
        let typed = " So I was thinking we could go";
        assert_eq!(live_text_state("Notes:\r\n So I was thinking we could go", typed), OnScreen::Exact);
        // The app tidied it up, or the user added a word after it.
        assert_eq!(live_text_state("Notes: so, I was thinking we could go!", typed), OnScreen::Changed);
        assert_eq!(live_text_state("Notes: So I was thinking we could go home", typed), OnScreen::Changed);
        // The pastes never arrived.
        assert_eq!(live_text_state("Notes: ", typed), OnScreen::Missing);
        assert_eq!(live_text_state("", typed), OnScreen::Missing);
        // A word that happens to be on screen doesn't count as the text.
        assert_eq!(live_text_state("we could", typed), OnScreen::Missing);
        // Short pieces still work.
        assert_eq!(live_text_state("Hi there", " Hi"), OnScreen::Changed);
        assert_eq!(live_text_state("Hello", " Hi"), OnScreen::Missing);
    }

    #[test]
    fn end_of_live_typing() {
        let whole = " So we can go. ";
        // Typed " um so we", the polished text differs, so it's swapped only
        // when exactly that is before the cursor.
        let r = || live_replacement(" um so we", whole, " can go", true, true);
        let p = end_plan(r(), Some(OnScreen::Exact), whole);
        assert_eq!((p.erase, p.text.as_str(), p.fallback.as_str()), (8, &whole[1..], " can go "));
        for seen in [Some(OnScreen::Changed), None] {
            let p = end_plan(r(), seen, whole);
            assert_eq!((p.erase, p.text.as_str(), p.kept), (0, " can go ", true), "never erase what can't be seen");
        }
        // The live pastes never landed (e.g. Ctrl+V eaten by the app): the
        // whole dictation is typed, so nothing said is lost.
        let p = end_plan(r(), Some(OnScreen::Missing), whole);
        assert_eq!((p.erase, p.text.as_str()), (0, whole));
        // Typed text is the start of the final text: just add the end...
        let r = || live_replacement(" so we", " so we can go. ", " can go", true, true);
        assert_eq!(end_plan(r(), Some(OnScreen::Exact), whole).text, " can go. ");
        assert_eq!(end_plan(r(), None, whole).text, " can go. ");
        // ...unless it isn't on screen at all.
        assert_eq!(end_plan(r(), Some(OnScreen::Missing), whole).text, whole);
    }

    #[test]
    fn untyped_words() {
        let parts = vec!["one two".to_string(), " ".to_string(), "three".to_string(), "four five".to_string()];
        assert_eq!(untyped_after(&parts, 0), "one two three four five");
        assert_eq!(untyped_after(&parts, 2), " three four five");
        assert_eq!(untyped_after(&parts, 9), "");
    }

    fn joined(parts: &[&str]) -> String {
        join_parts(&parts.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn mends_punctuation_where_pieces_meet() {
        // Cut mid-sentence: the period and the capital were only the pause.
        assert_eq!(joined(&["I wanted to talk to you about the.", "Budget for next year."]), "I wanted to talk to you about the Budget for next year.");
        assert_eq!(joined(&["We should ship it on Friday.", "And then start on the Mac version."]), "We should ship it on Friday and then start on the Mac version.");
        assert_eq!(joined(&["I'm going to be late because.", "The train is stuck."]), "I'm going to be late because the train is stuck.");
        assert_eq!(joined(&["So what I'm thinking is...", "We could move the meeting."]), "So what I'm thinking is we could move the meeting.");
        // The model, given the words before, carried the sentence on.
        assert_eq!(joined(&["I was thinking we could.", "go to the store later."]), "I was thinking we could go to the store later.");
        assert_eq!(joined(&["Send it to the team.", ", and copy Sarah."]), "Send it to the team, and copy Sarah.");
        // A rising voice at a pause isn't a question...
        assert_eq!(joined(&["So I talked to Alex?", "He said it's fine."]), "So I talked to Alex. He said it's fine.");
        // ...but a real question keeps its question mark.
        assert_eq!(joined(&["Can you send me the file?", "I need it today."]), "Can you send me the file? I need it today.");
        assert_eq!(joined(&["Did you see it?", "And what did you think?"]), "Did you see it? And what did you think?");
        assert_eq!(joined(&["We're still on for Monday, right?", "Great."]), "We're still on for Monday, right? Great.");
        // Real sentence ends stay.
        assert_eq!(joined(&["That's done.", "Next, the invoices."]), "That's done. Next, the invoices.");
        // Names keep their capital even when the sentence carries on.
        assert_eq!(joined(&["I had a call with...", "Alex about it."]), "I had a call with Alex about it.");
        assert_eq!(joined(&["Then I said.", "I don't know."]), "Then I said. I don't know.");
        // An abbreviation keeps its period.
        assert_eq!(joined(&["I'll ask Dr.", "Patel."]), "I'll ask Dr. Patel.");
        // Empty pieces and pieces of pure punctuation are skipped.
        assert_eq!(joined(&["Hello there.", "", "...", "How are you?"]), "Hello there. How are you?");
        // The dictation ending on "..." ends on a period.
        assert_eq!(joined(&["I'm not sure..."]), "I'm not sure.");
        assert_eq!(joined(&["Is it ready...?"]), "Is it ready?");
    }

    #[test]
    fn pause_ellipses_inside_a_piece() {
        assert_eq!(smooth_pauses("I was... thinking we could go."), "I was thinking we could go.");
        assert_eq!(smooth_pauses("I don't know... Maybe tomorrow."), "I don't know. Maybe tomorrow.");
        assert_eq!(smooth_pauses("We need the… And the receipts."), "We need the and the receipts.");
        assert_eq!(smooth_pauses("...and then we left."), "and then we left.");
        assert_eq!(smooth_pauses("What do you think... We could go."), "What do you think? We could go.");
        assert_eq!(smooth_pauses("It ended there..."), "It ended there...");
        assert_eq!(smooth_pauses("Version 2.5 is out."), "Version 2.5 is out.");
    }

    #[test]
    fn live_typing_adds_up_to_the_joined_text() {
        let parts: Vec<String> = ["So I was thinking...", "We could go to the.", "", "Store later?", "Can you come?", "Great."]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let whole = join_parts(&parts);
        assert_eq!(whole, "So I was thinking we could go to the Store later. Can you come? Great.");
        for k in 0..=parts.len() + 1 {
            // What live typing typed for the first k pieces, then what's left.
            let mut j = Joiner::default();
            let typed: String = parts.iter().take(k).filter_map(|p| j.push(p)).collect();
            assert_eq!(format!("{typed}{}", untyped_after(&parts, k)), whole, "after {k} pieces");
        }
    }

    #[test]
    fn prompt_carries_the_words_before() {
        let dict = vec!["CommaBird".to_string(), "Groq".to_string()];
        assert_eq!(whisper_prompt(&dict, None), "CommaBird, Groq");
        assert_eq!(whisper_prompt(&[], Some("I was thinking we could.")), "I was thinking we could");
        assert_eq!(whisper_prompt(&dict, Some("Send it to Groq...")), "CommaBird, Groq. Send it to Groq");
        assert_eq!(whisper_prompt(&[], None), "");
        let long = "word ".repeat(200);
        let p = whisper_prompt(&[], Some(&long));
        assert!(p.len() <= 240 && p.starts_with("word") && p.ends_with("word"), "{p}");
        // The model reading its context back instead of the audio.
        assert!(repeats_context("we could go", Some("I was thinking we could go.")));
        assert!(!repeats_context("we could go to the store", Some("I was thinking we could go.")));
        assert!(!repeats_context("yes", Some("yes")));
        assert!(!repeats_context("we could go", None));
    }

    #[test]
    fn notices_missing_pieces() {
        assert!(looks_incomplete("and that's it", 20_000));
        assert!(!looks_incomplete("a fairly normal sentence with about the right number of words for it", 8_000));
        assert!(!looks_incomplete("ok", 1_500));
    }
}
