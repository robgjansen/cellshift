use std::collections::VecDeque;

use gtt23::{Circuit, Direction, RelayCommand};
use hdf5::types::FixedAscii;

use crate::util;

pub struct RttEstimator {
    pub uuid: FixedAscii<32>,
    pub rtts: Vec<RttEstimate>,
    pub rtt_min: Option<f64>,
}

// Estimates circuit RTTs based on cell metadata and timing.
impl RttEstimator {
    pub fn new(circuit: &Circuit) -> Self {
        let mut estimation = Self {
            uuid: circuit.uuid,
            rtts: Vec::new(),
            rtt_min: None,
        };

        let mut ctm = CellTimingMeasurements::new();
        ctm.process_circuit(circuit);
        let mut rtts = ctm.into_rtt_estimates();

        estimation.rtts.reserve_exact(rtts.len());

        while let Some(estimate) = rtts.pop_front() {
            let rtt_min = estimation.rtt_min.get_or_insert(estimate.rtt);
            *rtt_min = rtt_min.min(estimate.rtt);
            estimation.rtts.push(estimate);
        }

        estimation
    }

    pub fn iter(&self) -> CellRttEstimateIterator {
        CellRttEstimateIterator {
            rtts: self,
            rtt_estimate_index: 0,
            cell_index: 0,
        }
    }
}

#[derive(Clone)]
pub struct CellRttEstimateIterator<'a> {
    rtts: &'a RttEstimator,
    rtt_estimate_index: usize,
    cell_index: usize,
}

impl<'a> Iterator for CellRttEstimateIterator<'a> {
    type Item = &'a RttEstimate;

    fn next(&mut self) -> Option<Self::Item> {
        if self.rtt_estimate_index < self.rtts.rtts.len() {
            let est = &self.rtts.rtts[self.rtt_estimate_index];
            if self.cell_index <= est.cell_index {
                self.cell_index += 1;
                Some(est)
            } else {
                self.rtt_estimate_index += 1;
                self.next()
            }
        } else {
            None
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct RttEstimate {
    pub rtt: f64,
    pub cell_index: usize,
}

impl RttEstimate {
    fn new(rtt: f64, cell_index: usize) -> Self {
        Self { rtt, cell_index }
    }
}

struct PartialRttEstimate {
    begin: f64,
}

impl PartialRttEstimate {
    fn new(begin: f64) -> Self {
        Self { begin }
    }

    fn into_rtt_estimate(self, end: f64, cell_index: usize) -> RttEstimate {
        // Cell timestamps only have microsec resolution.
        let rtt = util::round_micro_res(end - self.begin);
        assert!(rtt > 0.0);
        RttEstimate::new(rtt, cell_index)
    }
}

// Initial RTT estimate is client<-exit: CONNECTED -to- client->exit:DATA
//     Relay.BEGIN  ->
//                  <- Relay.CONNECTED
//     Relay.DATA   ->
// Subsequent RTT estimates are client<-exit: 31st DATA -to- client->exit:SENDME
//                  <- Relay.DATA (every 31st of these)
//     Relay.SENDME ->
struct CellTimingMeasurements {
    first_connected: Option<PartialRttEstimate>,
    primary_rtt: Option<RttEstimate>,
    num_data_sent: usize,
    sendme_triggers: VecDeque<PartialRttEstimate>,
    updated_rtts: VecDeque<RttEstimate>,
    use_sendme_estimates: bool,
}

impl CellTimingMeasurements {
    fn new() -> Self {
        Self {
            first_connected: None,
            primary_rtt: None,
            num_data_sent: 0,
            sendme_triggers: VecDeque::new(),
            updated_rtts: VecDeque::new(),
            use_sendme_estimates: true,
        }
    }

    fn process_circuit(&mut self, circuit: &Circuit) {
        for (i, cell) in circuit.cells.iter().enumerate() {
            log::trace!("{:?}", cell);

            // Report to the measurement module when we sent a CONNECTED or DATA, and
            // when we received a DATA or SENDME. Those are used for RTT estimates.
            match cell.direction {
                Direction::SERVER_TO_CLIENT => {
                    if cell.relay_cmd == RelayCommand::CONNECTED {
                        self.sent_connected(cell.time, i);
                    } else if cell.relay_cmd == RelayCommand::DATA {
                        self.sent_data(cell.time, i);
                    }
                }
                Direction::CLIENT_TO_SERVER => {
                    if cell.relay_cmd == RelayCommand::DATA {
                        self.received_data(cell.time, i);
                    } else if cell.relay_cmd == RelayCommand::SENDME {
                        self.received_sendme(cell.time, i);
                    }
                }
                Direction::PADDING => {
                    // Do nothing
                }
            }
        }
    }

    // Initial RTT estimate is: exit->client: CONNECTED --to-- client->exit: DATA
    fn sent_connected(&mut self, cell_time: f64, _cell_index: usize) {
        if self.primary_rtt.is_none() && self.first_connected.is_none() {
            self.first_connected = Some(PartialRttEstimate::new(cell_time));
        }
    }

    // The initial RTT can be estimated with the first ->DATA after the first <-CONNECTED.
    fn received_data(&mut self, cell_time: f64, cell_index: usize) {
        if self.primary_rtt.is_none() {
            if let Some(partial) = self.first_connected.take() {
                self.primary_rtt = Some(partial.into_rtt_estimate(cell_time, cell_index));
            }
        }
    }

    // Every 31 DATA cells sent by exit will trigger a SENDME from client.
    // 31 is the default value for cc_sendme_inc.
    // https://spec.torproject.org/proposals/324-rtt-congestion-control.html
    fn sent_data(&mut self, cell_time: f64, _cell_index: usize) {
        self.num_data_sent += 1;
        if self.num_data_sent % 31 == 0 {
            self.sendme_triggers
                .push_back(PartialRttEstimate::new(cell_time));
        }
    }

    // Subsequent estimates are from ->SENDME responses to every 31st <-DATA cell.
    fn received_sendme(&mut self, cell_time: f64, cell_index: usize) {
        if let Some(partial) = self.sendme_triggers.pop_front() {
            self.updated_rtts
                .push_back(partial.into_rtt_estimate(cell_time, cell_index));
        } else {
            log::warn!(
                "We just got a SENDME before we sent 31 DATAs; thus, we \
                will not use SENDME-based RTT estimation on this circuit.",
            );
            self.use_sendme_estimates = false;
        }
    }

    fn into_rtt_estimates(mut self) -> VecDeque<RttEstimate> {
        let mut rtts = if self.use_sendme_estimates {
            self.updated_rtts
        } else {
            VecDeque::new()
        };

        if let Some(estimate) = self.primary_rtt.take() {
            rtts.push_front(estimate);
        }

        rtts
    }
}

#[cfg(test)]
mod tests {
    use crate::util::tests::CircuitBuilder;

    use super::*;

    #[test]
    fn basic_parse() {
        let rtt = 0.2;
        let circ = CircuitBuilder::build_basic(rtt);
        let est = RttEstimator::new(&circ);

        assert_eq!(est.rtts.len(), 1);
        assert_eq!(est.rtt_min, Some(rtt));

        assert_eq!(est.rtts[0].rtt, rtt);
        assert_eq!(est.rtts[0].cell_index, 2);
    }

    #[test]
    fn basic_iter() {
        let rtt = 0.2;
        let circ = CircuitBuilder::build_basic(rtt);
        let est = RttEstimator::new(&circ);

        let mut iter = est.iter();

        // The existing estimate applies to the first 3 cells
        for _ in 0..3 {
            assert_eq!(iter.next(), Some(&est.rtts[0]));
        }

        // The next cells would use later estimates
        assert_eq!(iter.next(), None);
    }

    #[test]
    fn basic_cycle() {
        let rtt = 0.2;
        let circ = CircuitBuilder::build_basic(rtt);
        let est = RttEstimator::new(&circ);

        let mut cycle = est.iter().cycle();

        // Existing estimate is repeated forever
        for _ in 0..10 {
            assert_eq!(cycle.next(), Some(&est.rtts[0]));
        }
    }

    #[test]
    fn standard_parse() {
        let rtt = 0.2;
        let circ = CircuitBuilder::build_standard(rtt);
        let est = RttEstimator::new(&circ);

        assert_eq!(est.rtts.len(), 4);
        assert_eq!(est.rtt_min, Some(rtt));

        assert_eq!(est.rtts[0].cell_index, 2);
        assert_eq!(est.rtts[1].cell_index, 36);
        assert_eq!(est.rtts[2].cell_index, 70);
        assert_eq!(est.rtts[3].cell_index, 104);

        assert_eq!(est.rtts[0].rtt, rtt);
        assert!(est.rtts[1].rtt > rtt);
        assert!(est.rtts[2].rtt > rtt);
        assert!(est.rtts[3].rtt > rtt);
    }

    #[test]
    fn standard_iter() {
        let rtt = 0.2;
        let circ = CircuitBuilder::build_standard(rtt);
        let est = RttEstimator::new(&circ);

        let mut iter = est.iter();

        for _ in 0..3 {
            assert_eq!(iter.next(), Some(&est.rtts[0]));
        }
        for _ in 0..34 {
            assert_eq!(iter.next(), Some(&est.rtts[1]));
        }
        for _ in 0..34 {
            assert_eq!(iter.next(), Some(&est.rtts[2]));
        }
        for _ in 0..34 {
            assert_eq!(iter.next(), Some(&est.rtts[3]));
        }

        // The next cells would use later estimates
        assert_eq!(iter.next(), None);
    }

    #[test]
    fn standard_cycle() {
        let rtt = 0.2;
        let circ = CircuitBuilder::build_standard(rtt);
        let est = RttEstimator::new(&circ);

        let mut cycle = est.iter().cycle();

        // Existing estimates are repeated forever
        for _ in 0..10 {
            for _ in 0..3 {
                assert_eq!(cycle.next(), Some(&est.rtts[0]));
            }
            for _ in 0..34 {
                assert_eq!(cycle.next(), Some(&est.rtts[1]));
            }
            for _ in 0..34 {
                assert_eq!(cycle.next(), Some(&est.rtts[2]));
            }
            for _ in 0..34 {
                assert_eq!(cycle.next(), Some(&est.rtts[3]));
            }
        }
    }
}
