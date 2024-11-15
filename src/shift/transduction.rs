use anyhow::{bail, Context};
use rand::{seq::SliceRandom, thread_rng};
use uuid::Uuid;

use gtt23::{AugmentedCircuit, Cell, Circuit, Direction};

use crate::util;

use super::rtt::RttEstimator;

pub struct CellShiftTransducer {
    rtts: Vec<RttEstimator>,
    rtt_min_targets: Vec<f64>,
}

impl CellShiftTransducer {
    pub fn new() -> Self {
        Self {
            rtts: Vec::new(),
            rtt_min_targets: Vec::new(),
        }
    }

    pub fn push_rtts(&mut self, rtts: RttEstimator) {
        self.rtts.push(rtts);
    }

    pub fn pre_train(&mut self, aug_factor: u8) {
        if aug_factor <= 1 {
            return;
        }
        let num_targets = (aug_factor - 1) as usize;

        let mut rtt_min_dist: Vec<f64> = Vec::new();

        for i in 0..self.rtts.len() {
            if let Some(rtt_min) = self.rtts[i].rtt_min {
                rtt_min_dist.push(rtt_min);
            }
        }

        rtt_min_dist.sort_by(|a, b| a.total_cmp(b));

        self.rtt_min_targets.clear();
        let step = rtt_min_dist.len() / (num_targets + 1);

        for i in 0..num_targets {
            let j = step * (i + 1);
            self.rtt_min_targets.push(rtt_min_dist[j]);
        }

        assert!(self.rtt_min_targets.len() == num_targets);
    }

    // Call pre_train() before calling this.
    pub fn transduce(
        &mut self,
        circuit: &Circuit,
        circuit_rtt_index: usize,
    ) -> anyhow::Result<Vec<AugmentedCircuit>> {
        let circuit_rtts = &self.rtts[circuit_rtt_index];
        if circuit_rtts.uuid != circuit.uuid {
            bail!("Circuit uuids do not match, index {circuit_rtt_index} must be wrong for circuit {}", circuit.uuid);
        }

        // Always transduce by first shifting the source trace on itself
        let mut transduced: Vec<AugmentedCircuit> = Vec::new();
        transduced.push(self.shifted(
            circuit,
            0,
            circuit_rtts.rtt_min,
            circuit_rtts,
            circuit_rtts,
        )?);

        // Then augment by considering the trained target min RTTs (latency) + random RTT variation (congestion)
        let mut rng = thread_rng();
        for rtt_min_target in self.rtt_min_targets.iter() {
            let aug_index = u16::try_from(transduced.len()).context("aug index too large")?;
            let dst_rtt_min = Some(*rtt_min_target);

            // Choose a random circuit that has a min-RTT and some RTT variation.
            let dst_cong = loop {
                let rand_rtts = self
                    .rtts
                    .choose(&mut rng)
                    .context("Cannot choose random circuit")?;
                if rand_rtts.rtt_min.is_some() && rand_rtts.rtts.len() > 1 {
                    break rand_rtts;
                }
            };

            let aug_circuit =
                self.shifted(circuit, aug_index, dst_rtt_min, dst_cong, circuit_rtts)?;
            transduced.push(aug_circuit);
        }

        Ok(transduced)
    }

    fn shifted(
        &self,
        circuit: &Circuit,
        aug_index: u16,
        target_rtt_min: Option<f64>,
        dst: &RttEstimator,
        src: &RttEstimator,
    ) -> anyhow::Result<AugmentedCircuit> {
        let aug_uuid = gtt23::fixedascii_from_str::<32>(&Uuid::new_v4().simple().to_string()[..])?;

        let mut aug_circ = AugmentedCircuit {
            uuid: aug_uuid,
            uuid_gtt23: circuit.uuid,
            aug_index,
            len: circuit.len,
            cells: [Cell::empty(); 5000],
        };

        // Defensive: we need RTT info to shift, so just give up and copy if we don't have it.
        if target_rtt_min.is_none() || dst.rtt_min.is_none() || src.rtt_min.is_none() {
            aug_circ.cells = circuit.cells;
            return Ok(aug_circ);
        }

        let target_rtt_min = target_rtt_min.context("RTTs missing")?;
        let dst_rtt_min = dst.rtt_min.context("RTTs missing")?;
        let mut dst_cycle = dst.iter().cycle();
        let mut src_iter = src.iter();

        // Cells must always remain in order with the previous cell in the same direction
        let mut prev_send_time = 0.0;
        let mut prev_recv_time = 0.0;

        let circ_len = circuit.len as usize;
        for i in 0..circ_len {
            // Copy over the original cell metadata before adjusting the timing
            aug_circ.cells[i] = circuit.cells[i];

            // Get the appropriate RttEstimate objects corresponding to this cell.
            let src_est = src_iter
                .next()
                .unwrap_or(src.rtts.last().context("RTTs missing")?);
            let dst_est = dst_cycle.next().context("Cycler returned None")?;

            // The destination estimates give us a congestion variation transcript
            let cong = dst_est.rtt - dst_rtt_min;
            assert!(cong >= 0.0);

            // The full RTT is the target min latency plus the congestion
            let target_rtt = target_rtt_min + cong;

            match aug_circ.cells[i].direction {
                Direction::SERVER_TO_CLIENT => {
                    // The entry will see it after the exit recorded it.
                    // Transduce from the exit to entry according to the target (augmented) RTT.
                    aug_circ.cells[i].time = new_cell_time(
                        aug_circ.cells[i].time + exit_to_entry_latency(target_rtt),
                        prev_send_time,
                    );
                    prev_send_time = aug_circ.cells[i].time;
                }
                Direction::CLIENT_TO_SERVER => {
                    // The entry already saw it before the exit recorded it.
                    // First transduce from exit to client to erase the measured source RTT.
                    // Then transduce from client to entry according to the target (augmented) RTT.
                    aug_circ.cells[i].time = new_cell_time(
                        aug_circ.cells[i].time - exit_to_client_latency(src_est.rtt)
                            + client_to_entry_latency(target_rtt),
                        prev_recv_time,
                    );
                    prev_recv_time = aug_circ.cells[i].time;
                }
                Direction::PADDING => {
                    bail!("Padding should not be present at head of cells array");
                }
            }

            // Sanity check
            let diff = aug_circ.cells[i].time - circuit.cells[i].time;
            if aug_circ.cells[i].time < 0.000001 {
                bail!(
                    "Augmented cell time is < 1 micro ({})",
                    aug_circ.cells[i].time
                )
            } else if diff.abs() > 86_400.0 {
                bail!("Augmented cell time is > 1 day different from original (orig: {}, aug: {}, diff: {})",
                     circuit.cells[i].time, aug_circ.cells[i].time, diff)
            }
        }

        // Finally, sort the cells to realign the two opposite direction cell streams
        aug_circ.cells[0..circ_len].sort();

        Ok(aug_circ)
    }
}

// rtt is from exit->middle->entry->client->entry->middle->exit
// ie, rtt is over 6 network links
// we want just 2, i.e. exit->middle->entry
fn exit_to_entry_latency(rtt: f64) -> f64 {
    rtt / 6.0 * 2.0
}

// rtt is from exit->middle->entry->client->entry->middle->exit
// exit to client is half of that
fn exit_to_client_latency(rtt: f64) -> f64 {
    rtt / 2.0
}

// rtt is from exit->middle->entry->client->entry->middle->exit
// client to entry is just 1 of those 6 links
fn client_to_entry_latency(rtt: f64) -> f64 {
    rtt / 6.0
}

fn new_cell_time(time: f64, prev_time: f64) -> f64 {
    // Micros is the max resolution of the source timestamps
    let new_time = util::round_micro_res(time);
    // The time must be positive and remain in order with the previous cell in the same direction
    new_time.max(0.000001).max(prev_time)
}

#[cfg(test)]
mod tests {
    use gtt23::RelayCommand;

    use crate::util::tests::CircuitBuilder;

    use super::*;

    #[test]
    fn shift_basic() {
        let rtt = 0.6;
        let circ = CircuitBuilder::build_basic(rtt);

        assert_eq!(circ.cells[0].direction, Direction::CLIENT_TO_SERVER);
        assert_eq!(circ.cells[0].time, 0.600001);

        assert_eq!(circ.cells[1].direction, Direction::SERVER_TO_CLIENT);
        assert_eq!(circ.cells[1].time, 0.610001);

        assert_eq!(circ.cells[2].direction, Direction::CLIENT_TO_SERVER);
        assert_eq!(circ.cells[2].time, 1.210001);

        let est = RttEstimator::new(&circ);
        assert_eq!(est.rtt_min, Some(rtt));

        let transducer = CellShiftTransducer::new();
        let aug_circ = transducer.shifted(&circ, 0, Some(rtt), &est, &est).unwrap();

        assert_eq!(aug_circ.cells[0].direction, Direction::CLIENT_TO_SERVER);
        assert_eq!(aug_circ.cells[0].time, 0.400001);

        assert_eq!(aug_circ.cells[1].direction, Direction::SERVER_TO_CLIENT);
        assert_eq!(aug_circ.cells[1].time, 0.810001);

        assert_eq!(aug_circ.cells[2].direction, Direction::CLIENT_TO_SERVER);
        assert_eq!(aug_circ.cells[2].time, 1.010001);
    }

    #[test]
    fn shift_basic_extended() {
        let rtt = 0.6;
        let circ = CircuitBuilder::build_basic(rtt);

        let mut builder = CircuitBuilder::from(circ);
        builder.add_time(rtt + 0.000001);
        builder.add_cell(Direction::SERVER_TO_CLIENT, RelayCommand::DATA);
        builder.add_time(0.000001);
        builder.add_cell(Direction::CLIENT_TO_SERVER, RelayCommand::DATA);
        let circ = Circuit::from(builder);

        assert_eq!(circ.cells[3].direction, Direction::SERVER_TO_CLIENT);
        assert_eq!(circ.cells[4].direction, Direction::CLIENT_TO_SERVER);
        assert!(circ.cells[3].time < circ.cells[4].time);

        let est = RttEstimator::new(&circ);
        let transducer = CellShiftTransducer::new();
        let aug_circ = transducer.shifted(&circ, 0, Some(0.6), &est, &est).unwrap();

        assert_eq!(aug_circ.cells[3].direction, Direction::CLIENT_TO_SERVER);
        assert_eq!(aug_circ.cells[4].direction, Direction::SERVER_TO_CLIENT);

        let mut prev = 0.0;
        for i in 0..aug_circ.len {
            let next = aug_circ.cells[i as usize].time;
            assert!(prev <= next);
            assert!(next > 0.0);
            prev = next;
        }
    }
}
