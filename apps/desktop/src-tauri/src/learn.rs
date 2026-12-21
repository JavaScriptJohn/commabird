//! Learns from your fixes. A few seconds after a dictation is typed, CommaBird
//! reads the text box again (the same screen reading as for spelling help,
//! never sent anywhere). When a word it typed was changed by hand into a
//! spelling that looks like the same word (a name, a product, a term), the
//! pill offers to add that spelling to your words. Nothing is added without
//! a click.
//!
//! Platform-free (std only): engine-tests runs it.

/// The most words on either side of one fix ("cooper netties" → "Kubernetes").
const MAX_SPAN: usize = 3;
/// How much of the text box before the dictation is looked at, in words.
const SLACK_WORDS: usize = 60;

/// Words as the dictionary sees them: letters and digits, with ', ’, ., -
/// and _ allowed inside ("O'Brien", "Node.js", "e-mail", "snake_case").
pub fn words(text: &str) -> Vec<&str> {
    let inner = |c: char| c.is_alphanumeric() || matches!(c, '\'' | '’' | '.' | '-' | '_');
    let mut out = Vec::new();
    let mut start: Option<usize> = None;
    let mut last_alnum = 0;
    for (i, c) in text.char_indices() {
        match start {
            None if c.is_alphanumeric() => {
                start = Some(i);
                last_alnum = i + c.len_utf8();
            }
            None => {}
            Some(s) => {
                if c.is_alphanumeric() {
                    last_alnum = i + c.len_utf8();
                } else if !inner(c) {
                    out.push(&text[s..last_alnum]);
                    start = None;
                }
            }
        }
    }
    if let Some(s) = start {
        out.push(&text[s..last_alnum]);
    }
    out
}

/// Spellings the user put in place of words CommaBird typed, as (typed, fixed):
/// only ones that look like the same word spelled another way, and aren't
/// in `known` already. `typed` is what CommaBird typed; `field` is the text
/// before the cursor now.
pub fn fixes(typed: &str, field: &str, known: &[String]) -> Vec<(String, String)> {
    let t = words(typed);
    let all = words(field);
    if t.len() < 2 || all.is_empty() {
        return vec![];
    }
    let f = &all[all.len().saturating_sub(t.len() + SLACK_WORDS)..];
    let pairs = common(&t, f);
    // Most of the dictation is still there, so this is the same text.
    if pairs.len() * 10 < t.len() * 6 {
        return vec![];
    }
    let known: Vec<String> = known.iter().map(|k| k.to_lowercase()).collect();
    let mut out: Vec<(String, String)> = Vec::new();
    // Each gap between matched words (or after the last one, up to the
    // cursor) where both sides changed is a candidate fix.
    let mut gaps: Vec<(std::ops::Range<usize>, std::ops::Range<usize>)> =
        pairs.windows(2).map(|w| (w[0].0 + 1..w[1].0, w[0].1 + 1..w[1].1)).collect();
    if let Some(&(ti, fi)) = pairs.last() {
        // The cursor sits right after a fix made at the end of what's read.
        gaps.push((ti + 1..t.len(), fi + 1..f.len()));
    }
    for (a, b) in gaps {
        if a.is_empty() || b.is_empty() || a.len() > MAX_SPAN || b.len() > MAX_SPAN {
            continue;
        }
        for &w in &f[b.clone()] {
            let k = w.to_lowercase();
            if w.chars().count() < 2 || t[a.clone()].contains(&w) || known.contains(&k) || out.iter().any(|(_, o)| o.to_lowercase() == k) {
                continue;
            }
            // The typed words it replaced: any run of them in the gap (at
            // the cursor, the gap runs on past the fix).
            let run = (a.start..a.end)
                .flat_map(|i| (i + 1..=a.end).map(move |j| (i, j)))
                .find(|&(i, j)| looks_like_a_respelling(&t[i..j].join(""), w));
            if let Some((i, j)) = run {
                out.push((t[i..j].join(" "), w.to_string()));
            }
        }
    }
    out
}

/// Whether `fixed` is `typed` spelled another way rather than another word:
/// close in letters, and not just a capital added at the start.
fn looks_like_a_respelling(typed: &str, fixed: &str) -> bool {
    let a: Vec<char> = typed.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    let b: Vec<char> = fixed.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if a == b {
        // Only the case changed: worth it inside the word ("Github" →
        // "GitHub", "iphone" → "iPhone"), not for a capital at the start.
        let rest = |s: &str| s.chars().skip(1).collect::<String>();
        return rest(typed.trim()) != rest(fixed.trim());
    }
    let d = distance(&a, &b);
    let longest = a.len().max(b.len());
    // About half the letters can change ("cooper netties" → "Kubernetes"),
    // but short words need to stay closer ("Jon" → "John", not "cat" → "dog").
    d * 2 <= longest && (longest > 4 || d <= 1)
}

/// Levenshtein distance.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut cur = vec![0; b.len() + 1];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

/// The longest run of words both have in order, as index pairs (case kept:
/// a changed capital is a change).
fn common(a: &[&str], b: &[&str]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let mut len = vec![vec![0u16; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            len[i][j] = if a[i] == b[j] { len[i + 1][j + 1] + 1 } else { len[i + 1][j].max(len[i][j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, Vec::new());
    while i < n && j < m {
        if a[i] == b[j] {
            out.push((i, j));
            i += 1;
            j += 1;
        } else if len[i + 1][j] >= len[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixed(typed: &str, field: &str) -> Vec<String> {
        fixes(typed, field, &[]).into_iter().map(|(_, w)| w).collect()
    }

    #[test]
    fn words_keep_names_and_terms_whole() {
        assert_eq!(words("Ask O'Brien about Node.js, e-mail me."), ["Ask", "O'Brien", "about", "Node.js", "e-mail", "me"]);
        assert_eq!(words("snake_case... (done)"), ["snake_case", "done"]);
    }

    #[test]
    fn a_name_spelled_right_is_offered() {
        let typed = "Can you send the deck to Mara Lopes before Friday?";
        assert_eq!(fixed(typed, "Hi team,\nCan you send the deck to Mara Lopez before Friday?"), ["Lopez"]);
        // The cursor right after the fix, the rest of the dictation after it.
        assert_eq!(fixed(typed, "Hi team,\nCan you send the deck to Mara Lopez"), ["Lopez"]);
        assert_eq!(fixed("We moved the cluster to cooper netties last week.", "We moved the cluster to Kubernetes last week."), ["Kubernetes"]);
        assert_eq!(fixed("I pushed the fix to github this morning", "I pushed the fix to GitHub this morning"), ["GitHub"]);
    }

    #[test]
    fn rewording_and_new_text_are_not_offered() {
        let typed = "Thanks so much for the quick reply.";
        assert!(fixed(typed, "Thanks so much for the fast reply.").is_empty());
        assert!(fixed(typed, "Thanks so much for the quick reply. See you on Monday, Dana").is_empty());
        assert!(fixed("the plan works for me", "The plan works for me").is_empty());
        assert!(fixed("Send it to Jon today", "Send it to Ann today").is_empty());
        // Mostly rewritten: not the same text any more.
        assert!(fixed("Can you send the deck to Mara before Friday?", "Never mind, I'll bring it on Monday.").is_empty());
    }

    #[test]
    fn known_words_are_not_offered_again() {
        let known = vec!["lopez".to_string()];
        assert!(fixes("Send it to Mara Lopes today", "Send it to Mara Lopez today", &known).is_empty());
        assert_eq!(fixes("Send it to Jon today", "Send it to John today", &[]), [("Jon".to_string(), "John".to_string())]);
    }
}
