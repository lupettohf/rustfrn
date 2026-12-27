mod cause;
mod cli;
mod config;
mod conn;
mod console;
mod hub;
mod intflags;
mod lists;
mod moderation;
mod networks;
mod proto;
mod saver;
mod server;
mod speech;
mod store;
mod sysman;
mod web;

fn main() {
    let args: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let code = match cli::run(&args) {
        cli::Outcome::Exit(rc) => rc,
        cli::Outcome::Start(r) => server::start(&r),
    };
    std::process::exit(code);
}
