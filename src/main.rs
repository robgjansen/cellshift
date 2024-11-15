use cli::{Commands, LogLevel};
use env_logger::{Builder, Target};
use hdf5::filters::blosc_set_nthreads;
use log::{self, LevelFilter};

pub mod cli;
mod index;
mod merge;
mod shift;
pub mod util;

fn main() -> anyhow::Result<()> {
    blosc_set_nthreads(16);

    let cli = cli::parse_cli();

    let level = match &cli.log_level {
        LogLevel::Info => LevelFilter::Info,
        LogLevel::Warn => LevelFilter::Warn,
        LogLevel::Error => LevelFilter::Error,
        LogLevel::Off => LevelFilter::Off,
    };

    Builder::new()
        .target(Target::Stderr)
        .filter_level(level)
        .init();
    log::info!("Parsed CLI args and initialized logger!");

    log::info!(
        "Blosc is available {} num threads {}",
        hdf5::filters::blosc_available(),
        hdf5::filters::blosc_get_nthreads()
    );

    let result = match cli.command {
        Commands::Shift(args) => {
            log::info!("Running shift subcommand");
            shift::run_shift(&args)
        }
        Commands::Merge(args) => {
            log::info!("Running merge subcommand");
            merge::run_merge(&args)
        }
        Commands::WriteIndex(args) => {
            log::info!("Running write-index subcommand");
            index::run_write_index(&args)
        }
    };

    if let Err(e) = result {
        log::error!("Error occurred: {}", e);
        log::error!("Caused by: {}", e.root_cause());
    }
    log::info!("Returning cleanly from main");
    Ok(())
}
