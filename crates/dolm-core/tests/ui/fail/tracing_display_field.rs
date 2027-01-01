// `%` records a field with Display.
use dolm_core::SecretText;

fn main() {
    let text = SecretText::new("Vertraulich");
    tracing::info!(text = %text, "translated");
}
