use kestrel_wasi::{WasiSession, WIT_CONTRACT};
use std::io;

fn main() {
    let mut args = std::env::args().skip(1);
    if let Some(arg) = args.next() {
        match arg.as_str() {
            "--version" => {
                println!("kestrel-wasi {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--wit" => {
                print!("{WIT_CONTRACT}");
                return;
            }
            _ => {}
        }
    }

    let mut session = WasiSession::new();
    let stdin = io::stdin();
    let stdout = io::stdout();
    if let Err(err) = session.run_stdio_loop(stdin.lock(), stdout.lock()) {
        eprintln!("kestrel-wasi I/O error: {err}");
        std::process::exit(1);
    }
}
