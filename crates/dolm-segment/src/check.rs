//! Checks on a finished translation.
//!
//! None of these prove a translation right. Each one catches a kind of damage
//! that's cheap to spot and easy to miss when reading quickly: a number that
//! changed, a paragraph that came back half as long as it went in.

use dolm_core::Lang;

/// Numbers in `source` that are missing from `target`, and numbers in
/// `target` that weren't in `source`, as counts.
///
/// Numbers get compared by value, written the way each language writes them:
/// "1,250.50" in English and "1.250,50" in German are the same number. A
/// numeric date counts as its parts, and month names count as their number,
/// so "14.03.2027" matches "March 14, 2027". Where a group of digits doesn't
/// read as a number in its language, its parts count one by one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NumberDiff {
    pub missing: usize,
    pub added: usize,
}

impl NumberDiff {
    pub fn is_empty(&self) -> bool {
        self.missing == 0 && self.added == 0
    }
}

pub fn numbers(source: &str, source_lang: Lang, target: &str, target_lang: Lang) -> NumberDiff {
    let mut want = values(source, source_lang);
    let mut got = values(target, target_lang);
    want.sort();
    got.sort();
    let (mut i, mut j) = (0, 0);
    let mut diff = NumberDiff::default();
    while i < want.len() && j < got.len() {
        match want[i].cmp(&got[j]) {
            std::cmp::Ordering::Equal => {
                i += 1;
                j += 1;
            }
            std::cmp::Ordering::Less => {
                diff.missing += 1;
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                diff.added += 1;
                j += 1;
            }
        }
    }
    diff.missing += want.len() - i;
    diff.added += got.len() - j;
    diff
}

/// Every number in `text` as a canonical string: no thousands separators, a
/// full stop as the decimal mark, no leading zeros.
fn values(text: &str, lang: Lang) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let mut k = 0;
    while k < chars.len() {
        let (start, c) = chars[k];
        if !c.is_ascii_digit() {
            k += 1;
            continue;
        }
        // A run of digits with single separators between them.
        let mut end_k = k;
        while end_k + 1 < chars.len() {
            let next = chars[end_k + 1].1;
            if next.is_ascii_digit() {
                end_k += 1;
            } else if matches!(next, '.' | ',' | '/' | '-')
                && chars
                    .get(end_k + 2)
                    .is_some_and(|(_, d)| d.is_ascii_digit())
            {
                end_k += 2;
            } else {
                break;
            }
        }
        let end = chars.get(end_k + 1).map_or(text.len(), |&(i, _)| i);
        push_number(&text[start..end], lang, &mut out);
        k = end_k + 1;
    }
    for word in text.split(|c: char| !c.is_alphabetic()) {
        if let Some(month) = month_number(word) {
            out.push(month.to_string());
        }
    }
    out
}

/// Read a run of digits the way `lang` writes numbers, or failing that the
/// way the other language does. A model that keeps "1.250,50" in an English
/// translation hasn't changed the number, and the check shouldn't say so.
/// "1,250" stays ambiguous and reads as 1250 in English, which is what an
/// English reader would see.
fn push_number(run: &str, lang: Lang, out: &mut Vec<String>) {
    let english = (',', '.');
    let german = ('.', ',');
    let (own, other) = match lang {
        Lang::En => (english, german),
        Lang::De => (german, english),
    };
    if let Some(value) =
        parse_number(run, own.0, own.1).or_else(|| parse_number(run, other.0, other.1))
    {
        out.push(value);
        return;
    }
    for part in run.split(['.', ',', '/', '-']) {
        out.push(canonical_integer(part));
    }
}

/// Read `run` as one number: groups of three after the thousands separator,
/// at most one decimal mark after them. `None` if it doesn't fit.
fn parse_number(run: &str, thousands: char, decimal: char) -> Option<String> {
    if run.contains(['/', '-']) {
        return None;
    }
    let (int, frac) = match run.split_once(decimal) {
        Some((int, frac)) if !frac.contains([thousands, decimal]) => (int, Some(frac)),
        Some(_) => return None,
        None => (run, None),
    };
    let mut groups = int.split(thousands);
    let first = groups.next()?;
    let rest: Vec<&str> = groups.collect();
    if !rest.is_empty() && (first.len() > 3 || rest.iter().any(|g| g.len() != 3)) {
        return None;
    }
    let mut digits = first.to_owned();
    for g in rest {
        digits.push_str(g);
    }
    let mut value = canonical_integer(&digits);
    if let Some(frac) = frac {
        let frac = frac.trim_end_matches('0');
        if !frac.is_empty() {
            value.push('.');
            value.push_str(frac);
        }
    }
    Some(value)
}

fn canonical_integer(digits: &str) -> String {
    let trimmed = digits.trim_start_matches('0');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}

/// Full month names in German and English. Abbreviations and "May" in
/// sentence position are too ambiguous ("Mai" isn't, "may" is), so English
/// "May" only counts with a capital letter, and short forms don't count.
fn month_number(word: &str) -> Option<u32> {
    const MONTHS: [(&str, &str); 12] = [
        ("Januar", "January"),
        ("Februar", "February"),
        ("März", "March"),
        ("April", "April"),
        ("Mai", "May"),
        ("Juni", "June"),
        ("Juli", "July"),
        ("August", "August"),
        ("September", "September"),
        ("Oktober", "October"),
        ("November", "November"),
        ("Dezember", "December"),
    ];
    MONTHS
        .iter()
        .position(|&(de, en)| word == de || word == en || (de == "Januar" && word == "Jänner"))
        .map(|i| i as u32 + 1)
}

/// Whether `target` is suspiciously short for `source`.
///
/// German and English run within a few tens of percent of each other in
/// characters. A translation under half the source's length has almost
/// always dropped something. Short sources are left alone, since "Ja." for
/// "Yes, I do." is fine.
pub fn too_short(source: &str, target: &str) -> bool {
    const MIN_SOURCE_CHARS: usize = 40;
    const MIN_RATIO: f64 = 0.5;
    let s = letters(source);
    s >= MIN_SOURCE_CHARS && (letters(target) as f64) < MIN_RATIO * s as f64
}

fn letters(text: &str) -> usize {
    text.chars().filter(|c| c.is_alphanumeric()).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(source: &str, s: Lang, target: &str, t: Lang) -> (usize, usize) {
        let d = numbers(source, s, target, t);
        (d.missing, d.added)
    }

    #[test]
    fn localised_numbers_match() {
        assert_eq!(
            diff(
                "$12,500 per year, 13.2 g/dL",
                Lang::En,
                "12.500 $ pro Jahr, 13,2 g/dL",
                Lang::De
            ),
            (0, 0)
        );
        assert_eq!(
            diff("1.250,50 EUR", Lang::De, "EUR 1,250.50", Lang::En),
            (0, 0)
        );
        assert_eq!(diff("3.0 mg", Lang::En, "3 mg", Lang::De), (0, 0));
    }

    #[test]
    fn numbers_left_in_the_source_format_still_match() {
        assert_eq!(
            diff("1.250,50 EUR", Lang::De, "1.250,50 EUR", Lang::En),
            (0, 0)
        );
        assert_eq!(diff("13.2 g/dL", Lang::En, "13.2 g/dL", Lang::De), (0, 0));
        // German 1,250 is one and a quarter; in English it's twelve hundred
        // and fifty.
        assert_eq!(diff("1,250 kg", Lang::De, "1,250 kg", Lang::En), (1, 1));
    }

    #[test]
    fn changed_numbers_show_up() {
        assert_eq!(
            diff(
                "within 30 days",
                Lang::En,
                "innerhalb von 3 Tagen",
                Lang::De
            ),
            (1, 1)
        );
        assert_eq!(diff("Seite 4", Lang::De, "page", Lang::En), (1, 0));
    }

    #[test]
    fn dates_match_across_formats() {
        assert_eq!(
            diff("am 14.03.2027", Lang::De, "on March 14, 2027", Lang::En),
            (0, 0)
        );
        assert_eq!(
            diff(
                "by 14 March 2027",
                Lang::En,
                "bis zum 14. März 2027",
                Lang::De
            ),
            (0, 0)
        );
        assert_eq!(diff("2027-03-14", Lang::En, "14.03.2027", Lang::De), (0, 0));
    }

    #[test]
    fn short_output() {
        let source = "The supplier shall deliver the goods to the warehouse in Leipzig.";
        assert!(too_short(source, "Der Lieferant liefert."));
        assert!(!too_short(
            source,
            "Der Lieferant liefert die Ware an das Lager in Leipzig."
        ));
        assert!(!too_short("Yes, I do.", "Ja."));
    }
}
