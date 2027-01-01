// What is allowed: Debug, which shows the length and nothing else, and the
// explicit way out through `expose()`.
use dolm_core::SecretText;

fn main() {
    let text = SecretText::new("Vertraulich");
    tracing::info!(text = ?text, "translated");
    assert_eq!(format!("{text:?}"), "SecretText(11 bytes)");
    assert_eq!(text.expose(), "Vertraulich");
}
