use std::collections::HashSet;

use crate::cli::ShiftArgs;
use crate::util;

use gtt23::{AugmentedCircuit, Circuit, CircuitIndex, IndexArrayEntry};
use hdf5::File;
use ndarray::{s, Array1};
use rtt::RttEstimator;
use transduction::CellShiftTransducer;

mod rtt;
mod transduction;

pub fn run_shift(args: &ShiftArgs) -> anyhow::Result<()> {
    log::info!("Running the shift command now");

    // Open our database
    let in_file = hdf5::File::open(&args.input)?;

    // Get target circuit indices for the cellshift operation
    let circ_indices = select_target_circ_indices(&in_file, args.min_length, &args.weeks)?;
    let n_circs_in = circ_indices.len();
    log::info!("Selected {n_circs_in} circuits for CellShift");

    // Pre-compute circuit RTT estimates
    let pb = util::pb_new(n_circs_in, format!("Computing RTT estimates"));
    pb.tick();

    // Read in chunks for better performance and progress updates
    let mut tot_read = 0;
    let mut num_missing_rtt = 0;
    let step = 1_000;
    let in_circ_ds = in_file.dataset("circuits")?;

    let mut transducer = CellShiftTransducer::new();

    for rd_begin in (0..n_circs_in).step_by(step) {
        let rd_end = std::cmp::min(rd_begin + step, n_circs_in);

        let circ_array: Array1<Circuit> = in_circ_ds.read_slice(&circ_indices[rd_begin..rd_end])?;

        for i in 0..circ_array.len() {
            let estimator = RttEstimator::new(&circ_array[i]);
            if estimator.rtt_min.is_none() {
                num_missing_rtt += 1;
            }
            transducer.push_rtts(estimator);
        }

        let read = rd_end - rd_begin;
        tot_read += read;
        pb.inc(read as u64);
    }

    // Sanity checks
    if tot_read != n_circs_in {
        log::warn!("Only processed {tot_read}/{n_circs_in} circuits");
    }
    if num_missing_rtt > 0 {
        log::warn!(
            "Could not estimate min RTT for {num_missing_rtt}/{n_circs_in} ({} %) of circuits",
            100.0 * (num_missing_rtt as f64) / (n_circs_in as f64)
        );
    }

    // Now we want to write a cell-shifted database
    let n_circs_out = n_circs_in * (args.aug_factor as usize);
    log::info!("We will produce a new database with {n_circs_out} transduced circuits");

    // Compute the RTT distribution using the estimators we pushed above
    transducer.pre_train(args.aug_factor);

    // Make a dataset with the known size.
    let out_file = hdf5::File::create(&args.output)?;
    let out_circ_ds = out_file
        .new_dataset_builder()
        .chunk(25)
        .blosc_zstd(9, false) // level 9, no shuffle
        .empty::<AugmentedCircuit>()
        .shape(n_circs_out)
        .create("circuits")?;

    // Track progress.
    let pb = util::pb_new(n_circs_out, format!("Writing transduced circuits"));
    pb.tick();

    // Use chunks for better performance and progress updates
    let mut tot_read = 0;
    let mut tot_written = 0;
    let mut wr_begin = 0;

    for rd_begin in (0..n_circs_in).step_by(step) {
        // Read a chunk
        let rd_end = std::cmp::min(rd_begin + step, n_circs_in);
        let in_circ_array: Array1<Circuit> = in_circ_ds.read_slice(&circ_indices[rd_begin..rd_end])?;

        // Transduce each circuit in the chunk
        let mut out_circ_vec: Vec<AugmentedCircuit> = Vec::new();
        for i in 0..in_circ_array.len() {
            let circuit_rtt_index = rd_begin + i;
            let mut transduced_circs = transducer.transduce(&in_circ_array[i], circuit_rtt_index)?;
            out_circ_vec.append(&mut transduced_circs);
        }

        // Convert new circuits to array
        let out_circ_array: Array1<AugmentedCircuit> = Array1::from_vec(out_circ_vec);

        // Write the transduced circuits
        let wr_end = std::cmp::min(wr_begin + out_circ_array.len(), n_circs_out);
        out_circ_ds.write_slice(&out_circ_array, s![wr_begin..wr_end])?;

        // Update progress bar
        let wrote = wr_end - wr_begin;
        tot_written += wrote;
        wr_begin = wr_end;
        pb.inc(wrote as u64);

        let read = rd_end - rd_begin;
        tot_read += read;
    }

    log::info!("Processed {tot_read} circuits and wrote {tot_written} transduced circuits");

    // Sanity checks
    if tot_read != n_circs_in {
        log::warn!("Only processed {tot_read}/{n_circs_in} circuits");
    }
    if tot_written != n_circs_out {
        log::warn!("Only wrote {tot_written}/{n_circs_out} circuits");
    }

    out_file.close()?;
    in_file.close()?;

    Ok(())
}

fn select_target_circ_indices(
    file: &File,
    min_length: u16,
    weeks: &Vec<u8>,
) -> anyhow::Result<Vec<usize>> {
    let long_circ_indices = get_circ_indices_min_len(file, min_length)?;
    let week_circ_indices = get_circ_indices_weeks(file, weeks)?;

    let mut indices = Vec::new();
    for index in long_circ_indices.intersection(&week_circ_indices) {
        indices.push(*index as usize);
    }
    indices.sort();
    Ok(indices)
}

fn get_circ_indices_min_len(file: &File, min_length: u16) -> anyhow::Result<HashSet<CircuitIndex>> {
    let in_ds = file.dataset("/index/len")?;
    log::info!("Scanning {} entries in /index/len", in_ds.size());

    let entries: Array1<IndexArrayEntry<u16>> = in_ds.read_1d()?;

    let mut buffer = HashSet::<CircuitIndex>::new();

    for entry in entries {
        let trace_len = entry.value;
        if trace_len >= min_length {
            buffer.extend(entry.indexarr.iter());
        }
    }

    log::info!(
        "Found {} total indices of circuits with length >= {}",
        buffer.len(),
        min_length
    );
    Ok(buffer)
}

fn get_circ_indices_weeks(file: &File, weeks: &Vec<u8>) -> anyhow::Result<HashSet<CircuitIndex>> {
    let in_ds = file.dataset("/index/day")?;
    log::info!("Scanning {} entries in /index/day", in_ds.size());

    let entries: Array1<IndexArrayEntry<u8>> = in_ds.read_1d()?;

    let mut buffer = HashSet::<CircuitIndex>::new();

    for entry in entries {
        let day = entry.value;
        let week = ((day - 1) / 7) + 1;
        if weeks.contains(&week) {
            buffer.extend(entry.indexarr.iter());
        }
    }

    log::info!(
        "Found {} total indices of circuits from selected weeks {:?}",
        buffer.len(),
        weeks
    );
    Ok(buffer)
}
