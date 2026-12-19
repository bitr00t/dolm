use std::fmt;

/// User text: the source a person typed or pasted, or the translation of it.
///
/// `SecretText` is a plain `String` with two things taken away. Its `Debug`
/// output shows the length and nothing else, and it has no `Display` at all.
/// So `{:?}` in a log line can't leak the content, and `{}` doesn't compile.
/// Getting at the text takes a call to [`SecretText::expose`], which is easy
/// to search for and easy to spot in review.
///
/// This type doesn't zero its memory yet. That's Phase 4's job, together with
/// the tests that prove the rest of the confidentiality story.
#[derive(Default, PartialEq, Eq)]
pub struct SecretText(String);

impl SecretText {
    pub fn new(text: impl Into<String>) -> Self {
        Self(text.into())
    }

    /// Borrow the text. Every call site is a place where user text leaves this
    /// wrapper, so keep them few and obvious.
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Take the text out of the wrapper.
    pub fn into_exposed(self) -> String {
        self.0
    }

    pub fn push_str(&mut self, s: &str) {
        self.0.push_str(s);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl From<String> for SecretText {
    fn from(s: String) -> Self {
        Self(s)
    }
}

impl fmt::Debug for SecretText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SecretText({} bytes)", self.0.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_shows_the_length_and_nothing_else() {
        let s = SecretText::new("Kündigung zum 31. März");
        let shown = format!("{s:?}");
        assert_eq!(shown, "SecretText(24 bytes)");
        assert!(!shown.contains("März"));

        let nested = format!("{:?}", Some(vec![s]));
        assert!(!nested.contains("Kündigung"));
    }

    #[test]
    fn expose_and_push_work_on_the_inner_text() {
        let mut s = SecretText::default();
        assert!(s.is_empty());
        s.push_str("Hallo");
        s.push_str(", Welt");
        assert_eq!(s.expose(), "Hallo, Welt");
        assert_eq!(s.len(), 11);
        assert_eq!(s.into_exposed(), "Hallo, Welt");
    }
}
