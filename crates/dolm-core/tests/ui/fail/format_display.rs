// `{}` needs Display, and SecretText has none.
use dolm_core::SecretText;

fn main() {
    let text = SecretText::new("Vertraulich");
    let _line = format!("translated: {}", text);
}
