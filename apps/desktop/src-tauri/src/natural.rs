//! English checks for the Natural style. The model chooses the punctuation.
//! A proposed edit must still belong to this dictation.

use crate::config::NativeConfig;

pub fn enabled(cfg: &NativeConfig) -> bool {
    cfg.style() == "natural" && matches!(cfg.language.split(['-', '_']).next(), Some("en" | "auto"))
}

/// One- and two-word dictations skip the model. Handle only unambiguous
/// replies. Don't guess whether a capitalized word is a person's name.
pub fn short_reply(raw: &str) -> Option<String> {
    let body = raw.trim_end_matches(['.', '!', '?']);
    let (lead, rest) = body.split_once(' ')?;
    let lead = lead.trim_end_matches(',');
    if !matches!(lead.to_ascii_lowercase().as_str(), "yes" | "no" | "ok" | "okay" | "yeah" | "sure")
        || !matches!(rest.to_ascii_lowercase().as_str(), "please" | "thanks")
    {
        return None;
    }
    let mut lead = lead.to_string();
    lead[..1].make_ascii_uppercase();
    let end = if body == raw { "." } else { &raw[body.len()..] };
    Some(format!("{lead}, {}{end}", rest.to_ascii_lowercase()))
}

/// Undo a pause inside a negative progressive ("we're not. Leaving yet").
/// Don't treat every "not" as a broken sentence ("Absolutely not. Leaving
/// would be a mistake"), or cross questions, quotations or paragraphs.
pub fn mend_pause(text: &str) -> String {
    let mut out = String::new();
    let mut start = 0;
    for (i, _) in text.match_indices(". ") {
        let mut left = text[..i].split_whitespace().rev();
        if !left.next().is_some_and(|w| w.eq_ignore_ascii_case("not")) {
            continue;
        }
        let aux = left.next().unwrap_or_default().replace('’', "'").to_ascii_lowercase();
        if !matches!(
            aux.as_str(),
            "is" | "are" | "was" | "were" | "am" | "i'm" | "we're" | "they're" | "you're" | "it's" | "he's" | "she's"
        ) {
            continue;
        }
        let right = &text[i + 2..];
        let Some((verb, rest)) = right.split_once(' ') else { continue };
        if matches!(
            verb.to_ascii_lowercase().as_str(),
            "something" | "anything" | "everything" | "nothing" | "morning" | "thing"
        ) || verb.len() < 5
            || !verb.ends_with("ing")
            || !verb.bytes().all(|c| c.is_ascii_alphabetic())
            || verb[1..].bytes().any(|c| c.is_ascii_uppercase())
            || matches!(
                rest.split_whitespace().next(),
                Some("is" | "was" | "would" | "will" | "can" | "might" | "should")
            )
        {
            continue;
        }
        out.push_str(&text[start..i]);
        out.push(' ');
        out.push_str(&verb.to_ascii_lowercase());
        start = i + 2 + verb.len();
    }
    out.push_str(&text[start..]);
    out
}

/// Strip only punctuation at word boundaries. In particular, keep internal
/// punctuation and signs in prices, dates, version numbers and addresses.
fn tokens(s: &str) -> Vec<&str> {
    s.split_whitespace()
        .map(|w| {
            let edge = [',', '?', '!', ':', ';', '"', '“', '”', '(', ')', '…'];
            // A leading dot may be the decimal point in a measurement.
            w.trim_start_matches(edge).trim_end_matches(|c| c == '.' || edge.contains(&c))
        })
        .filter(|w| !w.is_empty() && *w != "-")
        .collect()
}

fn number_word(w: &str) -> bool {
    const NUMBERS: &[&str] = &[
        "zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
        "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty", "thirty",
        "forty", "fifty", "sixty", "seventy", "eighty", "ninety", "hundred", "thousand", "million", "billion",
    ];
    NUMBERS.contains(&w)
}

// Language is often set to automatic. Reuse the common words already
// used to join English fragments, so a Latin alphabet alone isn't enough.
fn english(said: &[&str]) -> bool {
    said.iter().any(|w| {
        matches!(
            *w,
            "i" | "we" | "my" | "it" | "is" | "on" | "at" | "please" | "meet" | "send" | "call" | "thanks" | "bring"
        ) || number_word(w)
            || w.ends_with("n't")
            || (w.len() >= 3 && crate::textflow::EVERYDAY.contains(w))
    })
}

fn negative(word: &str) -> bool {
    matches!(word, "no" | "not" | "never" | "cannot" | "without" | "neither" | "nor") || word.ends_with("n't")
}

/// Spelling hints can join a split name ("Git Hub") or correct a
/// homophone. A hint must not make a number or a negation replaceable.
fn spelling(said: &[&str], next: &str, cfg: &NativeConfig) -> Option<usize> {
    let name =
        |w: &str| !negative(w) && !number_word(w) && w.chars().all(|c| c.is_alphabetic() || matches!(c, '-' | '\''));
    if !name(next) || !cfg.dictionary.iter().any(|hint| hint.to_lowercase() == next) || !name(said[0]) {
        return None;
    }
    let mut suffix = next;
    for (i, word) in said.iter().take(4).enumerate() {
        let Some(rest) = suffix.strip_prefix(word) else { break };
        if !name(word) {
            return None;
        }
        if rest.is_empty() {
            return Some(i + 1);
        }
        suffix = rest;
    }
    Some(1)
}

// Show replacements separately. The smaller model tends to punctuate both
// choices when the nearby examples are all about commas.
pub const CORRECTION_EXAMPLES: &[(&str, &str)] = &[
    ("Please take a taxi no take the subway.", "Please take the subway."),
    ("Order the blue one sorry the pink one.", "Order the pink one."),
    ("Take this to Grace I mean Natalie.", "Take this to Natalie."),
    ("The race ends on Sunday no Monday at noon.", "The race ends on Monday at noon."),
    ("We will visit the park I mean the museum this weekend.", "We will visit the museum this weekend."),
    ("We are flying to Miami sorry Denver in April.", "We are flying to Denver in April."),
    ("Tell the client on Saturday. I mean Sunday.", "Tell the client on Sunday."),
    ("I won the red bicycle no the black bicycle.", "I won the black bicycle."),
];

/// The same cues guide the small offline model and the check on its answer.
/// Both an old choice and a replacement must be present. Ordinary negatives
/// and apologies are particularly easy to mistake for a change of mind.
fn cue(words: &[&str], at: usize) -> Option<usize> {
    let (before, rest) = words.split_at(at);
    let prev = *before.last()?;
    if negative(prev) {
        return None;
    }
    // "By X I mean Y" and "when I say X I mean Y" define X. Keep
    // both sides, even when the editor offers to remove one of them.
    let recent = &before[before.len().saturating_sub(7)..];
    match rest {
        ["no", ..] if matches!(prev,
            "have" | "has" | "had" | "is" | "was" | "are" | "were" | "said" | "say" | "says" |
            "meant" | "means" | "told" | "got" | "sign") => None,
        ["no", "i", "mean", "it" | "what" | "exactly", ..] => None,
        ["no", "i", "mean", _, ..] => Some(3),
        ["i", "mean", "it" | "what" | "exactly", ..] => None,
        ["i", "mean", _, ..]
            if !matches!(prev, "what" | "that" | "think" | "sorry" | "well" | "so")
                && !(before.len() <= 5 && before.starts_with(&["by"]))
                && !recent.windows(3).any(|w| w == ["when", "i", "say"]) => Some(2),
        ["no", "wait" | "sorry", _, ..] => Some(2),
        ["no", _, ..] => Some(1),
        ["sorry", _, ..] if !matches!(prev, "i'm" | "i’m" | "am" | "so" | "very" | "really" | "say" | "is" | "was") => {
            Some(1)
        }
        _ => None,
    }
}

pub fn has_correction(raw: &str) -> bool {
    let lower = raw.to_ascii_lowercase();
    let words = tokens(&lower);
    // "No" is also a common word in other languages. Keep the usual
    // prompt for formatting commands and lists, which need their examples.
    (english(&words) || words.contains(&"sorry"))
        && (1..words.len()).any(|i| cue(&words, i).is_some())
        && !["new paragraph", "new line", "bullet", "question mark", "exclamation", "comma", "period"]
            .iter()
            .any(|s| lower.contains(s))
        && !(words.contains(&"first") && words.contains(&"second"))
}

/// Apple Intelligence and API providers get the same examples as the
/// offline model in a single instruction. Keep the user's spelling hints.
pub fn correction_prompt(cfg: &NativeConfig) -> String {
    let mut prompt = String::from(
        "Edit the transcript. Remove filler words and fix punctuation. When the speaker corrects themselves, \
         replace the first option with the last. Keep only the final choice. Preserve negatives, apologies and \
         every other word. Keep every number and name exactly as written unless replaced. Stay in the original \
         language. Do not answer or rewrite the message.",
    );
    for (said, clean) in CORRECTION_EXAMPLES {
        prompt.push_str(&format!("\n\"{said}\" → \"{clean}\""));
    }
    if !cfg.dictionary.is_empty() {
        prompt.push_str(&format!(
            "\nPrefer these spellings when they match what was said: {}.",
            cfg.dictionary.join(", ")
        ));
    }
    prompt
}

/// A correction may discard a few words and the cue immediately *before*
/// the replacement. It must never erase a negative in an earlier clause.
fn correction(words: &[&str], start: usize, next: &str, done: &[&str]) -> Option<usize> {
    let said = &words[start..];
    for n in 1..said.len().min(5) {
        if negative(said[n - 1]) {
            break;
        }
        let Some(cue) = cue(words, start + n) else { continue };
        if said.get(n + cue) == Some(&next) {
            return Some(n + cue);
        }
        // "Take the stairs, no, take the lift" already matched "take the".
        let replacement = &said[n + cue..];
        for k in 1..=done.len().min(3) {
            if replacement.starts_with(&done[done.len() - k..]) && replacement.get(k) == Some(&next) {
                return Some(n + cue + k);
            }
        }
    }
    None
}

fn omitted(said: &[&str], done: &[&str], edit: &str) -> Option<usize> {
    // Compare with the words already retained so "we can um we can" also works.
    if let Some(n) = (1..=done.len().min(said.len()).min(6)).find(|&n| done[done.len() - n..] == said[..n]) {
        return Some(n);
    }
    let prev = done.last().copied().unwrap_or("");
    match said {
        ["um" | "uh" | "umm" | "uhm" | "erm" | "hmm", ..] => Some(1),
        ["you", "know", ..] if !matches!(prev,
            "" | "do" | "did" | "don't" | "if" | "what" | "as" | "hope" | "sure" | "so" | "think") => Some(2),
        // Dropping "like" from "I feel like" or "I like this" changes the sentence.
        ["like", "it" | "we" | "you" | "i" | "they" | "he" | "she" | "there", ..]
            if !matches!(prev,
                "" | "i" | "you" | "we" | "they" | "feel" | "feels" | "felt" | "looks" | "look" | "seems" |
                "would" | "sounds" | "just" | "really" | "don't" | "didn't" | "say" | "said" | "word" |
                "work" | "works" | "working" | "worked") => Some(1),
        ["new", "paragraph" | "line", ..] if edit.contains('\n') => Some(2),
        ["question", "mark", ..] if edit.contains('?') && !matches!(prev, "word" | "a" | "the") => Some(2),
        ["exclamation", "mark" | "point", ..] if edit.contains('!') && !matches!(prev, "word" | "an" | "the") => {
            Some(2)
        }
        ["comma", ..] if edit.contains(',') && !matches!(prev, "word" | "a" | "the") => Some(1),
        ["period", ..] if edit.contains('.') && !matches!(prev, "word" | "a" | "the") => Some(1),
        ["bullet", "point", ..] if edit.contains("- ") => Some(2),
        ["bullet", ..] if edit.contains("- ") => Some(1),
        _ => None,
    }
}

fn numbered_item(said: &[&str], next: &str) -> Option<usize> {
    const ORDINALS: &[&str] =
        &["first", "second", "third", "fourth", "fifth", "sixth", "seventh", "eighth", "ninth", "tenth"];
    let skip = usize::from(said.first() == Some(&"and"));
    let number = next.parse::<usize>().ok()?.checked_sub(1)?;
    (said.get(skip)? == ORDINALS.get(number)?).then_some(1 + skip)
}

/// Check the Natural model's proposed wording in order. "Red, no, blue"
/// can become "blue". "Red or blue", "red, not blue" and "red" alone are
/// different messages. The general length/refusal guard still runs first.
pub fn faithful(raw: &str, edit: &str, cfg: &NativeConfig) -> bool {
    // The case of a path or an address can be significant.
    let literal = |w: &&str| w.contains(['@', '/', '\\']);
    if !tokens(raw).into_iter().filter(literal).eq(tokens(edit).into_iter().filter(literal)) {
        return false;
    }
    let lower = |s: &str| s.to_lowercase().replace('’', "'");
    let before = lower(raw);
    let after = lower(edit);
    let said = tokens(&before);
    let typed = tokens(&after);
    if said == typed {
        return true;
    }
    if cfg.language == "auto" && !english(&said) {
        // A short measurement may lack any language clues. Protect numbers
        // already written as digits without applying English grammar.
        let numeric = |w: &&str| w.bytes().any(|c| c.is_ascii_digit());
        let mut numbers = said.into_iter().filter(numeric).peekable();
        return numbers.peek().is_none() || numbers.eq(typed.into_iter().filter(numeric));
    }
    let list = edit.lines().any(|s| s.trim_start().starts_with("1. ")) && edit.contains("\n2. ");
    let mut i = 0;
    let mut j = 0;
    while i < said.len() {
        let rest = &said[i..];
        let next = typed.get(j).copied();
        if Some(said[i]) == next {
            i += 1;
            j += 1;
        } else if let Some(n) = omitted(rest, &typed[..j], edit).or_else(|| correction(&said, i, next?, &typed[..j])) {
            i += n;
        } else if let Some(n) = next.and_then(|w| list.then(|| numbered_item(rest, w)).flatten()) {
            i += n;
            j += 1;
        } else if let Some(n) = next.and_then(|word| spelling(rest, word, cfg)) {
            i += n;
            j += 1;
        } else {
            return false;
        }
    }
    j == typed.len()
}

/// When the model consumed "new paragraph" but used a space or just one
/// newline, restore the requested break only at a matched sentence boundary.
fn paragraph(raw: &str, edit: &str) -> Option<String> {
    if !raw.to_ascii_lowercase().contains("new paragraph") || edit.contains("\n\n") {
        return None;
    }
    let before = raw.to_lowercase();
    let after = edit.to_lowercase();
    let said = tokens(&before);
    let typed = tokens(&after);
    let i = said.windows(2).position(|w| w == ["new", "paragraph"])?;
    if i == 0
        || i >= typed.len()
        || matches!(said[i - 1], "a" | "the" | "word" | "words")
        || said[..i] != typed[..i]
        || said[i + 2..] != typed[i..]
    {
        return None;
    }
    let words: Vec<_> = edit.split_whitespace().collect();
    if words.len() != typed.len() || !words[i - 1].ends_with(['.', '?', '!']) {
        return None;
    }
    Some(format!("{}\n\n{}", words[..i].join(" "), words[i..].join(" ")))
}

// Some engines emit both the mark and its command, sometimes on a line
// of its own. Never discard the next sentence or a mention in running text.
fn duplicate_question(raw: &str, edit: &str) -> Option<String> {
    let (question, rest) = edit.rsplit_once('?')?;
    let rest = rest.trim_start();
    let (command, more) = rest.split_once('\n').unwrap_or((rest, ""));
    if !command.trim_end().trim_end_matches('.').eq_ignore_ascii_case("question mark") {
        return None;
    }
    let more = more.trim_start();
    if more.is_empty() {
        return Some(format!("{question}?"));
    }
    let raw = raw.to_ascii_lowercase();
    let separator = if raw.contains("question mark new line") {
        "\n"
    } else if raw.contains("question mark new paragraph") {
        "\n\n"
    } else {
        return None;
    };
    Some(format!("{question}?{separator}{more}"))
}

pub fn review(raw: &str, proposal: String, cfg: &NativeConfig) -> String {
    let text = paragraph(raw, &proposal).unwrap_or(proposal);
    let text = duplicate_question(raw, &text).unwrap_or(text);
    if faithful(raw, &text, cfg) {
        mend_pause(&text)
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_possible_spoken_replacement_gets_correction_examples() {
        for raw in
            ["Call Lee, I mean Jo.", "Turn left no turn right.", "Order two, sorry, three.", "Red no I mean green."]
        {
            assert!(has_correction(raw), "{raw}");
        }
        for raw in [
            "No, thanks.",
            "There is no reason.",
            "I mean it.",
            "I’m sorry I missed you.",
            "I told you what I mean by that.",
            "I said no yesterday.",
            "He told me no.",
            "She said no. I mean, she's busy.",
            "The answer was no, I mean we were busy.",
            "When I say green, I mean emerald green.",
            "Well, I mean it this time.",
            "By later I mean after dinner.",
            "Please send it to Ed I mean Jess new paragraph Thanks.",
            "Lo siento no puedo ir.",
        ] {
            assert!(!has_correction(raw), "{raw}");
        }
        let mut cfg = NativeConfig::default();
        cfg.dictionary.push("Kris".into());
        assert!(correction_prompt(&cfg).ends_with("Kris."));
    }

    #[test]
    fn punctuation_may_move_but_the_speakers_meaning_must_not() {
        let cfg = NativeConfig::default();
        for (raw, edit) in [
            ("When the timer rings tell me.", "When the timer rings, tell me."),
            ("I'm not done.", "I’m not done."),
            ("Uh I think we can go.", "I think we can go."),
            ("We need um we need a map.", "We need a map."),
            ("I was you know looking for help.", "I was looking for help."),
            ("Send it to Ella I mean Millie.", "Send it to Millie."),
            ("Send it to Ella no I mean Millie.", "Send it to Millie."),
            ("We need six no seven boxes.", "We need seven boxes."),
            ("Please come in June sorry July.", "Please come in July."),
            ("Take the stairs no take the lift.", "Take the lift."),
            ("Meet at 4, no, 5.", "Meet at 5."),
            ("I'm tired. Like we could go home.", "I'm tired. We could go home."),
            ("I have a list. First milk. Second tea. And third cake.", "I have a list:\n1. Milk\n2. Tea\n3. Cake"),
            ("Dear Tony comma new paragraph I agree period", "Dear Tony,\n\nI agree."),
            ("Have you heard this question mark", "Have you heard this?"),
            ("I need bullet point water bullet point coffee", "I need:\n- Water\n- Coffee"),
        ] {
            assert!(faithful(raw, edit, &cfg), "{raw} -> {edit}");
        }
        for (raw, edit) in [
            ("Do not send the receipts.", "Do send the receipts."),
            ("We didn’t move it.", "We did move it."),
            ("The laptop works but the desktop is down.", "The laptop is down but the desktop works."),
            ("It was working again.", "It was not working again."),
            ("I like the new color.", "I the new color."),
            ("I feel like we can go.", "I feel we can go."),
            ("It works like it should.", "It works it should."),
            ("She works at home and he studies.", "She usually works at home and he studies."),
            ("Every movement she made seemed noisy.", "Every movement she made was noisy."),
            ("People say like all the time.", "People say all the time."),
            ("Do you know the address?", "Do the address?"),
            ("I hope you know I appreciate it.", "I hope I appreciate it."),
            ("What is a question mark?", "What is a?"),
            ("I mean exactly what I said.", "Exactly what I said."),
            ("The answer was no, I mean we were busy.", "We were busy."),
            ("Sorry, I mean what I say.", "What I say."),
            ("Well, I mean it this time.", "It this time."),
            ("By later I mean after dinner.", "By after dinner."),
            ("When I say green I mean emerald green.", "When I say emerald green."),
            ("Please call me, Sam.", "Please call me."),
            ("We need a table for 4 no 5 people.", "We need a table for 4-5 people."),
            ("Meet on Monday no Tuesday.", "Meet on Monday, not Tuesday."),
            ("Meet on Monday no Tuesday.", "Meet on Monday or Tuesday."),
            ("Please send it to Lee I mean Jo.", "Please send it to Lee."),
            ("There is no time to wait.", "There is time to wait."),
            ("We have no plans.", "We plans."),
            ("I do not want it sorry it's late.", "I do it's late."),
            ("I actually want the blue one.", "I want the blue one."),
            ("Don't change the temperature from -7 to 6.", "Don't change the temperature from 7 to 6."),
            ("The bill was $8.50.", "The bill was $850."),
            ("We only ordered 5%.", "We only ordered 5."),
            ("Measure .5 cups of flour.", "Measure 5 cups of flour."),
            ("Bring seven no-A chairs.", "- Bring seven chairs.\n- Bring one A chair."),
            ("Seven chairs.", "Seven chairs and a table."),
            ("Use build 0.20.4 for testing.", "Use build 0.21.1 for testing."),
            ("Send to demo@example.org today.", "Send to demo example.org today."),
            ("Visit https://example.org/Docs now.", "Visit https://example.org/docs now."),
            ("Please keep the word comma here.", "Please keep the word, here."),
            ("The sentence ends with a period.", "The sentence ends with a."),
            ("I need two things. First a key. Second a pass.", "1. A key\n2. A pass"),
        ] {
            assert!(!faithful(raw, edit, &cfg), "{raw} -> {edit}");
        }
    }

    #[test]
    fn commands_must_agree_with_the_surrounding_text() {
        let cfg = NativeConfig::default();
        let raw = "It went well new paragraph We came home.";
        assert_eq!(review(raw, "It went well. We came home.".into(), &cfg), "It went well.\n\nWe came home.");
        assert_eq!(review(raw, "It went poorly. We came home.".into(), &cfg), raw);
        assert_eq!(review("Is it warm? Question mark.", "Is it warm? Question mark.".into(), &cfg), "Is it warm?");
        assert_eq!(review("Is it warm question mark", "Is it warm? question mark".into(), &cfg), "Is it warm?");
        let proposal = "Is it warm?\n\nQuestion mark\n\nThanks";
        assert_eq!(review("Is it warm question mark new line Thanks", proposal.into(), &cfg), "Is it warm?\nThanks");
        assert_eq!(
            review("Is it warm question mark new paragraph Thanks", proposal.into(), &cfg),
            "Is it warm?\n\nThanks"
        );
        let mention = "Which symbol? Question mark or exclamation point.";
        assert_eq!(review(mention, mention.into(), &cfg), mention);
        let mention = "How do I start a new paragraph in my essay?";
        assert_eq!(review(mention, mention.into(), &cfg), mention);
        let mention = "What is a question mark?";
        assert_eq!(review(mention, mention.into(), &cfg), mention);
    }

    #[test]
    fn per_app_style_and_language_control_the_english_checks() {
        let mut cfg = NativeConfig::default();
        cfg.style_prompts.insert("casual".into(), "chat".into());
        cfg.style_prompts.insert("natural".into(), "dictate".into());
        cfg.system_prompt = "chat".into();
        assert!(!enabled(&cfg));
        cfg.default_style = "casual".into();
        cfg.system_prompt = "dictate".into();
        assert!(enabled(&cfg));
        cfg.language = "en-GB".into();
        assert!(enabled(&cfg));
        cfg.dictionary = ["Kris", "GitHub", "can", "15", "Mark"].map(String::from).to_vec();
        assert!(faithful("Did Chris call?", "Did Kris call?", &cfg));
        assert!(faithful("Did you check git hub?", "Did you check GitHub?", &cfg));
        assert!(!faithful("I can't call.", "I can call.", &cfg));
        assert!(!faithful("Order 10 now.", "Order 15 now.", &cfg));
        assert!(!faithful("Order ten now.", "Order Mark now.", &cfg));
        assert!(!faithful("I will not.", "I will Mark.", &cfg));
        cfg.language = "fr".into();
        assert!(!enabled(&cfg));
        cfg.language = "auto".into();
        assert!(faithful("Bonjour euh ça va", "Bonjour, ça va ?", &cfg));
    }

    #[test]
    fn simple_replies_only() {
        assert_eq!(short_reply("yes please").as_deref(), Some("Yes, please."));
        assert_eq!(short_reply("No thanks!").as_deref(), Some("No, thanks!"));
        assert_eq!(short_reply("Okay, thanks").as_deref(), Some("Okay, thanks."));
        for raw in ["No problem.", "No way", "no comment", "Yes.", "okay\nthanks", "Sure thing", "¿Cómo estás?", "はい"]
        {
            assert_eq!(short_reply(raw), None);
        }
    }

    #[test]
    fn repair_a_pause_without_swallowing_the_next_sentence() {
        assert_eq!(mend_pause("It’s not. Getting any warmer."), "It’s not getting any warmer.");
        assert_eq!(
            mend_pause("We are not. Going out. I am not. Staying here."),
            "We are not going out. I am not staying here."
        );
        for raw in [
            "Absolutely not. Trying again is risky.",
            "Why not? Taking a break helps.",
            "He is not. Reading is a hobby.",
            "It is not. Something happened.",
            "They're not. Beijing is far away.",
            "She is not.\nMoving on.",
            "She is not. Walking.",
            "We're done. See you tomorrow.",
        ] {
            assert_eq!(mend_pause(raw), raw);
        }
    }
}
