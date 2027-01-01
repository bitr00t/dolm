// There's no Deref to str. Getting at the text takes `expose()`.
use dolm_core::SecretText;

fn takes_str(_: &str) {}

fn main() {
    let text = SecretText::new("Vertraulich");
    takes_str(&text);
}
