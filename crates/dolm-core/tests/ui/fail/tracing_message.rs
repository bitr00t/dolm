// A tracing message formats its arguments like format! does.
use dolm_core::SecretText;

fn main() {
    let text = SecretText::new("Vertraulich");
    tracing::warn!("could not translate {}", text);
}
