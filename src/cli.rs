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
///
/// Accepted forms (exactly):
/// - `gigahub-exporter [--config <path>]`
/// - `gigahub-exporter check [--config <path>]`
/// - `gigahub-exporter --version`
pub fn parse() -> Command {
    let args: Vec<String> = env::args().collect();
    let program = args
        .first()
        .map(|s| s.as_str())
        .unwrap_or("gigahub-exporter");

    match args.len() {
        1 => Command::Run {
            config: PathBuf::from(DEFAULT_CONFIG),
        },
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
            // --config without value, --config=..., --help, or anything else → usage
            usage(program);
        }
        3 => {
            let a1 = args[1].as_str();
            let a2 = args[2].as_str();

            // --config <path>  (Run)
            if a1 == "--config" {
                return Command::Run {
                    config: PathBuf::from(a2),
                };
            }

            usage(program);
        }
        4 => {
            let a1 = args[1].as_str();
            let a2 = args[2].as_str();

            // check --config <path>
            if a1 == "check" && a2 == "--config" {
                return Command::Check {
                    config: PathBuf::from(&args[3]),
                };
            }

            usage(program);
        }
        _ => usage(program),
    }
}

fn usage(program: &str) -> ! {
    eprintln!("Usage:");
    eprintln!("  {program} [--config <path>]");
    eprintln!("  {program} check [--config <path>]");
    eprintln!("  {program} --version");
    process::exit(2);
}

#[cfg(test)]
mod tests {
    // CLI parsing is exercised by integration tests since it reads env::args().
}
