use std::fmt;

use zeroize::Zeroize;

/// User text: the source a person typed or pasted, or the translation of it.
///
/// `SecretText` is a plain `String` with three things changed. Its `Debug`
/// output shows the length and nothing else, and it has no `Display` at all.
/// So `{:?}` in a log line can't leak the content, and `{}` doesn't compile.
/// Getting at the text takes a call to [`SecretText::expose`], which is easy
/// to search for and easy to spot in review. And its memory gets overwritten
/// with zeros when it's dropped or cleared, including the old buffer each
/// time it grows.
///
/// The zeroing covers this buffer only. A copy made through [`expose`] or
/// [`into_exposed`] is an ordinary `String` and gets freed like one.
///
/// [`expose`]: SecretText::expose
/// [`into_exposed`]: SecretText::into_exposed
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

    /// Take the text out of the wrapper. What comes back is a plain `String`
    /// that won't be zeroed; the wrapper itself is left empty.
    pub fn into_exposed(mut self) -> String {
        std::mem::take(&mut self.0)
    }

    /// Append text. When the buffer is full, the text moves to a bigger one
    /// and the old one is zeroed first, instead of being handed back to the
    /// allocator with the text still in it, as `String::push_str` would.
    pub fn push_str(&mut self, s: &str) {
        let needed = self.0.len() + s.len();
        if needed > self.0.capacity() {
            let mut grown = String::with_capacity(needed.max(2 * self.0.capacity()));
            grown.push_str(&self.0);
            std::mem::swap(&mut self.0, &mut grown);
            grown.zeroize();
        }
        self.0.push_str(s);
    }

    /// Empty the text and zero the buffer. The capacity stays.
    pub fn clear(&mut self) {
        self.0.zeroize();
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Drop for SecretText {
    fn drop(&mut self) {
        self.0.zeroize();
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

    #[test]
    fn clear_empties_and_keeps_the_room() {
        let mut s = SecretText::new(String::with_capacity(64));
        s.push_str("Vertraulich");
        s.clear();
        assert!(s.is_empty());
        assert_eq!(s.expose(), "");
        assert!(s.0.capacity() >= 64);
        s.push_str("neu");
        assert_eq!(s.expose(), "neu");
    }

    #[test]
    fn growing_keeps_the_text() {
        let mut s = SecretText::default();
        for i in 0..100 {
            s.push_str(&i.to_string());
        }
        let expected: String = (0..100).map(|i| i.to_string()).collect();
        assert_eq!(s.expose(), expected);
    }
}
