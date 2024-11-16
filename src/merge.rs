use gtt23::AugmentedCircuit;
use ndarray::{s, Array1};

use crate::{cli::MergeArgs, util};

pub fn run_merge(args: &MergeArgs) -> anyhow::Result<()> {
    log::info!("Merging databases");

    let (in_files, n_tot_circs) = {
        let mut in_files: Vec<hdf5::File> = Vec::new();
        let mut n_tot_circs = 0;

        for db_path in &args.databases {
            let f = hdf5::File::open(db_path)?;
            n_tot_circs += f.dataset("circuits")?.size();
            in_files.push(f);
        }

        (in_files, n_tot_circs)
    };

    log::info!(
        "Merging {n_tot_circs} circuits across {} files",
        in_files.len()
    );

    // Make a dataset with the known size.
    let out_file = hdf5::File::create(&args.output)?;
    let out_ds = out_file
        .new_dataset_builder()
        .chunk(25)
        .blosc_zstd(9, false) // level 9, no shuffle
        .empty::<AugmentedCircuit>()
        .shape(n_tot_circs)
        .create("circuits")?;

    // Track progress.
    let pb = util::pb_new(n_tot_circs, format!("Copying circuits"));
    pb.tick();

    // Read/Write in chunks for better performance and progress updates
    let mut tot_written = 0;
    let mut tot_read = 0;
    let mut wr_begin = 0;
    let step = 1_000;

    for in_file in in_files {
        log::info!("Starting to merge circuits from {}", in_file.filename());

        let in_ds = in_file.dataset("circuits")?;
        let n_circs_in = in_ds.size();
        let mut this_read = 0;

        for rd_begin in (0..n_circs_in).step_by(step) {
            let rd_end = std::cmp::min(rd_begin + step, n_circs_in);
            let arr: Array1<AugmentedCircuit> = in_ds.read_slice(s![rd_begin..rd_end])?;
            let read = rd_end - rd_begin;

            let wr_end = std::cmp::min(wr_begin + read, n_tot_circs);
            out_ds.write_slice(&arr, s![wr_begin..wr_end])?;
            let wrote = wr_end - wr_begin;

            this_read += read;
            tot_read += read;
            wr_begin += wrote;
            tot_written += wrote;
            pb.inc(wrote as u64);
        }

        log::info!(
            "Finished merging {this_read} circuits from {}",
            in_file.filename()
        );

        // Sanity check
        if this_read != n_circs_in {
            log::warn!("Only read {this_read}/{n_circs_in} circuits");
        }

        in_file.close()?;
    }

    log::info!("Read {tot_read} circuits and wrote {tot_written} circuits");

    // Sanity check
    if tot_read != n_tot_circs {
        log::warn!("Only processed {tot_read}/{n_tot_circs} circuits");
    }
    if tot_written != n_tot_circs {
        log::warn!("Only wrote {tot_written}/{n_tot_circs} circuits");
    }

    out_file.close()?;

    Ok(())
}
