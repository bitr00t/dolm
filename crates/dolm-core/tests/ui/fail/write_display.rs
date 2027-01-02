// Forwarding to the inner text from another type's Display doesn't work.
use std::fmt;

use dolm_core::SecretText;

struct Report {
    text: SecretText,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.text)
    }
}

fn main() {
    let _ = Report { text: SecretText::new("Vertraulich") };
}
