//! Inspector-only history. Keep at most two references, never command lines or CWD.
use crate::model::{ProcessInfo, SnapshotState};
use crate::services::process_identity;
use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

#[derive(Default)]
pub struct Comparison {
    previous: Option<Baseline>,
    pinned: Option<Baseline>,
    pub summary: Option<Summary>,
}

struct Baseline {
    time: SystemTime,
    samples: HashMap<u32, Sample>,
}

pub struct Sample {
    pub pid: u32,
    pub name: String,
    pub ram_bytes: u64,
    pub vram_bytes: Option<u64>,
    start_time: Option<SystemTime>,
    path: Option<String>,
}

pub struct Summary {
    pub time: SystemTime,
    pub started: usize,
    pub changed: usize,
    // Look up historical data only in the baseline, never in the live PID index.
    pub exited: Vec<u32>,
}

impl Baseline {
    fn capture(time: SystemTime, processes: &[ProcessInfo]) -> Self {
        let samples = processes
            .iter()
            .map(|p| {
                (
                    p.pid,
                    Sample {
                        pid: p.pid,
                        name: p.name.clone(),
                        ram_bytes: p.ram_bytes,
                        vram_bytes: p.vram_bytes(),
                        start_time: p.start_time,
                        path: p.exe_path.clone(),
                    },
                )
            })
            .collect();
        Self { time, samples }
    }

    fn compare(&self, current: &mut [ProcessInfo]) -> Summary {
        let mut matched = HashSet::with_capacity(current.len());
        let mut summary = Summary {
            time: self.time,
            started: 0,
            changed: 0,
            exited: Vec::new(),
        };
        for p in current {
            let Some(old) = self.samples.get(&p.pid).filter(|old| {
                process_identity::matches_snapshot(
                    p,
                    old.pid,
                    &old.name,
                    old.start_time,
                    old.path.as_deref(),
                )
            }) else {
                reset(p, SnapshotState::New);
                summary.started += 1;
                continue;
            };
            matched.insert(p.pid);
            p.ram_delta_bytes = Some(signed_byte_delta(p.ram_bytes, old.ram_bytes));
            p.vram_delta_bytes = p
                .vram_bytes()
                .zip(old.vram_bytes)
                .map(|(now, before)| signed_byte_delta(now, before));
            p.snapshot_state =
                if p.ram_delta_bytes != Some(0) || p.vram_delta_bytes.is_some_and(|v| v != 0) {
                    summary.changed += 1;
                    SnapshotState::Changed
                } else {
                    SnapshotState::Unchanged
                };
        }
        summary.exited = self
            .samples
            .keys()
            .filter(|pid| !matched.contains(*pid))
            .copied()
            .collect();
        summary
            .exited
            .sort_unstable_by_key(|pid| (std::cmp::Reverse(self.samples[pid].ram_bytes), *pid));
        summary
    }
}

impl Comparison {
    pub fn is_pinned(&self) -> bool {
        self.pinned.is_some()
    }

    fn baseline(&self) -> Option<&Baseline> {
        self.pinned.as_ref().or(self.previous.as_ref())
    }

    pub fn exited(&self, pid: u32) -> Option<&Sample> {
        self.baseline()?.samples.get(&pid)
    }

    pub fn advance(
        &mut self,
        time: Option<SystemTime>,
        previous: &[ProcessInfo],
        current: &mut [ProcessInfo],
    ) {
        self.previous = time.map(|time| Baseline::capture(time, previous));
        self.refresh(current);
    }

    pub fn toggle_pin(&mut self, time: SystemTime, current: &mut [ProcessInfo]) {
        self.pinned = if self.is_pinned() {
            None
        } else {
            Some(Baseline::capture(time, current))
        };
        self.refresh(current);
    }

    fn refresh(&mut self, current: &mut [ProcessInfo]) {
        self.summary = self.baseline().map(|baseline| baseline.compare(current));
        if self.summary.is_none() {
            for p in current {
                reset(p, SnapshotState::Unavailable);
            }
        }
    }
}

fn reset(process: &mut ProcessInfo, state: SnapshotState) {
    process.snapshot_state = state;
    process.ram_delta_bytes = None;
    process.vram_delta_bytes = None;
}

fn signed_byte_delta(current: u64, previous: u64) -> i64 {
    if current >= previous {
        current.saturating_sub(previous).min(i64::MAX as u64) as i64
    } else {
        -(previous.saturating_sub(current).min(i64::MAX as u64) as i64)
    }
}
