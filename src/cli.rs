use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};
use clap_num::number_range;

#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Off,
}

fn in_week_range(s: &str) -> Result<u8, String> {
    number_range(s, 1, 13)
}

#[derive(Parser)]
#[command(author, version, about, long_about = None)]
/// Transduce and augment cell traces from the GTT23 dataset.
pub struct Cli {
    /// The level at which to filter log messages.
    #[arg(short, long, value_enum, default_value = "info")]
    pub log_level: LogLevel,
    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
/// Holds the supported subcommands and their args.
pub enum Commands {
    /// Runs the CellShift algorithm to produce a new database
    Shift(ShiftArgs),
    /// Merge multiple cell-shifted databases into a new database
    Merge(MergeArgs),
    /// Write an index into a cell-shifted database
    WriteIndex(WriteIndexArgs),
}

#[derive(Args)]
pub struct ShiftArgs {
    /// Input path to the GTT23 HDF5 database file
    #[arg(value_name = "DB_PATH", required = true)]
    pub input: PathBuf,
    /// Output path to write the HDF5 file containing the shifted circuits
    #[arg(value_name = "OUT_PATH", required = true)]
    pub output: PathBuf,
    /// Consider only circuits with at least this many cells
    #[arg(short, long, value_name = "NUM", default_value = "1000")]
    pub min_length: u16,
    /// Number of transduced circuits to produce for each input circuit
    #[arg(short, long, value_name = "NUM", default_value = "1")]
    pub aug_factor: u8,
    /// Consider only circuits from the specified weeks in [1..13]
    #[arg(value_name = "WEEK_NUM", value_parser=in_week_range, value_delimiter = ',', required = true)]
    pub weeks: Vec<u8>,
}

#[derive(Args)]
pub struct MergeArgs {
    /// Output path to write the merged CellShift HDF5 database file
    #[arg(value_name = "OUT_PATH", required = true)]
    pub output: PathBuf,
    /// Paths to one or more CellShift HDF5 database files
    #[arg(value_name = "DB_PATH", value_parser, num_args = 1.., value_delimiter = ' ')]
    pub databases: Vec<PathBuf>,
}

#[derive(Args)]
pub struct WriteIndexArgs {
    /// Input path to a CellShift HDF5 database file into which we will write the index
    #[arg(value_name = "DB_PATH", required = true)]
    pub input: PathBuf,
}

pub fn parse_cli() -> Cli {
    Cli::parse()
}
