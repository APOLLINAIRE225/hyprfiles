//! Command line entry point for the HyprFiles desktop application.

use anyhow::{Context, Result, bail};
use hyprfiles_ui::{Location, run};

const HELP: &str = "\
HyprFiles — a native GTK4 file manager

USAGE:
    hyprfiles [OPTIONS] [LOCATION]

ARGS:
    <LOCATION>    Folder path or URI to open (defaults to the home folder)

OPTIONS:
    -h, --help       Show this help text
    -V, --version    Show the version

ENVIRONMENT:
    HYPRFILES_LOG    Tracing filter (default: info), e.g. HYPRFILES_LOG=debug
";

fn init_tracing() {
    let filter = std::env::var("HYPRFILES_LOG").unwrap_or_else(|_| "info".to_string());
    let env_filter = tracing_subscriber::EnvFilter::try_new(&filter)
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_writer(std::io::stderr)
        .try_init();
}

fn parse_location(args: &[String]) -> Result<Option<Location>> {
    let mut location = None;
    for arg in args {
        match arg.as_str() {
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("hyprfiles {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            other if other.starts_with('-') && other != "-" => {
                bail!("unknown option '{other}' (try --help)");
            }
            other => {
                if location.is_some() {
                    bail!("only one location can be opened per window (try --help)");
                }
                let parsed = Location::parse(other)
                    .with_context(|| format!("invalid location '{other}'"))?;
                location = Some(parsed);
            }
        }
    }
    Ok(Some(location.unwrap_or_else(Location::home)))
}

fn main() {
    init_tracing();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match parse_location(&args) {
        Ok(Some(location)) => run(location),
        Ok(None) => {}
        Err(err) => {
            eprintln!("hyprfiles: {err:#}");
            std::process::exit(2);
        }
    }
}
