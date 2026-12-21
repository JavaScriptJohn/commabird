//! Spelling help from the screen: reads the text just before the cursor in the
//! app you're dictating into, and picks out names and unusual words (people,
//! products, code identifiers) so the transcript spells them the same way.
//! Only that short word list is sent to the providers, never the text itself.

use std::sync::mpsc;
use std::time::Duration;

/// How much text before the cursor to look at.
const LOOK_BACK: usize = 1500;
/// At most this many words go into the prompts.
const MAX_WORDS: usize = 40;

/// What CommaBird learned from the screen when recording started.
#[derive(Default, Clone)]
pub struct Nearby {
    /// Names and terms to spell the same way.
    pub words: Vec<String>,
    /// The text right before the cursor, when the app said exactly where the
    /// cursor is. Used to fit the dictation into a sentence already underway.
    pub before: Option<String>,
}

/// Reads the screen. Never blocks for long: a slow or hung app just means no
/// hints this time.
pub fn nearby() -> Nearby {
    match read(LOOK_BACK, Duration::from_millis(600)) {
        Some((text, exact)) => Nearby { words: pick_words(&text), before: exact.then_some(text) },
        None => Nearby::default(),
    }
}

/// Why the last read of the screen found nothing (element roles and error
/// codes, never text), for the decision log. Empty after a read that worked.
static MISS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

pub fn last_miss() -> String {
    MISS.lock().map(|m| m.clone()).unwrap_or_default()
}

/// Reads the screen on its own thread, giving up after `wait`, and notes why
/// when nothing came back: the text before the cursor, and whether the app
/// said exactly where the cursor is.
pub fn read(look: usize, wait: Duration) -> Option<(String, bool)> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(text_before_cursor(look));
    });
    let res = rx.recv_timeout(wait).unwrap_or_else(|_| Err(format!("the app didn't answer within {} ms", wait.as_millis())));
    if let Ok(mut miss) = MISS.lock() {
        *miss = match &res {
            Ok((_, true)) => String::new(),
            Ok((_, false)) => "the app doesn't say where the cursor is".into(),
            Err(why) => why.clone(),
        };
    }
    res.ok()
}

/// Up to `look` characters before the cursor, only when the app says exactly
/// where the cursor is. `None` when that can't be read quickly.
pub fn before_cursor(look: usize) -> Option<String> {
    match read(look, Duration::from_millis(800)) {
        Some((text, true)) => Some(text),
        _ => None,
    }
}

/// The end of `before` (text read back from the cursor) that lies inside the
/// box, whose whole text is `value`. Browsers can hand back text from the page
/// before the box; only the longest end of `before` found in the box's own
/// text is kept, so an empty box reads as empty.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn within_field(before: &str, value: &str) -> String {
    let before = same_form(before);
    // TextPattern and ValuePattern can disagree on nonbreaking spaces.
    // Use matching character positions, but return the original range so
    // the edit guard can still check the exact rendered characters.
    let comparable = before.replace('\u{a0}', " ");
    let value = same_form(value).replace('\u{a0}', " ");
    let starts: Vec<usize> = comparable.char_indices().map(|(i, _)| i).chain([comparable.len()]).collect();
    // A piece found in the box means every shorter end of it is too, so the
    // first start that fits is found by halving.
    let (mut lo, mut hi) = (0, starts.len() - 1);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if value.contains(&comparable[starts[mid]..]) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    before.chars().skip(lo).collect()
}

/// Normalize native line endings. Keep all spaces and invisible characters
/// since this result is also used to verify text before a deletion.
#[cfg_attr(not(windows), allow(dead_code))]
fn same_form(s: &str) -> String {
    s.replace("\r\n", "\n").replace('\r', "\n")
}

/// How much text before the cursor to read when fitting a dictation in.
pub const FIT_LOOK: usize = 400;

/// Where the cursor sits, judged from the text before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Spot {
    /// The text before the cursor couldn't be read.
    Unknown,
    /// The start of the field or of a line.
    LineStart,
    /// Right after a sentence ended (. ! ? … :).
    SentenceEnd,
    /// Clearly inside a sentence: after a comma, or after ordinary words on a
    /// line that already holds a few of them.
    MidSentence,
    /// After something that isn't plainly a sentence underway: a prompt sign
    /// (> % $), a bullet, an emoji, a link, a lone word or a label. The
    /// dictation keeps the capital it came with.
    Unsure,
}

impl Spot {
    /// For the diagnostics log (never the text itself).
    pub fn name(self) -> &'static str {
        match self {
            Spot::Unknown => "unknown",
            Spot::LineStart => "line start",
            Spot::SentenceEnd => "sentence end",
            Spot::MidSentence => "mid-sentence",
            Spot::Unsure => "unsure",
        }
    }
}

/// Judges where the cursor is from the text right before it.
pub fn spot(before: Option<&str>) -> Spot {
    let Some(before) = before else { return Spot::Unknown };
    let t = before.trim_end_matches(|c: char| matches!(c, ' ' | '\t') || invisible(c));
    let Some(prev) = t.chars().last() else { return Spot::LineStart };
    if prev == '\n' || prev == '\r' {
        return Spot::LineStart;
    }
    let after_stop = |t: &str| {
        let mut cs = t.chars().rev();
        cs.next();
        cs.next().is_some_and(|c| ".!?".contains(c))
    };
    if ".!?…:".contains(prev) || (matches!(prev, '"' | '\u{201d}' | ')') && after_stop(t)) {
        return Spot::SentenceEnd;
    }
    let line = t.rsplit(['\n', '\r']).next().unwrap_or(t);
    let words: Vec<&str> = line.split_whitespace().collect();
    let has_letters = |w: &str| w.chars().any(char::is_alphabetic);
    if prev == ',' || prev == ';' {
        return if words.iter().any(|w| has_letters(w)) { Spot::MidSentence } else { Spot::Unsure };
    }
    if !prev.is_alphanumeric() {
        return Spot::Unsure;
    }
    // The last word must be a plain word (not a link, path, handle or code),
    // and the line must already hold a few words of writing.
    let plain = |w: &str| w.chars().all(|c| c.is_alphanumeric() || "'\u{2019}-".contains(c));
    let last_plain = words.last().is_some_and(|w| plain(w));
    // Earlier words may end in a comma: "a test, and" is mid-sentence too.
    let wordy = words
        .iter()
        .rev()
        .enumerate()
        .take_while(|(i, w)| plain(w) || (*i > 0 && plain(w.trim_end_matches([',', ';']))))
        .filter(|(_, w)| has_letters(w))
        .count();
    if last_plain && wordy >= 2 {
        Spot::MidSentence
    } else {
        Spot::Unsure
    }
}

/// Fits a dictation to where the cursor is: clearly in the middle of a
/// sentence it starts in lower case and gets a space after the previous word;
/// after a full stop it starts with a capital. Anywhere else (start of a
/// line, unreadable, or unsure) it keeps the capital it came with, because a
/// missing capital at the start of a sentence is worse than an extra one.
/// `keep` lists words that must keep their capital (names from the screen
/// and the dictionary).
pub fn fit(text: &str, before: Option<&str>, keep: &[String]) -> String {
    let Some(before) = before else { return text.to_string() };
    let body = text.trim_start();
    if body.is_empty() {
        return text.to_string();
    }
    let first_word: String = body.chars().take_while(|c| c.is_alphanumeric() || *c == '\'').collect();
    let mut out = match spot(Some(before)) {
        Spot::Unknown | Spot::LineStart => return text.to_string(),
        Spot::SentenceEnd => capitalize(body),
        Spot::MidSentence if should_lower(&first_word, body, keep) => lower_first(body),
        Spot::MidSentence | Spot::Unsure => body.to_string(),
    };
    // A space between the previous word and this one, unless the text opens
    // with punctuation or the cursor sits right after an opening bracket.
    let last = before.trim_end_matches(invisible).chars().last();
    let needs_space = last.is_some_and(|c| !c.is_whitespace() && !"([{\"'\u{201c}\u{2018}/-".contains(c))
        && !body.starts_with(|c: char| ",.;:!?)]}".contains(c));
    if needs_space {
        out.insert(0, ' ');
    }
    out
}

/// Characters that take no room on screen: no-break and zero-width spaces,
/// the byte-order mark, and the placeholder browsers use for an image or
/// other object inside text.
fn invisible(c: char) -> bool {
    matches!(c, '\u{a0}' | '\u{200b}' | '\u{200c}' | '\u{200d}' | '\u{2060}' | '\u{feff}' | '\u{fffc}')
}

fn capitalize(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) if c.is_lowercase() => c.to_uppercase().chain(cs).collect(),
        _ => s.to_string(),
    }
}

fn lower_first(s: &str) -> String {
    let mut cs = s.chars();
    match cs.next() {
        Some(c) => c.to_lowercase().chain(cs).collect(),
        None => String::new(),
    }
}

/// Lower-case the first word only when it's an ordinary word: not "I", not an
/// acronym or a camelCase name, not a name from the screen or dictionary,
/// and not written with a capital again later in the same dictation.
fn should_lower(word: &str, body: &str, keep: &[String]) -> bool {
    let mut cs = word.chars();
    let Some(first) = cs.next() else { return false };
    if !first.is_uppercase() || cs.clone().any(char::is_uppercase) {
        return false;
    }
    let lower = word.to_lowercase();
    if lower == "i" || lower.starts_with("i'") {
        return false;
    }
    if keep.iter().any(|k| k.eq_ignore_ascii_case(word)) {
        return false;
    }
    if COMMON.contains(&lower.as_str()) {
        return true;
    }
    // Capitalized again mid-sentence later on means it's a name.
    let rest = &body[word.len()..];
    !rest.split(|c: char| !c.is_alphanumeric() && c != '\'').skip(1).any(|w| w == word)
}

/// Names, acronyms, camelCase and snake_case words, and words with digits,
/// nearest to the cursor first, with common capitalized words left out.
pub fn pick_words(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let tokens: Vec<&str> = text.split(|c: char| c.is_whitespace() || ",;:()[]{}<>\"“”!?".contains(c)).collect();
    for raw in tokens.iter().rev() {
        let w = raw.trim_matches(|c: char| !c.is_alphanumeric());
        if w.chars().count() < 3 || w.chars().count() > 40 || w.contains("://") {
            continue;
        }
        let first_upper = w.chars().next().is_some_and(char::is_uppercase);
        let inner_upper = w.chars().skip(1).any(char::is_uppercase);
        let has_digit = w.chars().any(|c| c.is_ascii_digit()) && w.chars().any(char::is_alphabetic);
        let joined = w.contains('_') || (w.contains('.') && !w.ends_with('.'));
        let interesting = inner_upper || has_digit || joined || (first_upper && !COMMON.contains(&w.to_lowercase().as_str()));
        if !interesting || w.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        if !out.iter().any(|o| o.eq_ignore_ascii_case(w)) {
            out.push(w.to_string());
        }
        if out.len() >= MAX_WORDS {
            break;
        }
    }
    out
}

/// Capitalized at the start of sentences far more often than as names.
const COMMON: &[&str] = &[
    "the", "and", "but", "for", "you", "your", "yes", "not", "this", "that", "these", "those", "there", "then", "than",
    "what", "when", "where", "which", "who", "why", "how", "with", "from", "into", "about", "also", "just", "thanks",
    "thank", "hey", "hello", "dear", "please", "sorry", "okay", "sure", "great", "good", "best", "regards", "cheers",
    "let", "lets", "let's", "its", "it's", "our", "their", "they", "she", "his", "her", "him", "has", "have", "had",
    "was", "were", "are", "will", "would", "could", "should", "can", "may", "might", "all", "any", "some", "one", "two",
    "new", "now", "here", "today", "tomorrow", "yesterday", "monday", "tuesday", "wednesday", "thursday", "friday",
    "saturday", "sunday", "january", "february", "march", "april", "june", "july", "august", "september", "october",
    "november", "december", "subject", "sent", "reply", "forward", "file", "edit", "view", "help", "search", "home",
    "after", "before", "because", "since", "still", "even", "only", "maybe", "well", "very", "much", "more", "most",
    "send", "see", "get", "got", "make", "made", "take", "use", "used", "need", "want", "know", "think", "look",
];

// ---- Windows: UI Automation ------------------------------------------------

/// Classic Win32 EDIT boxes can expose a value without a UIA text
/// pattern. Their selection offsets are UTF-16 positions in that value.
#[cfg(any(windows, test))]
fn edit_prefix(value: &str, selection: (usize, usize), look: usize) -> Option<String> {
    let (start, end) = selection;
    if start != end { return None; }
    let units: Vec<_> = value.encode_utf16().take(start).collect();
    if units.len() != start { return None; }
    Some(tail(&String::from_utf16(&units).ok()?, look))
}

#[cfg(windows)]
pub mod win_edit {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::Accessibility::IUIAutomationElement;
    use windows::Win32::UI::Controls::{EM_GETPASSWORDCHAR, EM_GETSEL};
    use windows::Win32::UI::WindowsAndMessaging::*;

    /// Never treat the window that hosts an entire web page as one input.
    /// Both Windows and UIA must point at the same actual edit control.
    pub fn focused(el: &IUIAutomationElement) -> Option<HWND> {
        let mut info = GUITHREADINFO { cbSize: std::mem::size_of::<GUITHREADINFO>() as u32, ..Default::default() };
        let mut class = [0u16; 32];
        unsafe {
            let hwnd = el.CurrentNativeWindowHandle().ok()?;
            if hwnd.0.is_null() || !IsWindowUnicode(hwnd).as_bool() { return None; }
            GetGUIThreadInfo(0, &mut info).ok()?;
            if info.hwndFocus != hwnd || info.hwndActive == hwnd { return None; }
            let len = GetClassNameW(hwnd, &mut class) as usize;
            String::from_utf16_lossy(&class[..len]).eq_ignore_ascii_case("Edit").then_some(hwnd)
        }
    }

    fn query(hwnd: HWND, msg: u32) -> Option<usize> {
        let mut result = 0;
        let sent = unsafe {
            SendMessageTimeoutW(hwnd, msg, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT, 80, Some(&mut result))
        };
        (sent.0 != 0).then_some(result)
    }

    pub fn selection(hwnd: HWND) -> Option<(usize, usize)> {
        let range = query(hwnd, EM_GETSEL)? as u32;
        // A caret beyond the packed 16-bit range isn't safe to edit.
        (range != u32::MAX).then_some(((range & 0xffff) as usize, (range >> 16) as usize))
    }

    pub fn readable(hwnd: HWND) -> bool {
        (unsafe { GetWindowLongW(hwnd, GWL_STYLE) & ES_PASSWORD == 0 })
            && query(hwnd, EM_GETPASSWORDCHAR) == Some(0)
    }
}

#[cfg(windows)]
fn text_before_cursor(look_back: usize) -> Result<(String, bool), String> {
    uia_before_cursor(look_back).ok_or_else(|| "no text pattern or value on the focused element".into())
}

#[cfg(windows)]
fn uia_before_cursor(look_back: usize) -> Option<(String, bool)> {
    use windows::core::Interface;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED};
    use windows::Win32::UI::Accessibility::*;

    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) { unsafe { CoUninitialize() } }
    }

    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
        let el = uia.GetFocusedElement().ok()?;
        let password = el.CurrentIsPassword();
        if password.as_ref().is_ok_and(|v| v.as_bool()) {
            return None;
        }

        if let Some(hwnd) = win_edit::focused(&el) {
            if password.is_err() || !win_edit::readable(hwnd) { return None; }
            let selection = win_edit::selection(hwnd)?;
            if let Ok(pattern) = el.GetCurrentPattern(UIA_ValuePatternId) {
                let value = pattern.cast::<IUIAutomationValuePattern>().ok()?.CurrentValue().ok()?.to_string();
                if win_edit::focused(&el) != Some(hwnd) || win_edit::selection(hwnd)? != selection { return None; }
                return Some(match edit_prefix(&value, selection, look_back) {
                    Some(prefix) => (prefix, true),
                    None => (tail(&value, look_back), false),
                });
            }
        }

        // Best: the text pattern, which knows where the cursor is.
        if let Ok(p) = el.GetCurrentPattern(UIA_TextPatternId) {
            if let Ok(tp) = p.cast::<IUIAutomationTextPattern>() {
                if let Ok(sel) = tp.GetSelection() {
                    if sel.Length().unwrap_or(0) > 0 {
                        if let Ok(range) = sel.GetElement(0) {
                            if let Ok(r) = range.Clone() {
                                // A selection can supply spelling hints, but is not an
                                // unambiguous caret for an edit or sentence fitting.
                                let caret = sel.Length().ok() == Some(1)
                                    && range.CompareEndpoints(TextPatternRangeEndpoint_Start, &range, TextPatternRangeEndpoint_End).ok() == Some(0);
                                r.MoveEndpointByRange(TextPatternRangeEndpoint_End, &range, TextPatternRangeEndpoint_Start).ok()?;
                                r.MoveEndpointByUnit(TextPatternRangeEndpoint_Start, TextUnit_Character, -(look_back as i32)).ok()?;
                                // Browsers (Chrome, Edge, Electron apps like Claude or
                                // Slack) let the range run back out of the box into the
                                // page before it, such as the last message in a chat.
                                // Keep it inside the box.
                                if let Ok(doc) = tp.DocumentRange() {
                                    if r.CompareEndpoints(TextPatternRangeEndpoint_Start, &doc, TextPatternRangeEndpoint_Start).is_ok_and(|c| c < 0) {
                                        r.MoveEndpointByRange(TextPatternRangeEndpoint_Start, &doc, TextPatternRangeEndpoint_Start).ok()?;
                                    }
                                }
                                // Read the entire bounded range. A character can span
                                // multiple UTF-16 units, so a second limit could cut off the suffix.
                                if let Ok(t) = r.GetText(-1) {
                                    let t = t.to_string();
                                    // The box's own text, where it says: only what's in it counts.
                                    let value = el
                                        .GetCurrentPattern(UIA_ValuePatternId)
                                        .ok()
                                        .and_then(|p| p.cast::<IUIAutomationValuePattern>().ok())
                                        .and_then(|vp| vp.CurrentValue().ok())
                                        .map(|v| v.to_string());
                                    if let Some(value) = value {
                                        return Some((within_field(&t, &value), caret));
                                    }
                                    // No value to check against: trust it only if the range
                                    // stays inside the focused element.
                                    let inside = r.GetEnclosingElement().ok().is_some_and(|enc| {
                                        let mut cur = Some(enc);
                                        let walker = uia.RawViewWalker().ok();
                                        for _ in 0..40 {
                                            let Some(c) = cur else { return false };
                                            if uia.CompareElements(&c, &el).is_ok_and(|b| b.as_bool()) {
                                                return true;
                                            }
                                            cur = walker.as_ref().and_then(|w| w.GetParentElement(&c).ok());
                                        }
                                        false
                                    });
                                    return Some((t, inside && caret));
                                }
                            }
                        }
                    }
                }
                if let Ok(doc) = tp.DocumentRange() {
                    if let Ok(t) = doc.GetText(20_000) {
                        return Some((tail(&t.to_string(), look_back), false));
                    }
                }
            }
        }
        // Simple edit boxes: the whole value.
        if let Ok(p) = el.GetCurrentPattern(UIA_ValuePatternId) {
            if let Ok(vp) = p.cast::<IUIAutomationValuePattern>() {
                if let Ok(v) = vp.CurrentValue() {
                    return Some((tail(&v.to_string(), look_back), false));
                }
            }
        }
        None
    }
}

// ---- macOS: Accessibility ---------------------------------------------------

#[cfg(target_os = "macos")]
fn text_before_cursor(look_back: usize) -> Result<(String, bool), String> {
    crate::axmac::before_cursor(look_back)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn text_before_cursor(_look_back: usize) -> Result<(String, bool), String> {
    Err("not supported on this system".into())
}

#[allow(dead_code)]
fn tail(s: &str, n: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    chars[chars.len().saturating_sub(n)..].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_edit_offsets_must_be_an_exact_utf16_caret() {
        let value = "A🌧B\r\nend";
        assert_eq!(edit_prefix(value, (0, 0), 20).as_deref(), Some(""));
        assert_eq!(edit_prefix(value, (3, 3), 20).as_deref(), Some("A🌧"));
        assert_eq!(edit_prefix(value, (6, 6), 3).as_deref(), Some("B\r\n"));
        assert_eq!(edit_prefix(value, (2, 2), 20), None);
        assert_eq!(edit_prefix(value, (3, 4), 20), None);
        assert_eq!(edit_prefix(value, (10, 10), 20), None);
    }

    #[test]
    fn picks_names_and_identifiers() {
        let words = pick_words("Hi Priya, thanks. The fix is in parseConfig and user_id v2 for Okonkwo. Let's ship.");
        assert!(words.contains(&"Okonkwo".to_string()));
        assert!(words.contains(&"user_id".to_string()));
        assert!(words.contains(&"parseConfig".to_string()));
        assert!(words.contains(&"Priya".to_string()));
        assert!(!words.iter().any(|w| w == "The" || w == "Let's" || w == "Hi"));
    }

    #[test]
    fn fits_into_the_sentence() {
        let keep = vec!["Priya".to_string()];
        // Mid-sentence: lower case and a space before.
        assert_eq!(fit("Then we ship it.", Some("I think"), &keep), " then we ship it.");
        assert_eq!(fit("Then we ship it.", Some("I think "), &keep), "then we ship it.");
        // Names, I and acronyms keep their capital.
        assert_eq!(fit("Priya said yes.", Some("and then "), &keep), "Priya said yes.");
        assert_eq!(fit("I agree.", Some("honestly, "), &keep), "I agree.");
        assert_eq!(fit("API keys stay local.", Some("the "), &keep), "API keys stay local.");
        // After a full stop or on a new line: a capital.
        assert_eq!(fit("then we ship it.", Some("Done. "), &keep), "Then we ship it.");
        assert_eq!(fit("Then we ship it.", Some("Done.\n"), &keep), "Then we ship it.");
        // Start of an empty field, or nothing known: unchanged.
        assert_eq!(fit("Then we ship it.", Some(""), &keep), "Then we ship it.");
        assert_eq!(fit("Then we ship it.", None, &keep), "Then we ship it.");
        // Punctuation first: no extra space.
        assert_eq!(fit(", and more.", Some("milk and eggs"), &keep), ", and more.");
    }

    #[test]
    fn keeps_the_capital_unless_clearly_mid_sentence() {
        let keep: Vec<String> = Vec::new();
        let new_sentence = "Can you look at this?";
        // A prompt sign, a bullet, an emoji, a link or code: keep the capital.
        for before in ["> ", "dev@workstation sample % ", "$ ", "❯ ", "│ > ", "- ", "• ", "* ", "Thanks 🙏 ", "see https://example.invalid ", "call parse() "] {
            assert_eq!(fit(new_sentence, Some(before), &keep), new_sentence, "after {before:?}");
        }
        // A lone word or a label (often a field's name or a placeholder).
        for before in ["Message ", "hey ", "To: ", "Subject:"] {
            assert!(fit(new_sentence, Some(before), &keep).trim_start().starts_with('C'), "after {before:?}");
        }
        // The previous line doesn't count: a new line starts fresh.
        assert_eq!(fit(new_sentence, Some("we could go\n"), &keep), new_sentence);
        assert_eq!(fit(new_sentence, Some("we could go\n\n  "), &keep), new_sentence);
        // Clearly mid-sentence: lower case.
        assert_eq!(fit("Then we ship it.", Some("I think we should test it and "), &keep), "then we ship it.");
        assert_eq!(fit("Then we ship it.", Some("Once it's green, "), &keep), "then we ship it.");
        assert_eq!(fit("Then we ship it.", Some("hey,"), &keep), " then we ship it.");
        // After a sentence ends, even without a space yet: a capital.
        assert_eq!(fit("then we ship it.", Some("It works!"), &keep), " Then we ship it.");
        assert_eq!(fit("then we ship it.", Some("He said \"done.\" "), &keep), "Then we ship it.");
    }

    #[test]
    fn reads_only_inside_the_box() {
        // A chat app's empty box: the text before it on the page doesn't count.
        let page = "Want me to fix that next?\n";
        assert_eq!(within_field(page, ""), "");
        assert_eq!(fit("Sure, go ahead.", Some(&within_field(page, "")), &[]), "Sure, go ahead.");
        // Words already in the box do count.
        assert_eq!(within_field("Want me to fix that next?\nI think", "I think"), "I think");
        assert_eq!(within_field("…earlier text.\r\nFirst line\r\nand", "First line\nand"), "First line\nand");
        // Nothing from outside: unchanged.
        assert_eq!(within_field("Hello there", "Say Hello there again"), "Hello there");
        assert_eq!(within_field("Page\u{a0}text\nHi\u{a0}there", "Hi there"), "Hi\u{a0}there");
        assert_eq!(within_field("Page\nHi there", "Hi\u{a0}there"), "Hi there");
        assert_eq!(within_field("Page\nHi\u{200b} there", "Hi there"), " there");
        // Invisible characters an editor leaves in an empty box don't add a space.
        for before in ["\u{feff}", "\u{fffc}", "\u{200b}", "\n\u{200b}"] {
            assert_eq!(fit("Sure.", Some(before), &[]), "Sure.", "after {before:?}");
        }
    }

    #[test]
    fn judges_the_spot() {
        assert_eq!(spot(None), Spot::Unknown);
        assert_eq!(spot(Some("")), Spot::LineStart);
        assert_eq!(spot(Some("Hi Alex,\n")), Spot::LineStart);
        assert_eq!(spot(Some("Done. ")), Spot::SentenceEnd);
        assert_eq!(spot(Some("I think ")), Spot::MidSentence);
        assert_eq!(spot(Some("the ")), Spot::Unsure);
        assert_eq!(spot(Some("Reply to ")), Spot::MidSentence);
        assert_eq!(spot(Some("~/Projects/commabird ")), Spot::Unsure);
        assert_eq!(spot(Some("Hello there. This is a test, and")), Spot::MidSentence);
        assert_eq!(spot(Some("Hi, and")), Spot::MidSentence);
        assert_eq!(spot(Some("Done. And")), Spot::Unsure);
    }
}
