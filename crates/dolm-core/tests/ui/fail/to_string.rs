// `to_string` comes from Display, so it isn't there either.
use dolm_core::SecretText;

fn main() {
    let text = SecretText::new("Vertraulich");
    let _copy: String = text.to_string();
}
