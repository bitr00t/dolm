//! Which language a text is in, German or English.

use dolm_core::Lang;
use whatlang::Detector;

/// Texts shorter than this, in letters, get no guess. "Hallo" and "Hello"
/// are both fine German and English names for a dog.
const MIN_LETTERS: usize = 12;

/// The language of `text`, if it's clearly German or English. Only those two
/// are candidates, so an unsure guess between them comes back as `None` and
/// the UI keeps its direction.
pub fn language(text: &str) -> Option<Lang> {
    if text.chars().filter(|c| c.is_alphabetic()).count() < MIN_LETTERS {
        return None;
    }
    let detector = Detector::with_allowlist(vec![whatlang::Lang::Deu, whatlang::Lang::Eng]);
    let info = detector.detect(text)?;
    if !info.is_reliable() {
        return None;
    }
    match info.lang() {
        whatlang::Lang::Deu => Some(Lang::De),
        whatlang::Lang::Eng => Some(Lang::En),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn german_and_english_are_told_apart() {
        assert_eq!(
            language("Der Mieter kann den Vertrag mit einer Frist von drei Monaten kündigen."),
            Some(Lang::De)
        );
        assert_eq!(
            language("The tenant may terminate the lease with three months' notice."),
            Some(Lang::En)
        );
    }

    #[test]
    fn short_text_gets_no_guess() {
        assert_eq!(language("Hallo"), None);
        assert_eq!(language(""), None);
        assert_eq!(language("12.03.2027, 14:00"), None);
    }
}
