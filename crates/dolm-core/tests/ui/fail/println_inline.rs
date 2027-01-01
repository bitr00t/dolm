// The inline form `{text}` is the same Display call.
use dolm_core::SecretText;

fn main() {
    let text = SecretText::new("Vertraulich");
    eprintln!("got {text}");
}
