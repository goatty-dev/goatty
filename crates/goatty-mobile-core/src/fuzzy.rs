//! Fuzzy matching for the command palette, in the style of fzf/VS Code.
//!
//! A query is split on whitespace into words; every word has to match the
//! label as a case-insensitive subsequence, in any order ("settings open"
//! finds "Settings: Open settings"). Each word is aligned with a small
//! dynamic program (O(query × label)) that prefers, in order of weight:
//! matches at word starts (`Open Settings` for `os`), runs of consecutive
//! characters, few and short gaps, and matches early in the label.
//!
//! Scoring everything on every keystroke is cheap enough: 500 labels of
//! 75 characters against a two-word query take ~1.0 ms in a release build
//! (~1.3 ms in dev; `scoring_is_fast` prints it). Real labels are about a
//! third as long and there are far fewer of them.

/// A successful match.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Match {
    /// Higher is better. Only comparable between matches of the same query.
    pub score: i32,
    /// Matched character (not byte) indices in the label, sorted, unique.
    pub positions: Vec<usize>,
}

// Weights follow fzf's (scoreMatch 16, boundary bonuses ~8-10, gaps -3/-1).
const MATCH: i32 = 16;
/// The first character of the label, or one after whitespace.
const BONUS_WORD: i32 = 10;
/// After a delimiter (`:`, `-`, `_`, `/`, `.`, …), a lower→upper case change, or a letter→digit change.
const BONUS_BOUNDARY: i32 = 8;
/// Least bonus for a character matched right after the previous one. A run
/// otherwise inherits the bonus of its first character, so a whole word
/// matched from its start scores like a string of word starts.
const BONUS_CONSECUTIVE: i32 = 4;
/// The first query character's bonus counts this many times.
const FIRST_CHAR_MULTIPLIER: i32 = 2;
const GAP_START: i32 = 3;
const GAP_EXTEND: i32 = 1;
/// Per skipped character before the first match, capped (categories make
/// labels start with a prefix, so this is only a tie-breaker).
const LEADING: i32 = 1;
const LEADING_MAX: i32 = 3;
/// The label starts with the query word.
const BONUS_PREFIX: i32 = 8;

/// Match `query` against `label`. An empty or all-whitespace query matches
/// everything with score 0.
pub fn fuzzy_match(query: &str, label: &str) -> Option<Match> {
    let hay: Vec<char> = label.chars().collect();
    let lower: Vec<char> = hay.iter().map(|c| fold(*c)).collect();
    let bonus: Vec<i32> = (0..hay.len()).map(|i| boundary_bonus(&hay, i)).collect();
    let mut score = 0;
    let mut positions = Vec::new();
    for word in query.split_whitespace() {
        let needle: Vec<char> = word.chars().map(fold).collect();
        let m = align(&needle, &lower, &bonus)?;
        score += m.score;
        positions.extend(m.positions);
    }
    positions.sort_unstable();
    positions.dedup();
    Some(Match { score, positions })
}

/// Case folding for matching (one char to one char, so indices line up).
fn fold(c: char) -> char {
    if c.is_ascii() { c.to_ascii_lowercase() } else { c.to_lowercase().next().unwrap_or(c) }
}

fn is_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, ':' | '-' | '_' | '/' | '.' | ',' | '(' | ')' | '&' | '+')
}

fn boundary_bonus(hay: &[char], i: usize) -> i32 {
    let cur = hay[i];
    if is_separator(cur) {
        return 0;
    }
    let Some(&prev) = i.checked_sub(1).map(|p| &hay[p]) else { return BONUS_WORD };
    if prev.is_whitespace() {
        BONUS_WORD
    } else if is_separator(prev) || (prev.is_lowercase() && cur.is_uppercase()) || (!prev.is_numeric() && cur.is_numeric()) {
        BONUS_BOUNDARY
    } else {
        0
    }
}

/// Best alignment of one query word (already folded) in the folded label.
fn align(needle: &[char], hay: &[char], bonus: &[i32]) -> Option<Match> {
    let (n, m) = (needle.len(), hay.len());
    if n == 0 {
        return Some(Match { score: 0, positions: Vec::new() });
    }
    if n > m || !is_subsequence(needle, hay) {
        return None;
    }
    const NONE: i32 = i32::MIN / 4;
    // d[i*m + j]: best score with needle[..=i] matched and needle[i] at hay[j].
    // from[i*m + j]: where needle[i-1] was matched in that best alignment.
    // run[i*m + j]: the bonus the current consecutive run inherits.
    let mut d = vec![NONE; n * m];
    let mut from = vec![usize::MAX; n * m];
    let mut run = vec![0; n * m];
    for j in 0..m {
        if hay[j] == needle[0] {
            d[j] = MATCH + bonus[j] * FIRST_CHAR_MULTIPLIER - (j as i32 * LEADING).min(LEADING_MAX);
            run[j] = bonus[j];
        }
    }
    for (i, &want) in needle.iter().enumerate().skip(1) {
        let (p, cur) = ((i - 1) * m, i * m);
        // best: max over k <= j-2 of d[p+k] - gap(j-1-k), with its k. Skipping
        // g characters costs GAP_START + (g-1)*GAP_EXTEND.
        let mut best = NONE;
        let mut best_at = usize::MAX;
        for j in 1..m {
            if j >= 2 {
                if best > NONE {
                    best -= GAP_EXTEND;
                }
                let cand = d[p + j - 2] - GAP_START;
                if cand > best {
                    best = cand;
                    best_at = j - 2;
                }
            }
            if hay[j] != want {
                continue;
            }
            let run_bonus = run[p + j - 1].max(bonus[j]).max(BONUS_CONSECUTIVE);
            let consecutive = if d[p + j - 1] > NONE { d[p + j - 1] + run_bonus } else { NONE };
            let gapped = if best > NONE { best + bonus[j] } else { NONE };
            if consecutive == NONE && gapped == NONE {
                continue;
            }
            if consecutive >= gapped {
                d[cur + j] = consecutive + MATCH;
                from[cur + j] = j - 1;
                run[cur + j] = run_bonus;
            } else {
                d[cur + j] = gapped + MATCH;
                from[cur + j] = best_at;
                run[cur + j] = bonus[j];
            }
        }
    }
    let last = (n - 1) * m;
    let (end, &score) = d[last..].iter().enumerate().max_by_key(|&(j, s)| (*s, std::cmp::Reverse(j)))?;
    if score <= NONE {
        return None;
    }
    let mut positions = vec![0; n];
    let mut j = end;
    for i in (0..n).rev() {
        positions[i] = j;
        j = from[i * m + j];
    }
    let mut score = score;
    if positions[0] == 0 && hay.len() >= n && hay[..n] == *needle {
        score += BONUS_PREFIX;
    }
    Some(Match { score, positions })
}

fn is_subsequence(needle: &[char], hay: &[char]) -> bool {
    let mut it = hay.iter();
    needle.iter().all(|c| it.any(|h| h == c))
}

/// Byte ranges of `label` covering the matched character `positions`,
/// merged into runs (for highlighting).
pub fn byte_ranges(label: &str, positions: &[usize]) -> Vec<std::ops::Range<usize>> {
    let mut out: Vec<std::ops::Range<usize>> = Vec::new();
    let mut want = positions.iter().copied().peekable();
    for (ci, (bi, ch)) in label.char_indices().enumerate() {
        if want.peek() != Some(&ci) {
            continue;
        }
        want.next();
        let r = bi..bi + ch.len_utf8();
        match out.last_mut() {
            Some(last) if last.end == r.start => last.end = r.end,
            _ => out.push(r),
        }
    }
    out
}

/// A label that fits what was typed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Found {
    /// Its place in the list that was searched.
    pub index: u32,
    pub score: i32,
    /// The characters that fit, for marking them.
    pub positions: Vec<u32>,
}

/// How well something fits, the best last.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    /// Somewhere in the words it's also found by.
    InMore,
    /// The beginning of one of those words.
    StartsMore,
    InName,
    /// Beginnings of words of its name, like `nt` in "New tab".
    Initials,
    StartsName,
}

fn starts_word(chars: &[char], at: usize) -> bool {
    at == 0 || !chars[at - 1].is_alphanumeric() || (chars[at].is_uppercase() && !chars[at - 1].is_uppercase())
}

/// Where `word` (in lower case) is in `text`, at the beginning of a word if it can be.
fn place(word: &[char], text: &[char]) -> Option<(bool, usize)> {
    let same = |a: &char, b: &char| a.to_lowercase().eq(b.to_lowercase());
    let mut inside = None;
    for at in 0..(text.len() + 1).saturating_sub(word.len()) {
        if text[at..at + word.len()].iter().zip(word).all(|(a, b)| same(a, b)) {
            if starts_word(text, at) {
                return Some((true, at));
            }
            inside.get_or_insert((false, at));
        }
    }
    inside
}

/// How `label` fits all of `words`, and what of its name to mark.
fn fit(query: &str, words: &[Vec<char>], label: &str) -> Option<(Fit, i32, Vec<u32>)> {
    let (name, more) = label.split_once('\n').unwrap_or((label, ""));
    let (name_chars, more) = (name.chars().collect::<Vec<_>>(), more.chars().collect::<Vec<_>>());
    let loose = fuzzy_match(query, name);
    // All letters begin a word, or follow one that does.
    let initials = loose.as_ref().filter(|m| {
        let at = &m.positions;
        at.iter().enumerate().all(|(i, &p)| starts_word(&name_chars, p) || (i > 0 && at[i - 1] + 1 == p))
    });
    let initials = initials.map(|m| (Fit::Initials, m.score, m.positions.iter().map(|&p| p as u32).collect()));
    let mut worst = Fit::StartsName;
    let mut marks = Vec::new();
    for w in words {
        let one = match (place(w, &name_chars), place(w, &more)) {
            (Some((start, at)), _) => {
                marks.extend(at as u32..(at + w.len()) as u32);
                if start { Fit::StartsName } else { Fit::InName }
            }
            (None, Some((true, _))) => Fit::StartsMore,
            (None, Some(_)) if w.len() > 2 => Fit::InMore,
            _ => return initials,
        };
        worst = worst.min(one);
    }
    if worst < Fit::Initials && initials.is_some() {
        return initials;
    }
    marks.sort_unstable();
    marks.dedup();
    Some((worst, loose.map_or(0, |m| m.score), marks))
}

/// The labels that fit `query`, best first. Each may have more words to find
/// it by after a line break; those count less and aren't marked. Letters
/// scattered over a name only count where nothing has the words themselves:
/// "path" isn't "Floating pane width".
#[uniffi::export]
pub fn search(query: &str, labels: &[String]) -> Vec<Found> {
    let words: Vec<Vec<char>> = query.split_whitespace().map(|w| w.to_lowercase().chars().collect()).collect();
    let mut found: Vec<(Fit, Found)> = labels
        .iter()
        .enumerate()
        .filter_map(|(i, l)| fit(query, &words, l).map(|(fit, score, positions)| (fit, Found { index: i as u32, score, positions })))
        .collect();
    if found.is_empty() {
        let own = |l: &String| fuzzy_match(query, l.split('\n').next().unwrap_or_default());
        found = labels
            .iter()
            .enumerate()
            .filter_map(|(i, l)| own(l).map(|m| (i, m)))
            .map(|(i, m)| {
                (Fit::Initials, Found { index: i as u32, score: m.score, positions: m.positions.iter().map(|&p| p as u32).collect() })
            })
            .collect();
    }
    found.sort_by_key(|(fit, f)| (std::cmp::Reverse((*fit, f.score)), f.index));
    found.into_iter().map(|(_, f)| f).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_beats_a_search_word() {
        let labels = ["Close\ntab end".to_string(), "New tab".into(), "Copy".into()];
        let found = search("tab", &labels);
        assert_eq!(found.iter().map(|f| f.index).collect::<Vec<_>>(), [1, 0]);
        assert_eq!((&found[0].positions[..], &found[1].positions[..]), (&[4, 5, 6][..], &[][..]));
        assert_eq!(search("", &labels).len(), 3);
    }

    #[test]
    fn scattered_letters_are_the_last_resort() {
        let labels: Vec<String> = [
            "Floating pane width",
            "Your folders\nPATH programs",
            "New tab",
            "Font",
            "Forget sent texts",
            "Text size\nfont bigger",
            "Theme",
        ]
        .map(Into::into)
        .into();
        let names = |q: &str| search(q, &labels).iter().map(|f| labels[f.index as usize].split('\n').next().unwrap()).collect::<Vec<_>>();
        assert_eq!(names("path"), ["Your folders"]);
        assert_eq!(names("font"), ["Font", "Text size"]);
        assert_eq!(names("nt")[0], "New tab");
        assert_eq!(names("ntab"), ["New tab"]);
        assert_eq!(names("size text"), ["Text size"]);
        // A slip still finds it.
        assert_eq!(names("teme"), ["Theme"]);
        assert_eq!(search("size", &labels)[0].positions, [5, 6, 7, 8]);
    }

    fn score(q: &str, label: &str) -> i32 {
        fuzzy_match(q, label).unwrap_or_else(|| panic!("{q:?} should match {label:?}")).score
    }

    /// `labels` sorted best first for `q` (non-matches dropped).
    fn rank<'a>(q: &str, labels: &[&'a str]) -> Vec<&'a str> {
        let mut v: Vec<(i32, &str)> = labels.iter().filter_map(|l| fuzzy_match(q, l).map(|m| (m.score, *l))).collect();
        v.sort_by_key(|&(s, l)| (std::cmp::Reverse(s), l));
        v.into_iter().map(|(_, l)| l).collect()
    }

    #[test]
    fn subsequence_required() {
        assert!(fuzzy_match("xyz", "Open settings").is_none());
        assert!(fuzzy_match("sto", "Open settings").is_none(), "order matters within a word");
        assert!(fuzzy_match("opn", "Open settings").is_some());
        assert!(fuzzy_match("OPEN", "open settings").is_some(), "case-insensitive");
    }

    #[test]
    fn empty_query_matches_everything() {
        assert_eq!(fuzzy_match("", "anything"), Some(Match { score: 0, positions: vec![] }));
        assert_eq!(fuzzy_match("   ", "anything").unwrap().score, 0);
    }

    #[test]
    fn words_match_in_any_order() {
        let m = fuzzy_match("settings open", "Settings: Open settings").unwrap();
        assert!(m.positions.contains(&10), "{m:?}"); // 'O' of Open
        assert!(fuzzy_match("shell rel", "Shell: Reload running shells").is_some());
        assert!(fuzzy_match("rel shell", "Shell: Reload running shells").is_some());
        assert!(fuzzy_match("rel zzz", "Shell: Reload running shells").is_none(), "every word must match");
    }

    #[test]
    fn positions_point_at_the_best_alignment() {
        // "os" → O(pen) S(ettings), not the s's inside words.
        assert_eq!(fuzzy_match("os", "Open settings").unwrap().positions, [0, 5]);
        // A contiguous run beats scattered letters.
        assert_eq!(fuzzy_match("set", "Show recent: settings").unwrap().positions, [13, 14, 15]);
    }

    #[test]
    fn word_starts_beat_inner_letters() {
        assert!(score("os", "Open settings") > score("os", "Close settings"));
        assert_eq!(rank("rs", &["Terminal: Paste", "Shell: Reload running shells", "Users"])[0], "Shell: Reload running shells");
        assert_eq!(rank("ks", &["Settings: Keyboard shortcuts", "Tasks"])[0], "Settings: Keyboard shortcuts");
    }

    #[test]
    fn camel_case_and_digits_are_boundaries() {
        assert!(score("ms", "openMySettings") > score("ms", "dimsum"));
        assert_eq!(fuzzy_match("1t", "base16Theme").unwrap().positions, [4, 6]);
    }

    #[test]
    fn exact_and_prefix_win() {
        let labels = ["Terminal: Paste", "Settings: Appearance", "Paste"];
        assert_eq!(rank("paste", &labels)[0], "Paste");
        assert!(score("copy", "Copy the selection") > score("copy", "Terminal: Copy"));
        assert!(score("cop", "Terminal: Copy") > score("cop", "Show color picker"));
    }

    #[test]
    fn consecutive_beats_gaps() {
        assert!(score("font", "Bigger font") > score("font", "fold on things"));
        assert!(score("zoom", "Zoom in") > score("zoom", "Zero out of mind"));
    }

    #[test]
    fn earlier_is_better_all_else_equal() {
        assert!(score("x", "x---------") > score("x", "--------- x"));
    }

    #[test]
    fn unicode_labels() {
        let m = fuzzy_match("über", "Öffnen: Über goatty").unwrap();
        assert_eq!(m.positions, [8, 9, 10, 11]);
        assert_eq!(byte_ranges("Öffnen: Über goatty", &m.positions), vec![9..14]);
        assert!(fuzzy_match("ö", "Öffnen").is_some());
    }

    #[test]
    fn byte_ranges_merge_runs() {
        assert_eq!(byte_ranges("Open settings", &[0, 1, 5]), [0..2, 5..6]);
        assert_eq!(byte_ranges("abc", &[]), Vec::<std::ops::Range<usize>>::new());
    }

    #[test]
    fn scoring_is_fast() {
        // 500 commands, a 6-letter query: the palette re-ranks on every keystroke.
        let labels: Vec<String> =
            (0..500).map(|i| format!("Category {i}: Do the thing number {i} with some longer description text")).collect();
        let start = std::time::Instant::now();
        let mut hits = 0;
        for _ in 0..10 {
            for l in &labels {
                hits += usize::from(fuzzy_match("thnum desc", l).is_some());
            }
        }
        let per_pass = start.elapsed() / 10;
        assert_eq!(hits, 5000);
        eprintln!("fuzzy: {per_pass:?} per 500 labels");
        // Generous so slow CI machines pass; ~1 ms on a desktop. CI compiles the
        // workspace crates at opt-level 0, where it is ~25 ms on a Mac runner.
        assert!(per_pass < std::time::Duration::from_millis(100), "{per_pass:?} per 500 labels");
    }
}
