// SecretText doesn't implement Serialize, so it can't end up in a JSON
// report or a log record by accident.
use dolm_core::SecretText;

fn main() {
    let text = SecretText::new("Vertraulich");
    let _json = serde_json::to_string(&text);
}
