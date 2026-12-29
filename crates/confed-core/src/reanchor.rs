//! Re-anchoring inline comments after the page text has been edited.
//!
//! confed stores inline comments in a sidecar rather than as invisible markers
//! in the body (see docs/design/03-conversion-and-conflicts.md §4), which means
//! an anchor has to be *found* again each time the body changes. The rules, in
//! order, are deliberately conservative: it is far better to mark a comment
//! orphaned than to attach it to the wrong sentence.
//!
//! 1. The anchor text with its original surrounding context, matched exactly.
//! 2. The anchor text alone, if it occurs exactly once.
//! 3. The anchor text occurring several times — pick the occurrence whose
//!    context matches best, and only if one clearly wins.
//! 4. A fuzzy window match above a high similarity threshold.
//! 5. Otherwise: orphaned. Never guessed at, and never deleted server-side.

use std::collections::HashMap;

use confed_api::InlineAnchor;

/// How much of the surrounding text is kept as context.
const CONTEXT_CHARS: usize = 32;

/// Minimum similarity for a fuzzy match. High on purpose: a wrong anchor is
/// worse than an orphaned one.
const FUZZY_THRESHOLD: f64 = 0.75;

/// A fuzzy match only wins if it beats the runner-up by this margin, so
/// repeated boilerplate does not get anchored arbitrarily.
const AMBIGUITY_MARGIN: f64 = 0.05;

/// When fewer occurrences of an anchor's text are left than there were, the
/// one it was on may be among those deleted: an occurrence that is left only
/// counts as its own if the text around it is at least this much like the
/// recorded context.
const LOST_OCCURRENCE_CONTEXT: f64 = 0.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MatchKind {
    /// Text and context both matched exactly.
    Exact,
    /// The text occurs exactly once.
    Unique,
    /// Several occurrences; context picked the winner.
    ByContext,
    /// Approximate match above the threshold.
    Fuzzy,
    /// Not found; the comment is kept but flagged.
    Orphaned,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reanchored {
    pub anchor: InlineAnchor,
    pub kind: MatchKind,
    /// Byte offset of the anchor text in the body, when it was found.
    pub offset: Option<usize>,
}

impl Reanchored {
    pub fn is_orphaned(&self) -> bool {
        self.kind == MatchKind::Orphaned
    }
}

/// Locate `anchor` in `body` and return it with refreshed context.
pub fn reanchor(anchor: &InlineAnchor, body: &str) -> Reanchored {
    if anchor.text.is_empty() {
        return orphan(anchor);
    }

    // 1. Text plus its recorded context, exactly as it was.
    let with_context = format!(
        "{}{}{}",
        anchor.context_before, anchor.text, anchor.context_after
    );
    if !anchor.context_before.is_empty() || !anchor.context_after.is_empty() {
        if let Some(start) = body.find(&with_context) {
            let offset = start + anchor.context_before.len();
            return found(anchor, body, offset, MatchKind::Exact);
        }
    }

    let occurrences: Vec<usize> = body.match_indices(&anchor.text).map(|(i, _)| i).collect();
    // The text was one of several, and some are gone: the one the comment
    // was on may be among them, and is never swapped for another.
    let some_gone = anchor
        .match_count
        .is_some_and(|was| occurrences.len() < was);

    // 2. Exactly one occurrence: unambiguous — unless it is all that is left
    //    of several and its surroundings say it is another one.
    if occurrences.len() == 1 {
        if some_gone && context_similarity(anchor, body, occurrences[0]) < LOST_OCCURRENCE_CONTEXT {
            return orphan(anchor);
        }
        return found(anchor, body, occurrences[0], MatchKind::Unique);
    }

    // 3. Several occurrences: let the surrounding text decide, but only if one
    //    candidate is clearly better than the rest.
    if occurrences.len() > 1 {
        let mut scored: Vec<(usize, f64)> = occurrences
            .iter()
            .map(|&offset| (offset, context_similarity(anchor, body, offset)))
            .collect();
        scored.sort_by(|a, b| b.1.total_cmp(&a.1));

        let (best_offset, best_score) = scored[0];
        let runner_up = scored[1].1;
        if some_gone && best_score < LOST_OCCURRENCE_CONTEXT {
            return orphan(anchor);
        }
        if best_score > runner_up + AMBIGUITY_MARGIN {
            return found(anchor, body, best_offset, MatchKind::ByContext);
        }
        // Equally plausible everywhere — refuse to guess.
        return orphan(anchor);
    }

    // 4. The text itself changed: look for something close enough.
    if let Some((offset, score)) = best_fuzzy_window(&anchor.text, body) {
        if score >= FUZZY_THRESHOLD {
            return found(anchor, body, offset, MatchKind::Fuzzy);
        }
    }

    orphan(anchor)
}

/// [`reanchor`] for an anchor taken from `base`, the body it was on. When
/// fewer occurrences of its text are left in `body` than `base` had, the one
/// found is the anchor's only if the line the anchor was on is still there,
/// as the line it is on: a diff of the two bodies says where each line went.
/// Two alike paragraphs share most of their context, so looking like the
/// anchor's surroundings is not enough — the one left may be the other.
pub fn reanchor_from(anchor: &InlineAnchor, base: &str, body: &str) -> Reanchored {
    let found = reanchor(anchor, body);
    let (Some(offset), Some(mine)) = (found.offset, anchor.match_index) else {
        return found;
    };
    let was: Vec<usize> = base.match_indices(&anchor.text).map(|(i, _)| i).collect();
    if was.len() < 2 || body.matches(&anchor.text).count() >= was.len() {
        return found;
    }
    let Some(&at) = was.get(mine) else {
        return orphan(anchor);
    };
    let line_of = |text: &str, offset: usize| text[..offset].matches('\n').count();
    let (base_line, body_line) = (line_of(base, at), line_of(body, offset));
    let diff = similar::TextDiff::from_lines(base, body);
    for op in diff.ops() {
        match *op {
            similar::DiffOp::Equal {
                old_index,
                new_index,
                len,
            } if (old_index..old_index + len).contains(&base_line) => {
                let kept = new_index + (base_line - old_index) == body_line;
                return if kept { found } else { orphan(anchor) };
            }
            similar::DiffOp::Replace {
                old_index,
                old_len,
                new_index,
                new_len,
            } if (old_index..old_index + old_len).contains(&base_line) => {
                let kept = (new_index..new_index + new_len).contains(&body_line);
                return if kept { found } else { orphan(anchor) };
            }
            similar::DiffOp::Delete {
                old_index, old_len, ..
            } if (old_index..old_index + old_len).contains(&base_line) => {
                return orphan(anchor);
            }
            _ => {}
        }
    }
    found
}

/// The anchor for the span `body[start..end]`, with fresh context — what a
/// mark found in the file says about where its comment sits.
pub fn anchor_at(body: &str, start: usize, end: usize, marker_ref: Option<String>) -> InlineAnchor {
    let text = &body[start..end];
    let (match_index, match_count) = occurrence(body, text, start);
    InlineAnchor {
        text: text.to_string(),
        context_before: take_before(body, start),
        context_after: take_after(body, end),
        marker_ref,
        orphaned: false,
        match_index,
        match_count,
    }
}

/// Which occurrence of `text` the one at `start` is, and how many there are.
fn occurrence(body: &str, text: &str, start: usize) -> (Option<usize>, Option<usize>) {
    if text.is_empty() {
        return (None, None);
    }
    let count = body.matches(text).count();
    let index = body
        .match_indices(text)
        .take_while(|(i, _)| *i < start)
        .count();
    (Some(index.min(count.saturating_sub(1))), Some(count))
}

/// Re-anchor a batch, reporting how many ended up orphaned.
pub fn reanchor_all(anchors: &[InlineAnchor], body: &str) -> Vec<Reanchored> {
    anchors.iter().map(|a| reanchor(a, body)).collect()
}

fn found(anchor: &InlineAnchor, body: &str, offset: usize, kind: MatchKind) -> Reanchored {
    let end = offset + anchor.text.len();
    let (match_index, match_count) = occurrence(body, &anchor.text, offset);
    Reanchored {
        anchor: InlineAnchor {
            text: anchor.text.clone(),
            context_before: take_before(body, offset),
            context_after: take_after(body, end),
            marker_ref: anchor.marker_ref.clone(),
            orphaned: false,
            match_index,
            match_count,
        },
        kind,
        offset: Some(offset),
    }
}

fn orphan(anchor: &InlineAnchor) -> Reanchored {
    Reanchored {
        anchor: InlineAnchor {
            orphaned: true,
            ..anchor.clone()
        },
        kind: MatchKind::Orphaned,
        offset: None,
    }
}

/// How well the text around `offset` matches the anchor's recorded context.
fn context_similarity(anchor: &InlineAnchor, body: &str, offset: usize) -> f64 {
    let before = take_before(body, offset);
    let after = take_after(body, offset + anchor.text.len());
    (similarity(&anchor.context_before, &before) + similarity(&anchor.context_after, &after)) / 2.0
}

/// Best approximate match for `needle`, scanning windows of the body.
///
/// Several window widths are tried, because the common edit is a few words
/// inserted into or removed from the anchored span: a window fixed at the
/// original length can never score well against "first week *onboarding*
/// checklist". Windows start at character boundaries and are stepped coarsely —
/// this is a best-effort fallback, not a search engine.
fn best_fuzzy_window(needle: &str, body: &str) -> Option<(usize, f64)> {
    if body.is_empty() {
        return None;
    }
    let needle_len = needle.chars().count();
    let chars: Vec<(usize, char)> = body.char_indices().collect();
    if chars.is_empty() || chars.len() * 2 < needle_len {
        return None;
    }

    let widths: Vec<usize> = [
        needle_len * 3 / 4,
        needle_len,
        needle_len * 3 / 2,
        needle_len * 2,
    ]
    .into_iter()
    .map(|w| w.max(1))
    .collect();

    // Candidate starts: a coarse sweep, plus every place the anchor's opening
    // words still appear. Alignment matters more than density — a window that
    // begins a few characters early carries junk that drags the score below the
    // threshold even when the rest matches well.
    let step = (needle_len / 4).max(1);
    let mut starts: Vec<usize> = (0..chars.len()).step_by(step).collect();
    for lead in leading_words(needle) {
        starts.extend(
            body.match_indices(&lead)
                .map(|(i, _)| char_index(&chars, i)),
        );
    }
    starts.sort_unstable();
    starts.dedup();

    // Every width from one start is a prefix of the widest window, so a single
    // pass over that window scores them all — at the cost of reading it once,
    // rather than diffing each window from scratch.
    let lcs = Lcs::new(needle);
    let mut best: Option<(usize, f64)> = None;
    for start in starts {
        if start >= chars.len() {
            continue;
        }
        let mut scan = lcs.scan();
        let mut read = start;
        for &width in &widths {
            let end_index = (start + width).min(chars.len());
            for &(_, c) in chars.get(read..end_index).unwrap_or_default() {
                lcs.push(&mut scan, c);
            }
            read = read.max(end_index);

            let score = ratio(lcs.length(&scan), needle_len, end_index - start);
            if best.is_none_or(|(_, b)| score > b) {
                best = Some((chars[start].0, score));
            }
        }
    }
    best
}

/// The length of the longest common subsequence of a fixed pattern and a text
/// read one character at a time, so that every prefix of the text is measured
/// in a single pass: the bit-parallel form of Hyyrö (2004), one bit per pattern
/// character.
struct Lcs {
    /// For each character, the pattern positions it occupies.
    masks: HashMap<char, Vec<u64>>,
    words: usize,
    len: usize,
}

impl Lcs {
    fn new(pattern: &str) -> Self {
        let len = pattern.chars().count();
        let words = len.div_ceil(64).max(1);
        let mut masks: HashMap<char, Vec<u64>> = HashMap::new();
        for (i, c) in pattern.chars().enumerate() {
            masks.entry(c).or_insert_with(|| vec![0; words])[i / 64] |= 1 << (i % 64);
        }
        Lcs { masks, words, len }
    }

    /// The state before any text has been read.
    fn scan(&self) -> Vec<u64> {
        vec![!0; self.words]
    }

    /// Read one more character of the text: `V' = (V + (V & M)) | (V & !M)`,
    /// added across the words with carry.
    fn push(&self, scan: &mut [u64], c: char) {
        // A character the pattern lacks leaves the state as it is.
        let Some(mask) = self.masks.get(&c) else {
            return;
        };
        let mut carry = false;
        for (v, &m) in scan.iter_mut().zip(mask) {
            let (sum, c1) = v.overflowing_add(*v & m);
            let (sum, c2) = sum.overflowing_add(u64::from(carry));
            carry = c1 || c2;
            *v = sum | (*v & !m);
        }
    }

    /// The LCS of the pattern and the text read so far: the zero bits among
    /// the pattern's positions.
    fn length(&self, scan: &[u64]) -> usize {
        let ones: usize = scan
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let used = self.len.saturating_sub(i * 64).min(64);
                let mask = if used == 64 { !0 } else { (1u64 << used) - 1 };
                (v & mask).count_ones() as usize
            })
            .sum();
        self.len - ones
    }
}

/// The similarity of two texts of `a` and `b` characters sharing a common
/// subsequence of `common`, as `similarity` measures it.
fn ratio(common: usize, a: usize, b: usize) -> f64 {
    match (a, b) {
        (0, 0) => 1.0,
        (0, _) | (_, 0) => 0.0,
        _ => 2.0 * common as f64 / (a + b) as f64,
    }
}

/// The first word and first two words of the anchor, when they are long enough
/// to be worth searching for.
fn leading_words(needle: &str) -> Vec<String> {
    let words: Vec<&str> = needle.split_whitespace().collect();
    let mut out = Vec::new();
    if let Some(first) = words.first().filter(|w| w.chars().count() >= 3) {
        out.push((*first).to_string());
        if words.len() > 1 {
            out.push(format!("{first} {}", words[1]));
        }
    }
    out
}

fn char_index(chars: &[(usize, char)], byte_offset: usize) -> usize {
    chars.partition_point(|(i, _)| *i < byte_offset)
}

/// Character-level similarity in `[0, 1]`.
fn similarity(a: &str, b: &str) -> f64 {
    if a.is_empty() && b.is_empty() {
        return 1.0;
    }
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    similar::TextDiff::from_chars(a, b).ratio() as f64
}

fn take_before(body: &str, offset: usize) -> String {
    let start = floor_boundary(body, offset.saturating_sub(CONTEXT_CHARS * 4));
    let slice = &body[start..offset.min(body.len())];
    slice
        .chars()
        .rev()
        .take(CONTEXT_CHARS)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn take_after(body: &str, offset: usize) -> String {
    if offset >= body.len() {
        return String::new();
    }
    let start = ceil_boundary(body, offset);
    body[start..].chars().take(CONTEXT_CHARS).collect()
}

fn floor_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

fn ceil_boundary(text: &str, mut index: usize) -> usize {
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    fn anchor(text: &str, before: &str, after: &str) -> InlineAnchor {
        InlineAnchor {
            text: text.into(),
            context_before: before.into(),
            context_after: after.into(),
            marker_ref: Some("m1".into()),
            orphaned: false,
            ..Default::default()
        }
    }

    #[test]
    fn an_untouched_body_matches_exactly() {
        let body = "During your first week checklist you will meet the team.";
        let result = reanchor(
            &anchor("first week checklist", "During your ", " you will"),
            body,
        );

        assert_eq!(result.kind, MatchKind::Exact);
        assert!(!result.is_orphaned());
        assert_eq!(result.offset, Some(body.find("first week").unwrap()));
        assert_eq!(result.anchor.marker_ref.as_deref(), Some("m1"));
    }

    #[test]
    fn a_moved_paragraph_still_matches_on_unique_text() {
        let body =
            "A new opening paragraph.\n\nCompletely different lead-in: first week checklist.";
        let result = reanchor(
            &anchor("first week checklist", "During your ", " you will"),
            body,
        );

        assert_eq!(result.kind, MatchKind::Unique);
        assert!(!result.is_orphaned());
        // The context is refreshed so the next edit has better information.
        assert!(result.anchor.context_before.contains("lead-in"));
    }

    #[test]
    fn deleted_anchor_text_is_orphaned_not_guessed() {
        let body = "The whole section about onboarding is gone now.";
        let result = reanchor(
            &anchor("quarterly revenue projections", "See the ", " below"),
            body,
        );

        assert_eq!(result.kind, MatchKind::Orphaned);
        assert!(result.anchor.orphaned);
        assert_eq!(result.offset, None);
        // The original anchor text is preserved so a human can still find it.
        assert_eq!(result.anchor.text, "quarterly revenue projections");
    }

    /// A comment on the second of two occurrences whose sentence was deleted
    /// is orphaned — never moved onto the occurrence that is left.
    #[test]
    fn the_commented_occurrence_deleted_orphans_the_comment() {
        let before = "Alpha beta Gamma delta one.\n\nThen later on, Gamma delta two.";
        let at = before.rfind("Gamma delta").unwrap();
        let stored = anchor_at(before, at, at + "Gamma delta".len(), Some("m1".into()));
        assert_eq!((stored.match_index, stored.match_count), (Some(1), Some(2)));

        let after = "Alpha beta Gamma delta one.";
        let result = reanchor(&stored, after);
        assert_eq!(result.kind, MatchKind::Orphaned, "{result:?}");

        // The other occurrence deleted instead: the comment's own is left, and
        // its context says so.
        let after = "Then later on, Gamma delta two.";
        let result = reanchor(&stored, after);
        assert!(!result.is_orphaned(), "{result:?}");
        assert_eq!(result.offset, after.find("Gamma"));
        assert_eq!(
            (result.anchor.match_index, result.anchor.match_count),
            (Some(0), Some(1))
        );

        // One of three gone: the two left are not a pick between them.
        let x = "In the first chapter we meet Gamma delta and friends.";
        let y = "Somewhere in the middle part, Gamma delta returns home.";
        let z = "At the very end of the story, Gamma delta waves goodbye.";
        let three = format!("{x}\n\n{y}\n\n{z}");
        let at = three.rfind("Gamma delta").unwrap();
        let stored = anchor_at(&three, at, at + "Gamma delta".len(), None);
        let result = reanchor(&stored, &format!("{x}\n\n{y}"));
        assert_eq!(result.kind, MatchKind::Orphaned, "{result:?}");
    }

    #[test]
    fn repeated_text_with_intact_context_matches_exactly() {
        let body = "Step one: click save.\n\nLater on, in the admin panel: click save.";
        let result = reanchor(&anchor("click save", "in the admin panel: ", ""), body);

        assert_eq!(result.kind, MatchKind::Exact);
        assert!(
            result.offset.unwrap() > body.find("Step one").unwrap(),
            "the second one"
        );
    }

    #[test]
    fn repeated_text_is_disambiguated_by_similar_context() {
        // The context drifted (a comma became a colon), so the exact path fails
        // and the nearby wording has to decide which occurrence is meant.
        let body = "Step one: click save.\n\nLater on, in the admin panel: click save.";
        let result = reanchor(&anchor("click save", "in the admin panel, ", ""), body);

        assert_eq!(result.kind, MatchKind::ByContext);
        assert!(result.offset.unwrap() > body.find("Step one").unwrap());
        assert!(result.anchor.context_before.contains("admin panel"));
    }

    #[test]
    fn repeated_text_with_no_distinguishing_context_is_orphaned() {
        let body = "click save\nclick save\nclick save";
        let result = reanchor(&anchor("click save", "", ""), body);

        assert_eq!(
            result.kind,
            MatchKind::Orphaned,
            "an arbitrary pick would be worse"
        );
    }

    #[test]
    fn an_edit_inside_the_anchor_still_matches_fuzzily() {
        let body = "Please review the first week onboarding checklist before Monday.";
        let result = reanchor(
            &anchor("first week checklist", "review the ", " before"),
            body,
        );

        assert_eq!(result.kind, MatchKind::Fuzzy, "close enough to re-attach");
        assert!(!result.is_orphaned());
    }

    #[test]
    fn a_wholly_different_body_does_not_produce_a_fuzzy_match() {
        let body = "Quarterly financial results and the associated board commentary.";
        let result = reanchor(&anchor("first week checklist", "During your ", ""), body);
        assert_eq!(result.kind, MatchKind::Orphaned);
    }

    #[test]
    fn unicode_bodies_never_slice_on_a_bad_boundary() {
        let body = "Añadir la lista de verificación de la primera semana — y después revisarla.";
        let result = reanchor(
            &anchor("lista de verificación", "Añadir la ", " de la"),
            body,
        );

        assert!(!result.is_orphaned());
        assert!(body.is_char_boundary(result.offset.unwrap()));
        // Refreshed context must itself be valid UTF-8 slices of the body.
        assert!(!result.anchor.context_before.is_empty());
    }

    #[test]
    fn an_empty_anchor_is_orphaned_rather_than_matching_everything() {
        let result = reanchor(&anchor("", "", ""), "any body at all");
        assert_eq!(result.kind, MatchKind::Orphaned);
    }

    #[test]
    fn an_empty_body_orphans_every_anchor() {
        let results = reanchor_all(&[anchor("something", "", "")], "");
        assert!(results[0].is_orphaned());
    }

    #[test]
    fn context_is_capped_so_the_sidecar_stays_readable() {
        let body = format!("{} TARGET {}", "x".repeat(500), "y".repeat(500));
        let result = reanchor(&anchor("TARGET", "", ""), &body);

        assert!(result.anchor.context_before.chars().count() <= CONTEXT_CHARS);
        assert!(result.anchor.context_after.chars().count() <= CONTEXT_CHARS);
    }

    proptest::proptest! {
        /// The one-pass measure scores every prefix exactly as a diff of it
        /// does, so the fuzzy fallback finds what it found before, only faster.
        #[test]
        fn one_pass_scores_match_a_diff(
            pattern in "[abc я\u{e9}]{0,100}",
            text in "[abcd я\u{e9}]{0,100}",
        ) {
            let lcs = Lcs::new(&pattern);
            let mut scan = lcs.scan();
            let a = pattern.chars().count();
            let chars: Vec<char> = text.chars().collect();
            for b in 0..=chars.len() {
                if b > 0 {
                    lcs.push(&mut scan, chars[b - 1]);
                }
                let prefix: String = chars[..b].iter().collect();
                let expected = similarity(&pattern, &prefix);
                let measured = ratio(lcs.length(&scan), a, b);
                proptest::prop_assert!(
                    (expected - measured).abs() < 1e-6,
                    "{pattern:?} against {prefix:?}: {measured}, a diff says {expected}"
                );
            }
        }
    }

    #[test]
    fn an_anchor_that_is_gone_from_a_long_page_is_given_up_on_quickly() {
        // Every pull re-checks every orphaned anchor, so a page with many of
        // them must not take seconds. A diff per window took about half a
        // second for this one.
        let words = [
            "Фраза",
            "данные",
            "поле",
            "значение",
            "Team",
            "Handbook",
            "guide",
        ];
        let body: String = (0..6000)
            .map(|i| words[i * 7 % words.len()])
            .collect::<Vec<_>>()
            .join(" ");
        let gone = anchor("совершенно другой текст, которого больше нет", "", "");

        let started = std::time::Instant::now();
        assert!(reanchor(&gone, &body).is_orphaned());
        let took = started.elapsed();
        // The regression this guards against took about 500 ms; an unoptimized
        // build on a busy machine (the rest of the suite running beside it)
        // can take 300, so its budget is wider.
        let budget = if cfg!(debug_assertions) { 450 } else { 250 };
        assert!(
            took < std::time::Duration::from_millis(budget),
            "took {took:?}"
        );
    }

    #[test]
    fn re_anchoring_twice_is_stable() {
        let body = "During your first week checklist you will meet the team.";
        let once = reanchor(
            &anchor("first week checklist", "During your ", " you will"),
            body,
        );
        let twice = reanchor(&once.anchor, body);

        assert_eq!(once.anchor, twice.anchor, "a settled anchor must not drift");
        assert_eq!(twice.kind, MatchKind::Exact);
    }

    /// Of two alike paragraphs, the second is deleted: the one left is the
    /// first, though its surroundings are much like the second's. A comment
    /// on the second is orphaned, one on the first stays. Next to each
    /// other, deleting either leaves the same text; the diff, as git's
    /// would, calls the later one gone.
    #[test]
    fn the_occurrence_left_of_two_alike_is_the_one_the_diff_keeps() {
        for (base, body) in [
            (
                "One sentence opens.\n\nRepeated words.\n\nA middle paragraph.\n\nRepeated words.\n",
                "One sentence opens.\n\nRepeated words.\n\nA middle paragraph.\n",
            ),
            (
                "One sentence opens.\n\nRepeated words.\n\nRepeated words.\n",
                "One sentence opens.\n\nRepeated words.\n",
            ),
        ] {
            let second = base.rfind("Repeated words.").unwrap();
            let first = base.find("Repeated words.").unwrap();
            let on_second = anchor_at(base, second, second + 15, None);
            assert!(reanchor_from(&on_second, base, body).is_orphaned(), "{base:?}");
            let on_first = anchor_at(base, first, first + 15, None);
            let kept = reanchor_from(&on_first, base, body);
            assert_eq!(kept.offset, body.find("Repeated words."), "{base:?}: {kept:?}");
        }
    }
}
