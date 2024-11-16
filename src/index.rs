use std::collections::HashMap;
use std::path::PathBuf;

use hdf5::{
    types::{FixedAscii, VarLenArray},
    File, H5Type,
};
use ndarray::{self, Array1, ArrayView};

use gtt23::{AugmentedCircuit, CircuitIndex, IndexArrayEntry, IndexEntry};

use crate::{cli::IndexArgs, util};

pub fn run_index(args: &IndexArgs) -> anyhow::Result<()> {
    log::info!("Writing database index");

    let mut ci_uuid = HashMap::<FixedAscii<32>, Vec<CircuitIndex>>::new();
    let mut ci_uuid_gtt23 = HashMap::<FixedAscii<32>, Vec<CircuitIndex>>::new();
    let mut ci_aug_index = HashMap::<u16, Vec<CircuitIndex>>::new();
    let mut ci_len = HashMap::<u16, Vec<CircuitIndex>>::new();

    // Read the entire dataset to compute the index.
    {
        let file = File::open(&args.input)?;
        let dataset = file.dataset("/circuits")?;
        let size = dataset.size();
        //let step = dataset.chunk().map_or(1_000, |v| *v.first().unwrap_or(&1_000));
        let step = 1_000; // multiple of chunk size

        let pb = util::pb_new(size, format!("Computing index"));

        // Read from dataset in batches for better performance.
        for begin in (0..size).step_by(step) {
            let end = std::cmp::min(begin + step, size);

            let circuits: Array1<AugmentedCircuit> = dataset.read_slice(ndarray::s![begin..end])?;

            for (i, circuit) in circuits.iter().enumerate() {
                let index = (begin + i) as CircuitIndex;

                ci_uuid.entry(circuit.uuid).or_default().push(index);
                ci_uuid_gtt23
                    .entry(circuit.uuid_gtt23)
                    .or_default()
                    .push(index);
                ci_aug_index
                    .entry(circuit.aug_index)
                    .or_default()
                    .push(index);
                ci_len.entry(circuit.len).or_default().push(index);
            }

            pb.inc((end - begin) as u64);
        }

        pb.finish();
        file.close()?;
    }

    // Write each index into the hdf5 database.

    let mut index = create_index_entries(ci_uuid, "uuid")?;
    index.sort_by_key(|v| v.value.to_string());
    write_index(&args.input, "/index/uuid", &Array1::from_vec(index))?;

    let mut index = create_index_arr_entries(ci_uuid_gtt23, "uuid_gtt23")?;
    index.sort_by_key(|v| v.value.to_string());
    write_index(&args.input, "/index/uuid_gtt23", &Array1::from_vec(index))?;

    let mut index = create_index_arr_entries(ci_aug_index, "aug_index")?;
    index.sort_by_key(|v| v.value);
    write_index(&args.input, "/index/aug_index", &Array1::from_vec(index))?;

    let mut index = create_index_arr_entries(ci_len, "len")?;
    index.sort_by_key(|v| v.value);
    write_index(&args.input, "/index/len", &Array1::from_vec(index))?;

    Ok(())
}

fn create_index_entries<T>(
    index_map: HashMap<T, Vec<CircuitIndex>>,
    name: &str,
) -> anyhow::Result<Vec<IndexEntry<T>>>
where
    T: H5Type,
{
    Ok(create_index_arr_entries(index_map, name)?
        .into_iter()
        .map(|ent| IndexEntry {
            value: ent.value,
            index: *ent.indexarr.first().unwrap(),
        })
        .collect())
}

fn create_index_arr_entries<T>(
    index_map: HashMap<T, Vec<CircuitIndex>>,
    name: &str,
) -> anyhow::Result<Vec<IndexArrayEntry<T>>>
where
    T: H5Type,
{
    let mut index = Vec::new();
    let pb = util::pb_new(index_map.len(), format!("Preparing {name} index"));

    for (value, mut indices) in index_map.into_iter() {
        indices.sort();
        let indexarr = VarLenArray::from_slice(&indices);
        index.push(IndexArrayEntry { value, indexarr });
        pb.inc(1);
    }

    pb.finish();
    Ok(index)
}

fn write_index<'d, A, T, D>(path: &PathBuf, name: &str, data: A) -> anyhow::Result<()>
where
    A: Into<ArrayView<'d, T, D>>,
    T: H5Type,
    D: ndarray::Dimension,
{
    let file = File::open_rw(path)?;

    if let Ok(_) = file.dataset(name) {
        // Note this unlinks but does not reclaim its storage space.
        file.unlink(name)?;
    }

    file.new_dataset_builder().with_data(data).create(name)?;

    file.close()?;
    Ok(())
}
