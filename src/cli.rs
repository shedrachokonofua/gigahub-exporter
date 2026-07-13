//! CLI argument parsing — hand-rolled, no clap.

use std::env;
use std::path::PathBuf;
use std::process;

const DEFAULT_CONFIG: &str = "/etc/gigahub-exporter/config.toml";

pub enum Command {
    Run { config: PathBuf },
    Check { config: PathBuf },
    Version,
}

/// Parse command-line arguments. Returns the parsed command or exits with
/// usage to stderr and code 2 on unrecognized input.
pub fn parse() -> Command {
    let args: Vec<String> = env::args().collect();
    let program = args
        .first()
        .map(|s| s.as_str())
        .unwrap_or("gigahub-exporter");

    match args.len() {
        1 => {
            return Command::Run {
                config: PathBuf::from(DEFAULT_CONFIG),
            };
        }
        2 => {
            let arg = &args[1];
            if arg == "--version" {
                return Command::Version;
            }
            if arg == "check" {
                return Command::Check {
                    config: PathBuf::from(DEFAULT_CONFIG),
                };
            }
            // --config without value, --help, or anything else → usage
        }
        3 => {
            let sub = args[1].as_str();
            let flag = args[2].as_str();

            // --config=<path> form
            if let Some(stripped) = flag.strip_prefix("--config=") {
                let path = PathBuf::from(stripped);
                return match sub {
                    "check" => Command::Check { config: path },
                    _ => {
                        // sub is not "check" — reject unknown subcommands
                        usage(program);
                    }
                };
            }

            // --config <path> form (sub is the flag, flag is the value)
            if sub == "--config" {
                let path = PathBuf::from(flag);
                return Command::Run { config: path };
            }

            // check --config <path> would be 4 args, not 3
            // Anything else → usage
        }
        4 => {
            let sub = args[1].as_str();
            if sub == "--config" {
                // --config <path> <extra> — too many args
                usage(program);
            }
            if args[2] == "--config" {
                let path = PathBuf::from(&args[3]);
                return match sub {
                    "check" => Command::Check { config: path },
                    _ => {
                        // Unknown subcommand
                        usage(program);
                    }
                };
            }
        }
        _ => {}
    }

    usage(program);
}

fn usage(program: &str) -> ! {
    eprintln!("Usage:");
    eprintln!("  {program} [--config <path>]");
    eprintln!("  {program} check [--config <path>]");
    eprintln!("  {program} --version");
    process::exit(2);
}
