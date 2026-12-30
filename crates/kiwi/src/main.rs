use clap::Parser;
use kiwi::cli;

fn main() {
    let args = cli::Cli::parse();
    let result = match args.command {
        Some(command) => cli::run(command, args.log),
        None => kiwi::daemon::run_daemon(args.config, args.log),
    };

    if let Err(error) = result {
        if let Some(message) = error.message {
            eprintln!("{message}");
        }
        std::process::exit(error.code);
    }
}
