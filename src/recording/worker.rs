use super::{
    report::{write_report, Journal, Report},
    *,
};
use crate::{
    collectors::process_collector::{query_process_cwd, ProcessCollector},
    settings::Settings,
};
use anyhow::Context;
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct Progress {
    pub samples: u64,
    pub elapsed_ms: u64,
    pub collection_ms: u64,
    pub log_bytes: u64,
    pub totals: Totals,
    pub last_events: Vec<Event>,
    pub points: Vec<Point>,
    pub vram_status: String,
}

fn recent_points(points: &mut VecDeque<Point>) -> Vec<Point> {
    let points = points.make_contiguous();
    points[points.len().saturating_sub(120)..].to_vec()
}

enum WorkerEvent {
    Progress(Progress),
    Finished(Result<String, String>),
}

#[derive(Default)]
struct Control {
    stop: AtomicBool,
    progress_pending: AtomicBool,
}

struct Worker {
    control: Arc<Control>,
    sender: mpsc::SyncSender<WorkerEvent>,
    repaint: Option<egui::Context>,
}

impl Worker {
    fn progress(&self, build: impl FnOnce() -> Progress) {
        if self.repaint.is_none() || self.control.progress_pending.swap(true, Ordering::Relaxed) {
            return;
        }
        self.send(WorkerEvent::Progress(build()));
    }

    fn send(&self, event: WorkerEvent) {
        if self.sender.send(event).is_ok() {
            if let Some(ctx) = &self.repaint {
                ctx.request_repaint();
            }
        }
    }
}

pub struct Run {
    pub directory: PathBuf,
    pub progress: Option<Progress>,
    pub stopping: bool,
    pub outcome: Option<Result<String, String>>,
    receiver: mpsc::Receiver<WorkerEvent>,
    control: Arc<Control>,
    handle: Option<JoinHandle<()>>,
}

impl Run {
    pub fn start(
        root: &Path,
        config: Config,
        settings: Settings,
        repaint: Option<egui::Context>,
    ) -> anyhow::Result<Self> {
        config.validate()?;
        let header = Header::new(config);
        let journal = Journal::create(root, &header)?;
        Self::spawn(journal.directory.clone(), repaint, move |worker| {
            record(journal, header, settings, worker)
        })
    }

    fn spawn(
        directory: PathBuf,
        repaint: Option<egui::Context>,
        job: impl FnOnce(&Worker) -> anyhow::Result<String> + Send + 'static,
    ) -> anyhow::Result<Self> {
        // At most one pending preview. Always reserve the other slot for completion,
        // even if a minimized window hasn't polled since recording started.
        let (sender, receiver) = mpsc::sync_channel(2);
        let control = Arc::new(Control::default());
        let progress = repaint.as_ref().map(|_| Progress::default());
        let worker = Worker {
            control: control.clone(),
            sender,
            repaint,
        };
        let handle = thread::Builder::new()
            .name("runscope-recorder".into())
            .spawn(move || {
                // A panic must also wake the UI. Never resume the failed recording.
                let result =
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&worker)))
                        .map_err(|_| {
                            "recorder worker panicked; recover samples.jsonl with --report"
                                .to_owned()
                        })
                        .and_then(|result| result.map_err(|e| format!("{e:#}")));
                worker.send(WorkerEvent::Finished(result));
            })
            .context("cannot start recorder worker")?;
        Ok(Self {
            directory,
            progress,
            stopping: false,
            outcome: None,
            receiver,
            control,
            handle: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        self.stopping = true;
        self.control.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = &self.handle {
            handle.thread().unpark();
        }
    }

    pub fn poll(&mut self) {
        while let Ok(event) = self.receiver.try_recv() {
            match event {
                WorkerEvent::Progress(progress) => {
                    self.progress = Some(progress);
                    self.control
                        .progress_pending
                        .store(false, Ordering::Relaxed);
                }
                WorkerEvent::Finished(result) => {
                    self.outcome = Some(result);
                    // The worker may still be inside the repaint callback. Never join it here.
                    self.handle = None;
                }
            }
        }
    }

    pub fn active(&self) -> bool {
        self.handle.is_some()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

fn record(
    mut journal: Journal,
    header: Header,
    settings: Settings,
    worker: &Worker,
) -> anyhow::Result<String> {
    let stop = &worker.control.stop;
    let mut collector = ProcessCollector::default();
    let mut tracker = Tracker::new(header.config.clone());
    let mut summary = Summary::default();
    let mut last_observation = Vec::new();
    let started = Instant::now();
    let interval = Duration::from_secs(header.config.interval_seconds);
    let duration = header.config.duration_seconds.map(Duration::from_secs);
    let result = (|| -> anyhow::Result<String> {
        loop {
            if stop.load(Ordering::Relaxed) {
                return Ok("stopped by user".into());
            }
            if duration.is_some_and(|d| started.elapsed() >= d) {
                return Ok("duration reached".into());
            }
            let collecting = Instant::now();
            let snapshot = collector.collect(&settings, true, false)?;
            let collection_ms = collecting.elapsed().as_millis().min(u64::MAX as u128) as u64;
            let mut frame = tracker.sample(
                snapshot,
                started.elapsed().as_millis().min(u64::MAX as u128) as u64,
                collection_ms,
                query_process_cwd,
            );
            if header.config.include_sensitive {
                // Include the scoped CWD reads in the overrun metric.
                frame.collection_ms = collecting.elapsed().as_millis().min(u64::MAX as u128) as u64;
            }
            let record = Record::Frame(Box::new(frame));
            if !journal.append(&record)? {
                return Ok("log size limit reached; final sample was not written".into());
            }
            let Record::Frame(frame) = record else {
                unreachable!()
            };
            let frame = *frame;
            summary.push(&frame, header.config.interval_seconds * 1000);
            last_observation = frame.processes;
            worker.progress(|| Progress {
                samples: summary.sample_count,
                elapsed_ms: frame.elapsed_ms,
                collection_ms: frame.collection_ms,
                log_bytes: journal.bytes,
                totals: frame.totals,
                last_events: summary.events.iter().rev().take(8).cloned().collect(),
                points: recent_points(&mut summary.points),
                vram_status: frame.vram_status,
            });
            // No catch-up burst. Stop wakes this wait; overruns get a minimum quiet period.
            let remaining = interval
                .saturating_sub(collecting.elapsed())
                .max(Duration::from_millis(100));
            let remaining = duration.map_or(remaining, |d| {
                remaining.min(d.saturating_sub(started.elapsed()))
            });
            let wake_at = Instant::now() + remaining;
            while !stop.load(Ordering::Relaxed) && Instant::now() < wake_at {
                thread::park_timeout(wake_at.saturating_duration_since(Instant::now()));
            }
        }
    })();
    let reason = match &result {
        Ok(reason) => reason.clone(),
        Err(error) => format!("recording error: {error:#}"),
    };
    // Reserve no in-memory backlog. If the journal is full, derived reports still explain the stop.
    let end_result = if result.is_ok() {
        journal.append(&Record::End {
            reason: reason.clone(),
        })
    } else {
        // An I/O error may have left a partial final line. Leave it recoverable.
        Ok(false)
    };
    let sync_result = journal.sync();
    let report = Report {
        header,
        completion: reason.clone(),
        log_bytes: journal.bytes,
        summary,
        last_observation,
    };
    let export_result = write_report(&journal.directory, &report);
    end_result.context("could not finish journal; try --report on its complete prefix")?;
    sync_result?;
    export_result.context("journal preserved, but report export failed; try --report")?;
    result.map(|_| reason)
}

pub fn default_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("RunScope")
        .join("recordings")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const TIMEOUT: Duration = Duration::from_secs(5);

    fn pause_on_repaint() -> (egui::Context, mpsc::Receiver<()>, mpsc::Sender<()>) {
        let ctx = egui::Context::default();
        let (woke, wake) = mpsc::sync_channel(1);
        let (resume, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        ctx.set_request_repaint_callback(move |_| {
            woke.send(()).unwrap();
            wait.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
        });
        (ctx, wake, resume)
    }

    #[test]
    fn progress_is_queued_before_repaint_and_leaves_room_for_completion() {
        let (ctx, wake, resume) = pause_on_repaint();
        let mut run = Run::spawn(PathBuf::new(), Some(ctx), |worker| {
            worker.progress(|| Progress {
                samples: 1,
                ..Default::default()
            });
            worker.progress(|| Progress {
                samples: 2,
                ..Default::default()
            });
            worker.progress(|| panic!("a second pending preview was built"));
            Ok("done".into())
        })
        .unwrap();
        wake.recv_timeout(TIMEOUT).unwrap();
        run.poll();
        assert_eq!(run.progress.as_ref().unwrap().samples, 1);
        assert!(run.active());
        resume.send(()).unwrap();
        // egui coalesces requests until the next pass. Both outstanding events
        // must fit without any additional UI polling.
        let deadline = Instant::now() + TIMEOUT;
        while !run.handle.as_ref().unwrap().is_finished() {
            assert!(Instant::now() < deadline);
            thread::sleep(Duration::from_millis(1));
        }
        run.poll();
        assert_eq!(run.progress.as_ref().unwrap().samples, 2);
        assert_eq!(run.outcome, Some(Ok("done".into())));
        assert!(!run.active());
    }

    #[test]
    fn finish_wakes_ui_with_error_before_thread_returns() {
        let (ctx, wake, resume) = pause_on_repaint();
        let mut run = Run::spawn(PathBuf::new(), Some(ctx), |_| bail!("export failed")).unwrap();
        wake.recv_timeout(TIMEOUT).unwrap();
        assert!(!run.handle.as_ref().unwrap().is_finished());
        run.poll();
        assert!(!run.active());
        assert_eq!(run.outcome, Some(Err("export failed".into())));
        resume.send(()).unwrap();
    }

    #[test]
    fn headless_worker_skips_progress_and_reports_panics() {
        let run = Run::spawn(PathBuf::new(), None, |worker| {
            worker.progress(|| panic!("headless preview was built"));
            Ok("duration reached".into())
        })
        .unwrap();
        assert!(run.progress.is_none());
        assert!(matches!(
            run.receiver.recv_timeout(TIMEOUT).unwrap(),
            WorkerEvent::Finished(Ok(reason)) if reason == "duration reached"
        ));
        let run = Run::spawn(PathBuf::new(), None, |_| panic!("simulated failure")).unwrap();
        assert!(matches!(
            run.receiver.recv_timeout(TIMEOUT).unwrap(),
            WorkerEvent::Finished(Err(reason)) if reason.contains("--report")
        ));
    }

    #[test]
    fn preview_copies_the_chronological_tail_of_a_wrapped_queue() {
        let mut points = VecDeque::with_capacity(128);
        assert!(recent_points(&mut points).is_empty());
        for elapsed_ms in 0..180 {
            if points.len() == 128 {
                points.pop_front();
            }
            points.push_back(Point {
                elapsed_ms,
                collection_ms: 0,
                totals: Totals::default(),
                system_memory: None,
            });
        }
        assert!(!points.as_slices().1.is_empty());
        let tail = recent_points(&mut points);
        assert!(tail.iter().map(|p| p.elapsed_ms).eq(60..180));
        assert!(points.iter().map(|p| p.elapsed_ms).eq(52..180));
    }
}
