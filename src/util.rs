use std::io::{BufRead, BufReader};
use std::path::PathBuf;

use indicatif::{ProgressBar, ProgressStyle};
use zstd::stream::read::Decoder;

use crate::cli::{FilterArgs, TimeUnit};

pub fn open_input_stream(path: &PathBuf) -> anyhow::Result<Box<dyn BufRead>> {
    // Open the file in read-only mode with buffer.
    let file = std::fs::File::open(path)?;

    // Check if we have a zstd-compressed file.
    let use_zstd = if let Some(ext) = path.extension() {
        ext == "zst"
    } else {
        false
    };

    // Run an inline zstd::Decoder if the file is compressed.
    let data_stream: Box<dyn BufRead> = if use_zstd {
        Box::new(BufReader::new(Decoder::new(file)?))
    } else {
        Box::new(BufReader::new(file))
    };

    Ok(data_stream)
}

pub fn days_from_weeks(weeks: &[u8]) -> Vec<u8> {
    // GTT23 uses 1-indexing and represents days with a u8. So we match week 0
    // with day 0, but otherwise each day can be mapped to a single week.
    let mut days = vec![];
    for day in 0..=u8::MAX {
        let week = if day == 0 { 0 } else { ((day - 1) / 7) + 1 };
        if weeks.contains(&week) {
            days.push(day);
        }
    }
    days
}

pub fn get_days_filter(filter: &FilterArgs) -> Option<Vec<u8>> {
    // Handle the timeframe filter conversion if needed.
    match filter.time_unit {
        TimeUnit::Day => filter.time_vals.clone(),
        TimeUnit::Week => filter.time_vals.as_ref().map(|x| days_from_weeks(&x[..])),
    }
}

fn pb_style() -> ProgressStyle {
    ProgressStyle::with_template(
        "{msg}: {wide_bar:.green} {pos}/{len} ({percent}%) [{elapsed_precise} (eta {eta_precise})]",
    )
    .unwrap_or(ProgressStyle::default_bar())
}

pub fn pb_new(count: usize, message: String) -> ProgressBar {
    ProgressBar::new(count as u64)
        .with_message(message)
        .with_style(pb_style())
}

pub fn round_micro_res(time: f64) -> f64 {
    (time * 1_000_000.0).round() / 1_000_000.0
}

#[cfg(test)]
pub mod tests {
    use gtt23::{Cell, CellCommand, Circuit, Direction, RelayCommand};

    use crate::util;

    use super::*;

    pub struct CircuitBuilder {
        circ: Circuit,
        cur_time: f64,
    }

    impl CircuitBuilder {
        pub fn new() -> Self {
            Self {
                circ: Circuit::empty(),
                cur_time: 0.000001,
            }
        }

        pub fn add_cell(&mut self, direction: Direction, relay_cmd: RelayCommand) {
            self.circ.cells[self.circ.len as usize] = Cell {
                time: self.cur_time,
                direction,
                cell_cmd: CellCommand::RELAY,
                relay_cmd,
            };
            self.circ.len += 1;
        }

        pub fn add_time(&mut self, duration: f64) {
            self.cur_time += duration;
            self.cur_time = util::round_micro_res(self.cur_time);
        }

        pub fn build_basic(rtt: f64) -> Circuit {
            let mut builder = CircuitBuilder::new();
            builder.add_time(rtt);
            builder.add_cell(Direction::CLIENT_TO_SERVER, RelayCommand::BEGIN);
            builder.add_time(0.01);
            builder.add_cell(Direction::SERVER_TO_CLIENT, RelayCommand::CONNECTED);
            builder.add_time(rtt);
            builder.add_cell(Direction::CLIENT_TO_SERVER, RelayCommand::DATA);
            builder.into()
        }

        pub fn build_standard(rtt: f64) -> Circuit {
            let latency = 0.01;
            let congestion_small = 0.25;
            let congestion_large = 0.5;
            let mut builder = CircuitBuilder::from(Self::build_basic(rtt));

            for _ in 0..3 {
                builder.add_time(latency);
                for _ in 0..10 {
                    builder.add_cell(Direction::SERVER_TO_CLIENT, RelayCommand::DATA);
                }
                builder.add_time(rtt + congestion_small);
                builder.add_cell(Direction::CLIENT_TO_SERVER, RelayCommand::DATA);
                for _ in 0..10 {
                    builder.add_time(latency);
                    builder.add_cell(Direction::SERVER_TO_CLIENT, RelayCommand::DATA);
                }
                builder.add_time(latency);
                builder.add_cell(Direction::CLIENT_TO_SERVER, RelayCommand::DATA);
                for _ in 0..11 {
                    builder.add_time(latency);
                    builder.add_cell(Direction::SERVER_TO_CLIENT, RelayCommand::DATA);
                }
                builder.add_time(rtt + congestion_large);
                builder.add_cell(Direction::CLIENT_TO_SERVER, RelayCommand::SENDME);
            }

            builder.into()
        }

        pub fn build_standard_with_trailing_cells(rtt: f64) -> Circuit {
            let latency = 0.01;
            let mut builder = CircuitBuilder::from(Self::build_basic(rtt));
            builder.add_time(latency);
            for _ in 0..10 {
                builder.add_cell(Direction::SERVER_TO_CLIENT, RelayCommand::DATA);
            }
            builder.into()
        }
    }

    impl From<Circuit> for CircuitBuilder {
        fn from(circ: Circuit) -> Self {
            Self {
                circ,
                cur_time: circ.cells[(circ.len as usize).saturating_sub(1)].time,
            }
        }
    }

    impl From<CircuitBuilder> for Circuit {
        fn from(builder: CircuitBuilder) -> Self {
            builder.circ
        }
    }

    #[test]
    fn week_to_day_conversion() {
        assert_eq!(days_from_weeks(&vec![0]), vec![0]);
        assert_eq!(days_from_weeks(&vec![1]), vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(days_from_weeks(&vec![1, 1]), vec![1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(days_from_weeks(&vec![0, 1]), vec![0, 1, 2, 3, 4, 5, 6, 7]);
        assert_eq!(days_from_weeks(&vec![2]), vec![8, 9, 10, 11, 12, 13, 14]);
        assert_eq!(
            days_from_weeks(&vec![1, 2]),
            vec![1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]
        );
        assert_eq!(
            days_from_weeks(&vec![36]),
            vec![246, 247, 248, 249, 250, 251, 252]
        );
        assert_eq!(days_from_weeks(&vec![37]), vec![253, 254, 255]);
    }
}
