use crate::collectors::{gpu_nvidia_smi, gpu_nvml, gpu_windows_perf, local_listeners};
use crate::model::{
    GpuProcessInfo, ProcessInfo, ProcessSnapshot, ProcessTelemetry, SnapshotState, SystemMemory,
};
use crate::services::{process_identity, scope_detector};
use crate::settings::Settings;
use anyhow::{bail, Context};
use std::collections::HashMap;
use std::sync::{mpsc, Mutex, OnceLock};
use std::thread;
use std::time::UNIX_EPOCH;
use std::time::{Duration, Instant};
use sysinfo::{ProcessRefreshKind, System, UpdateKind};

/// Retains sysinfo's process and CPU baselines between samples. UI rendering never polls it.
#[derive(Default)]
pub struct ProcessCollector {
    system: System,
    previous_identities: HashMap<u32, PreviousProcess>,
}

#[derive(Default)]
struct PreviousProcess {
    start_time: Option<std::time::SystemTime>,
    // sysinfo can retain metadata if a refresh fails before reading the target's PEB.
    override_system: Option<Box<System>>,
    stale_sysinfo: bool,
}

pub fn collect_processes(settings: &Settings) -> anyhow::Result<ProcessSnapshot> {
    static COLLECTOR: OnceLock<Mutex<ProcessCollector>> = OnceLock::new();
    COLLECTOR
        .get_or_init(|| Mutex::new(ProcessCollector::default()))
        .lock()
        .map_err(|_| anyhow::anyhow!("process collector lock poisoned"))?
        .collect(settings, false, false)
}

impl ProcessCollector {
    pub fn collect(
        &mut self,
        settings: &Settings,
        telemetry: bool,
        include_cwd: bool,
    ) -> anyhow::Result<ProcessSnapshot> {
        let total_started = Instant::now();
        let aux_started = std::time::SystemTime::now();
        // Collect process metadata while the two independent collectors are running.
        let (mut processes, process_elapsed, vram, listeners) = thread::scope(|scope| {
            let vram_worker = scope.spawn(|| {
                let started = Instant::now();
                (collect_vram(), started.elapsed())
            });
            let listener_worker = scope.spawn(|| {
                let started = Instant::now();
                (collect_listeners(), started.elapsed())
            });
            let started = Instant::now();
            let processes = collect_process_infos(
                &mut self.system,
                telemetry,
                include_cwd,
                &mut self.previous_identities,
                None,
            );
            let elapsed = started.elapsed();
            let vram = vram_worker.join().unwrap_or_else(|_| {
                (
                    (
                        HashMap::new(),
                        "VRAM unavailable: collector worker panicked".to_string(),
                    ),
                    Duration::ZERO,
                )
            });
            let listeners = listener_worker.join().unwrap_or_else(|_| {
                (
                    (
                        HashMap::new(),
                        "Local listeners unavailable: collector worker panicked".to_string(),
                    ),
                    Duration::ZERO,
                )
            });
            (processes, elapsed, vram, listeners)
        });
        let ((mut vram_by_pid, vram_status), vram_elapsed) = vram;
        let ((mut listeners_by_pid, listener_status), listener_elapsed) = listeners;
        attach_auxiliary_data(
            &mut processes,
            aux_started,
            &mut vram_by_pid,
            &mut listeners_by_pid,
        );
        scope_detector::assign_scopes(&mut processes, settings);
        let system_memory = if telemetry {
            self.system.refresh_memory();
            Some(SystemMemory {
                total_bytes: self.system.total_memory(),
                available_bytes: self.system.available_memory(),
                swap_used_bytes: self.system.used_swap(),
            })
        } else {
            None
        };
        Ok(ProcessSnapshot {
            system_memory,
            processes,
            vram_status,
            listener_status,
            timing_status: format!(
                "Load: {} (VRAM {}, listeners {}, processes {})",
                duration_text(total_started.elapsed()),
                duration_text(vram_elapsed),
                duration_text(listener_elapsed),
                duration_text(process_elapsed)
            ),
        })
    }
}

fn duration_text(duration: Duration) -> String {
    if duration.as_secs() > 0 {
        format!("{:.2}s", duration.as_secs_f64())
    } else {
        format!("{}ms", duration.as_millis())
    }
}

pub fn collect_processes_for_action(settings: &Settings) -> anyhow::Result<Vec<ProcessInfo>> {
    action_processes(settings, None)
}

pub fn collect_single_process_for_action(
    pid: u32,
    settings: &Settings,
) -> anyhow::Result<ProcessInfo> {
    let before = process_identity::process_start_time(pid)?;
    let process = action_processes(settings, Some(pid))?
        .pop()
        .context("process no longer available")?;
    if process.start_time != Some(before) {
        bail!("PID {pid} changed during action check");
    }
    Ok(process)
}

fn attach_auxiliary_data(
    processes: &mut [ProcessInfo],
    aux_started: std::time::SystemTime,
    vram_by_pid: &mut HashMap<u32, gpu_nvml::VramUsage>,
    listeners_by_pid: &mut HashMap<u32, Vec<crate::model::ListeningEndpoint>>,
) {
    for process in processes {
        // Skip processes created after auxiliary collection began so PID reuse cannot inherit stale GPU/Web state.
        if !process
            .start_time
            .is_none_or(|started| started <= aux_started)
        {
            continue;
        }
        process.gpu = vram_by_pid
            .remove(&process.pid)
            .map(|usage| GpuProcessInfo {
                device_indices: usage.device_indices,
                device_names: usage.device_names,
                vram_bytes: Some(usage.bytes),
                process_type: usage.process_type,
            });
        process.local_endpoints = listeners_by_pid.remove(&process.pid).unwrap_or_default();
    }
}

fn action_processes(settings: &Settings, pid: Option<u32>) -> anyhow::Result<Vec<ProcessInfo>> {
    let aux_started = std::time::SystemTime::now();
    let mut listeners = local_listeners::collect_local_listeners()
        .context("failed to collect local listeners for action confirmation")?;
    let mut processes =
        collect_process_infos(&mut System::new(), false, false, &mut HashMap::new(), pid);
    attach_auxiliary_data(
        &mut processes,
        aux_started,
        &mut HashMap::new(),
        &mut listeners,
    );
    scope_detector::assign_scopes(&mut processes, settings);
    Ok(processes)
}

pub fn query_process_cwd(
    pid: u32,
    expected_start_time: Option<std::time::SystemTime>,
) -> Option<String> {
    let expected = expected_start_time?;
    if process_identity::process_start_time(pid).ok()? != expected {
        return None;
    }
    let mut system = System::new();
    let target = sysinfo::Pid::from_u32(pid);
    system.refresh_process_specifics(
        target,
        ProcessRefreshKind::new().with_cwd(UpdateKind::Always),
    );
    let cwd = system
        .process(target)?
        .cwd()?
        .to_string_lossy()
        .into_owned();
    (process_identity::process_start_time(pid).ok()? == expected).then_some(cwd)
}

fn collect_process_infos(
    system: &mut System,
    telemetry: bool,
    include_cwd: bool,
    previous_identities: &mut HashMap<u32, PreviousProcess>,
    target: Option<u32>,
) -> Vec<ProcessInfo> {
    let mut refresh = ProcessRefreshKind::new()
        .with_memory()
        .with_cmd(UpdateKind::OnlyIfNotSet)
        .with_exe(UpdateKind::OnlyIfNotSet);
    if include_cwd {
        refresh = refresh.with_cwd(UpdateKind::Always);
    }
    if telemetry {
        refresh = refresh.with_cpu().with_disk_usage();
    }
    let collection_started = std::time::SystemTime::now();
    if let Some(pid) = target {
        system.refresh_process_specifics(sysinfo::Pid::from_u32(pid), refresh);
    } else {
        system.refresh_processes_specifics(refresh);
    }

    let mut processes = Vec::with_capacity(system.processes().len());

    previous_identities.retain(|pid, _| system.process(sysinfo::Pid::from_u32(*pid)).is_some());
    for (pid, process) in system.processes() {
        let pid_u32 = pid.as_u32();
        let start_time = process_identity::process_start_time(pid_u32).ok();
        if let Some(row) = collect_process_row(
            previous_identities.entry(pid_u32),
            process,
            start_time,
            collection_started,
            refresh,
            telemetry,
            include_cwd,
        ) {
            processes.push(row);
        }
    }

    if target.is_some() {
        for process in &mut processes {
            process.parent_pid = None;
        }
        return processes;
    }
    retain_verified_parent_relations(&mut processes);

    let mut children_by_parent: HashMap<u32, Vec<u32>> = HashMap::new();
    for process in &processes {
        if let Some(parent_pid) = process.parent_pid {
            children_by_parent
                .entry(parent_pid)
                .or_default()
                .push(process.pid);
        }
    }

    let index_by_pid = processes
        .iter()
        .enumerate()
        .map(|(index, process)| (process.pid, index))
        .collect::<HashMap<_, _>>();
    for index in 0..processes.len() {
        let parent_name = processes[index]
            .parent_pid
            .and_then(|pid| index_by_pid.get(&pid))
            .map(|parent_index| processes[*parent_index].name.clone());
        let mut children = children_by_parent
            .remove(&processes[index].pid)
            .unwrap_or_default();
        children.sort_unstable();
        processes[index].parent_name = parent_name;
        processes[index].children = children;
    }

    processes
}

fn collect_process_row(
    entry: std::collections::hash_map::Entry<'_, u32, PreviousProcess>,
    enumerated: &sysinfo::Process,
    start_time: Option<std::time::SystemTime>,
    collection_started: std::time::SystemTime,
    refresh: ProcessRefreshKind,
    telemetry: bool,
    include_cwd: bool,
) -> Option<ProcessInfo> {
    use std::collections::hash_map::Entry;
    let pid_u32 = *entry.key();
    let pid = sysinfo::Pid::from_u32(pid_u32);
    let (previous, same_identity) = match entry {
        Entry::Occupied(entry) => {
            let previous = entry.into_mut();
            match (previous.start_time, start_time) {
                (Some(prev), Some(curr)) if prev == curr => (previous, true),
                (_, Some(curr)) => {
                    previous.start_time = Some(curr);
                    previous.override_system = Some(Box::default());
                    previous.stale_sysinfo = false;
                    (previous, false)
                }
                (None, None) => {
                    if previous.stale_sysinfo {
                        return None;
                    }
                    (previous, false)
                }
                (Some(_), None) => {
                    // Hide entries whose prior owner could be retained by sysinfo once start_time stops resolving.
                    previous.start_time = None;
                    previous.override_system = None;
                    previous.stale_sysinfo = true;
                    return None;
                }
            }
        }
        Entry::Vacant(entry) => {
            let born_during_collection = start_time.is_some_and(|t| t >= collection_started);
            let stale = born_during_collection
                || (enumerated.start_time() > 0
                    && start_time
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .is_some_and(|t| t.as_secs().abs_diff(enumerated.start_time()) > 1));
            (
                entry.insert(PreviousProcess {
                    start_time,
                    override_system: stale.then(Box::default),
                    stale_sysinfo: false,
                }),
                false,
            )
        }
    };
    let process = if let Some(system) = &mut previous.override_system {
        if telemetry && system.cpus().is_empty() {
            system.refresh_cpu_usage();
        }
        if !system.refresh_process_specifics(pid, refresh)
            || process_identity::process_start_time(pid_u32).ok() != start_time
        {
            return None;
        }
        system.process(pid)?
    } else {
        enumerated
    };
    let command_line = non_empty(process.cmd().join(" "));
    let exe_path = process
        .exe()
        .map(|path| path.to_string_lossy().into_owned());
    let parent_pid = process.parent().map(|parent| parent.as_u32());
    let name = process.name().to_string();
    let cwd = include_cwd
        .then(|| process.cwd())
        .flatten()
        .map(|path| path.to_string_lossy().to_string());
    Some(ProcessInfo {
        pid: pid_u32,
        parent_pid,
        parent_name: None,
        name,
        exe_path,
        command_line,
        cwd,
        start_time,
        telemetry: telemetry.then(|| {
            let io = process.disk_usage();
            let cpu = process.cpu_usage();
            ProcessTelemetry {
                cpu_percent: (same_identity && cpu.is_finite() && cpu >= 0.0).then_some(cpu),
                read_bytes_total: io.total_read_bytes,
                write_bytes_total: io.total_written_bytes,
            }
        }),
        ram_bytes: process.memory(),
        virtual_memory_bytes: process.virtual_memory(),
        ram_delta_bytes: None,
        vram_delta_bytes: None,
        snapshot_state: SnapshotState::Unavailable,
        gpu: None,
        local_endpoints: Vec::new(),
        children: Vec::new(),
        scope: Default::default(),
        protected: false,
        protection_reason: None,
        python_related: false,
        codex_related: false,
        cwd_queried: include_cwd,
    })
}

fn collect_listeners() -> (HashMap<u32, Vec<crate::model::ListeningEndpoint>>, String) {
    match local_listeners::collect_local_listeners() {
        Ok(map) => {
            let count = map.values().map(Vec::len).sum::<usize>();
            (map, format!("Local listeners: {count}"))
        }
        Err(error) => (
            HashMap::new(),
            format!("Local listeners unavailable: {error}"),
        ),
    }
}

fn collect_vram() -> (HashMap<u32, gpu_nvml::VramUsage>, String) {
    let nvml_result = match collect_nvml_with_timeout(Duration::from_millis(1000)) {
        Ok(map) if !map.is_empty() => return (map, "VRAM: NVML".to_string()),
        result => result,
    };

    let windows_perf_result = match gpu_windows_perf::collect_vram_by_pid_windows_perf() {
        Ok(map) if !map.is_empty() => {
            let status = match &nvml_result {
                Ok(_) => "VRAM: Windows GPU Process Memory (NVML returned no per-process memory)"
                    .to_string(),
                Err(error) => {
                    format!("VRAM: Windows GPU Process Memory (NVML unavailable: {error})")
                }
            };
            return (map, status);
        }
        result => result,
    };

    let nvml_error = match nvml_result {
        Ok(_) => {
            let status = match windows_perf_result {
                Ok(_) => "VRAM: no per-process memory reported by NVML or Windows GPU Process Memory".into(),
                Err(error)=>format!("VRAM: NVML returned no per-process memory; Windows GPU Process Memory: {error}"),
            };
            return (HashMap::new(), status);
        }
        Err(error) => error,
    };
    let smi_result = match gpu_nvidia_smi::collect_vram_by_pid() {
        Ok(map) if !map.is_empty() => {
            return (
                map,
                format!("VRAM: nvidia-smi (NVML unavailable: {nvml_error})"),
            )
        }
        result => result,
    };
    let windows_status = match windows_perf_result {
        Ok(_) => "Windows GPU Process Memory returned no rows".to_string(),
        Err(error) => format!("Windows GPU Process Memory: {error}"),
    };
    let smi_status = match smi_result {
        Ok(_) => "nvidia-smi returned no per-process memory".to_string(),
        Err(error) => format!("nvidia-smi: {error}"),
    };

    (
        HashMap::new(),
        format!("VRAM unavailable: NVML: {nvml_error}; {windows_status}; {smi_status}"),
    )
}

pub fn collect_nvml_with_timeout(
    timeout: Duration,
) -> anyhow::Result<HashMap<u32, gpu_nvml::VramUsage>> {
    type NvmlResult = anyhow::Result<HashMap<u32, gpu_nvml::VramUsage>>;
    type NvmlRequest = mpsc::Sender<NvmlResult>;
    static NVML_WORKER: OnceLock<Result<mpsc::SyncSender<NvmlRequest>, String>> = OnceLock::new();

    let worker = NVML_WORKER.get_or_init(|| {
        let (request_sender, request_receiver) = mpsc::sync_channel::<NvmlRequest>(1);
        thread::Builder::new()
            .name("runscope-nvml".to_string())
            .spawn(move || {
                let mut session = None;
                while let Ok(response_sender) = request_receiver.recv() {
                    let result = (|| {
                        if session.is_none() {
                            session = Some(gpu_nvml::NvmlSession::open()?);
                        }
                        session.as_ref().unwrap().collect()
                    })();
                    if result.is_err() {
                        session = None;
                    }
                    let _ = response_sender.send(result);
                }
            })
            .map(|_| request_sender)
            .map_err(|error| error.to_string())
    });
    let worker = worker
        .as_ref()
        .map_err(|error| anyhow::anyhow!("failed to start NVML worker: {error}"))?;
    let (sender, receiver) = mpsc::channel();
    match worker.try_send(sender) {
        Ok(()) => {}
        Err(mpsc::TrySendError::Full(_)) => {
            bail!("NVML worker is still busy from an earlier request");
        }
        Err(mpsc::TrySendError::Disconnected(_)) => {
            bail!("NVML worker disconnected");
        }
    }

    match receiver.recv_timeout(timeout) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            bail!("NVML timed out after {}ms", timeout.as_millis());
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            bail!("NVML worker disconnected");
        }
    }
}

fn non_empty(value: String) -> Option<String> {
    if value.trim().is_empty() {
        None
    } else {
        Some(value)
    }
}

fn verified_parent_relation(
    parent_start_time: Option<std::time::SystemTime>,
    child_start_time: Option<std::time::SystemTime>,
) -> bool {
    matches!(
        (parent_start_time, child_start_time),
        (Some(parent), Some(child)) if parent <= child
    )
}

fn retain_verified_parent_relations(processes: &mut [ProcessInfo]) {
    let start_times_by_pid = processes
        .iter()
        .map(|process| (process.pid, process.start_time))
        .collect::<HashMap<_, _>>();
    for process in processes {
        let Some(parent_pid) = process.parent_pid else {
            continue;
        };
        let parent_start_time = start_times_by_pid.get(&parent_pid).copied().flatten();
        if parent_pid == process.pid
            || !verified_parent_relation(parent_start_time, process.start_time)
        {
            process.parent_pid = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn replacement_row_uses_only_the_new_owners_process() {
        let mut child = std::process::Command::new("cmd.exe")
            .args(["/d", "/q"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        let start = process_identity::process_start_time(pid).unwrap();
        let refresh = ProcessRefreshKind::everything();
        let mut old = System::new();
        let old_pid = sysinfo::Pid::from_u32(std::process::id());
        assert!(old.refresh_process_specifics(old_pid, refresh));
        let stale = old.process(old_pid).unwrap();
        let mut previous = HashMap::new();
        previous.insert(
            pid,
            PreviousProcess {
                start_time: Some(UNIX_EPOCH),
                override_system: None,
                stale_sysinfo: false,
            },
        );
        let row = collect_process_row(
            previous.entry(pid),
            stale,
            Some(start),
            UNIX_EPOCH,
            refresh,
            true,
            true,
        )
        .unwrap();
        let fresh = previous[&pid]
            .override_system
            .as_ref()
            .unwrap()
            .process(sysinfo::Pid::from_u32(pid))
            .unwrap();
        assert_ne!(row.name, stale.name());
        assert_eq!(row.name, fresh.name());
        assert_eq!(row.command_line, non_empty(fresh.cmd().join(" ")));
        assert_eq!(
            row.exe_path.as_deref(),
            fresh.exe().and_then(|path| path.to_str())
        );
        assert_eq!(
            row.cwd.as_deref(),
            fresh.cwd().and_then(|path| path.to_str())
        );
        assert_eq!(row.parent_pid, fresh.parent().map(|p| p.as_u32()));
        assert_eq!(row.ram_bytes, fresh.memory());
        assert_eq!(row.virtual_memory_bytes, fresh.virtual_memory());
        let telemetry = row.telemetry.unwrap();
        assert_eq!(telemetry.cpu_percent, None);
        assert_eq!(
            telemetry.read_bytes_total,
            fresh.disk_usage().total_read_bytes
        );
        assert_eq!(
            telemetry.write_bytes_total,
            fresh.disk_usage().total_written_bytes
        );
        let system_before = std::ptr::from_ref(previous[&pid].override_system.as_deref().unwrap());
        let next = collect_process_row(
            previous.entry(pid),
            stale,
            Some(start),
            UNIX_EPOCH,
            refresh,
            true,
            true,
        )
        .unwrap();
        assert_eq!(next.name, row.name);
        assert!(next.telemetry.unwrap().cpu_percent.is_some());
        assert_eq!(
            system_before,
            std::ptr::from_ref(previous[&pid].override_system.as_deref().unwrap())
        );
        drop(child.stdin.take());
        child.wait().unwrap();
        assert!(collect_process_row(
            previous.entry(pid),
            stale,
            Some(start),
            UNIX_EPOCH,
            refresh,
            true,
            true,
        )
        .is_none());
    }

    #[cfg(windows)]
    #[test]
    fn cwd_query_observes_a_child_changing_directory() {
        use std::io::{BufRead, BufReader, Write};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut child = std::process::Command::new("cmd.exe")
            .args([
                "/d",
                "/q",
                "/c",
                "set /p go= & cd src & echo ready & set /p done=",
            ])
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let start = process_identity::process_start_time(pid).unwrap();
        let cwd = || {
            std::path::PathBuf::from(query_process_cwd(pid, Some(start)).unwrap())
                .canonicalize()
                .unwrap()
        };
        assert_eq!(cwd(), root.canonicalize().unwrap());
        child.stdin.as_mut().unwrap().write_all(b"go\r\n").unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line.trim(), "ready");
        assert_eq!(cwd(), root.join("src").canonicalize().unwrap());
        drop(child.stdin.take());
        child.wait().unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn first_observation_with_conflicting_start_time_requires_fresh_identity() {
        let pid = std::process::id();
        let refresh = ProcessRefreshKind::new();
        let mut system = System::new();
        let key = sysinfo::Pid::from_u32(pid);
        assert!(system.refresh_process_specifics(key, refresh));
        let mut previous = HashMap::new();
        assert!(collect_process_row(
            previous.entry(pid),
            system.process(key).unwrap(),
            Some(UNIX_EPOCH),
            std::time::SystemTime::now(),
            refresh,
            false,
            false
        )
        .is_none());
        assert!(previous[&pid].override_system.is_some());
    }

    #[cfg(windows)]
    #[test]
    fn first_observation_created_during_collection_uses_override_system() {
        let mut old_child = std::process::Command::new("cmd.exe")
            .args(["/d", "/q", "/k", "rem old-owner"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut new_child = std::process::Command::new("cmd.exe")
            .args(["/d", "/q", "/k", "rem new-owner"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let old_pid = sysinfo::Pid::from_u32(old_child.id());
        let new_pid = new_child.id();
        let new_start = process_identity::process_start_time(new_pid).unwrap();
        let refresh = ProcessRefreshKind::new()
            .with_memory()
            .with_cmd(UpdateKind::OnlyIfNotSet)
            .with_exe(UpdateKind::OnlyIfNotSet);
        let mut old_system = System::new();
        assert!(old_system.refresh_process_specifics(old_pid, refresh));
        let stale = old_system.process(old_pid).unwrap();
        let mut previous = HashMap::new();

        let row = collect_process_row(
            previous.entry(new_pid),
            stale,
            Some(new_start),
            new_start,
            refresh,
            false,
            false,
        )
        .expect("process born during collection should re-query via override_system");

        assert!(previous[&new_pid].override_system.is_some());
        assert!(row
            .command_line
            .as_deref()
            .is_some_and(|cmd| cmd.contains("new-owner")));
        assert!(!row
            .command_line
            .as_deref()
            .is_some_and(|cmd| cmd.contains("old-owner")));

        drop(old_child.stdin.take());
        drop(new_child.stdin.take());
        let _ = old_child.wait();
        let _ = new_child.wait();
    }

    #[test]
    fn auxiliary_data_is_not_attached_to_process_started_after_aux_collection() {
        let aux_started = UNIX_EPOCH + Duration::from_secs(100);
        let mut processes = vec![
            ProcessInfo {
                pid: 10,
                start_time: Some(aux_started),
                ..Default::default()
            },
            ProcessInfo {
                pid: 20,
                start_time: Some(aux_started + Duration::from_secs(1)),
                ..Default::default()
            },
            ProcessInfo {
                pid: 30,
                start_time: None,
                ..Default::default()
            },
        ];
        let mut vram_by_pid = HashMap::from([
            (
                10,
                gpu_nvml::VramUsage {
                    bytes: 128,
                    device_indices: vec![0],
                    device_names: vec!["GPU".into()],
                    process_type: crate::model::GpuProcessType::Compute,
                },
            ),
            (
                20,
                gpu_nvml::VramUsage {
                    bytes: 256,
                    device_indices: vec![0],
                    device_names: vec!["GPU".into()],
                    process_type: crate::model::GpuProcessType::Compute,
                },
            ),
            (
                30,
                gpu_nvml::VramUsage {
                    bytes: 512,
                    device_indices: vec![0],
                    device_names: vec!["GPU".into()],
                    process_type: crate::model::GpuProcessType::Compute,
                },
            ),
        ]);
        let mut listeners_by_pid = HashMap::from([
            (
                10,
                vec![crate::model::ListeningEndpoint::new(
                    "127.0.0.1".into(),
                    8000,
                    false,
                )],
            ),
            (
                20,
                vec![crate::model::ListeningEndpoint::new(
                    "127.0.0.1".into(),
                    8001,
                    false,
                )],
            ),
            (
                30,
                vec![crate::model::ListeningEndpoint::new(
                    "127.0.0.1".into(),
                    8002,
                    false,
                )],
            ),
        ]);

        attach_auxiliary_data(
            &mut processes,
            aux_started,
            &mut vram_by_pid,
            &mut listeners_by_pid,
        );

        assert_eq!(processes[0].vram_bytes(), Some(128));
        assert_eq!(processes[0].local_endpoints.len(), 1);
        assert_eq!(processes[1].vram_bytes(), None);
        assert!(processes[1].local_endpoints.is_empty());
        assert_eq!(processes[2].vram_bytes(), Some(512));
        assert_eq!(processes[2].local_endpoints.len(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn uninspectable_process_survives_second_refresh_without_override_system() {
        let pid = std::process::id();
        let refresh = ProcessRefreshKind::new().with_memory().with_cpu();
        let mut system = System::new();
        let key = sysinfo::Pid::from_u32(pid);
        assert!(system.refresh_process_specifics(key, refresh));
        let enumerated = system.process(key).unwrap();
        let mut previous = HashMap::new();
        let collection_started = std::time::SystemTime::now();

        let first = collect_process_row(
            previous.entry(pid),
            enumerated,
            None,
            collection_started,
            refresh,
            true,
            false,
        )
        .expect("first observation of uninspectable process");
        assert!(previous[&pid].override_system.is_none());
        assert!(!previous[&pid].stale_sysinfo);
        assert_eq!(first.telemetry.as_ref().unwrap().cpu_percent, None);

        let second = collect_process_row(
            previous.entry(pid),
            enumerated,
            None,
            collection_started,
            refresh,
            true,
            false,
        )
        .expect("second observation of uninspectable process must survive");
        assert!(previous[&pid].override_system.is_none());
        assert!(!previous[&pid].stale_sysinfo);
        assert_eq!(second.name, enumerated.name());
        assert_eq!(second.telemetry.as_ref().unwrap().cpu_percent, None);
    }

    #[cfg(windows)]
    #[test]
    fn inspectable_pid_becoming_uninspectable_does_not_leak_old_metadata() {
        let pid = std::process::id();
        let start = process_identity::process_start_time(pid).unwrap();
        let refresh = ProcessRefreshKind::new().with_memory();
        let mut system = System::new();
        let key = sysinfo::Pid::from_u32(pid);
        assert!(system.refresh_process_specifics(key, refresh));
        let stale = system.process(key).unwrap();
        let mut previous = HashMap::new();
        let collection_started = std::time::SystemTime::now();

        assert!(collect_process_row(
            previous.entry(pid),
            stale,
            Some(start),
            collection_started,
            refresh,
            false,
            false
        )
        .is_some());
        assert!(collect_process_row(
            previous.entry(pid),
            stale,
            None,
            collection_started,
            refresh,
            false,
            false
        )
        .is_none());
        assert!(previous[&pid].stale_sysinfo);
        assert!(collect_process_row(
            previous.entry(pid),
            stale,
            None,
            collection_started,
            refresh,
            false,
            false
        )
        .is_none());
    }

    #[test]
    fn collects_current_process_snapshot() {
        let snapshot = collect_processes(&Settings::default()).expect("collect process snapshot");
        let current_pid = std::process::id();
        let current = snapshot
            .processes
            .iter()
            .find(|process| process.pid == current_pid)
            .unwrap_or_else(|| {
                panic!("current PID {current_pid} was not present in the process snapshot")
            });
        assert!(current.protected);
        assert!(current.start_time.is_some());
        assert_eq!(
            current.protection_reason.as_deref(),
            Some("Current RunScope process")
        );
    }

    #[cfg(windows)]
    #[test]
    fn action_snapshot_includes_fresh_local_listener() {
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
            .expect("bind local listener");
        let port = listener.local_addr().expect("listener address").port();

        let processes =
            collect_processes_for_action(&Settings::default()).expect("collect action snapshot");
        let current = processes
            .iter()
            .find(|process| process.pid == std::process::id())
            .expect("current process is present");

        assert!(
            current
                .local_endpoints
                .iter()
                .any(|endpoint| endpoint.port == port),
            "fresh listener on port {port} was missing from action snapshot"
        );
    }

    #[test]
    fn rejects_parent_relation_when_parent_is_newer_than_child() {
        let parent = UNIX_EPOCH + Duration::from_secs(200);
        let child = UNIX_EPOCH + Duration::from_secs(100);

        assert!(!verified_parent_relation(Some(parent), Some(child)));
    }

    #[test]
    fn rejects_parent_relation_without_both_start_times() {
        let time = UNIX_EPOCH + Duration::from_secs(100);

        assert!(!verified_parent_relation(None, Some(time)));
        assert!(!verified_parent_relation(Some(time), None));
    }

    #[test]
    fn cwd_requires_the_expected_creation_time() {
        let pid = std::process::id();
        let start = process_identity::process_start_time(pid).unwrap();
        assert!(query_process_cwd(pid, Some(start)).is_some());
        assert!(query_process_cwd(pid, Some(UNIX_EPOCH)).is_none());
        assert!(query_process_cwd(pid, None).is_none());
    }

    #[test]
    fn accepts_parent_relation_when_parent_is_not_newer() {
        let parent = UNIX_EPOCH + Duration::from_secs(100);
        let child = UNIX_EPOCH + Duration::from_secs(101);

        assert!(verified_parent_relation(Some(parent), Some(child)));
        assert!(verified_parent_relation(Some(parent), Some(parent)));
    }

    #[test]
    fn removes_unverified_and_self_referencing_parent_metadata() {
        let parent_start = UNIX_EPOCH + Duration::from_secs(200);
        let child_start = UNIX_EPOCH + Duration::from_secs(100);
        let mut processes = vec![
            ProcessInfo {
                pid: 10,
                start_time: Some(parent_start),
                ..Default::default()
            },
            ProcessInfo {
                pid: 20,
                parent_pid: Some(10),
                start_time: Some(child_start),
                ..Default::default()
            },
            ProcessInfo {
                pid: 30,
                parent_pid: Some(30),
                start_time: Some(parent_start),
                ..Default::default()
            },
            ProcessInfo {
                pid: 40,
                parent_pid: Some(10),
                start_time: Some(parent_start + Duration::from_secs(1)),
                ..Default::default()
            },
        ];

        retain_verified_parent_relations(&mut processes);

        assert_eq!(processes[1].parent_pid, None);
        assert_eq!(processes[2].parent_pid, None);
        assert_eq!(processes[3].parent_pid, Some(10));
    }
}
