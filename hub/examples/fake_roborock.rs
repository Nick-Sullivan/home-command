//! The fake vacuum (`hub/tests/support/fake_roborock.rs`) on its own, to try
//! the hub and the app without the real one.
//!
//! `cargo run -q -p hub --example fake_roborock -- cleaning` prints the
//! `[[roborock]]` section for a hub.toml and runs until Ctrl+C. The argument
//! is `docked`, `cleaning`, `returning` or `emptying`.

#[path = "../tests/support/fake_roborock.rs"]
mod fake_roborock;

#[tokio::main]
async fn main() {
    let states = ["docked", "cleaning", "returning", "emptying"];
    let asked = std::env::args().nth(1).unwrap_or_default();
    let Some(doing) = states.into_iter().find(|s| *s == asked) else {
        eprintln!("say what it's doing: {}", states.join(", "));
        std::process::exit(2);
    };
    let fake = fake_roborock::start(doing).await;
    let (host, port) = fake.addr.split_once(':').expect("host:port");
    println!("[[roborock]]\nname = \"vacuum\"\nhost = \"{host}\"\nport = {port}");
    println!("key = \"{}\"", fake_roborock::KEY);
    let _ = tokio::signal::ctrl_c().await;
}
