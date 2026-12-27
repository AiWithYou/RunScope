use std::time::SystemTime;
#[cfg(any(windows, test))]
use std::time::{Duration, UNIX_EPOCH};

use anyhow::anyhow;
#[cfg(windows)]
use anyhow::Context;

use crate::model::ProcessInfo;

pub fn ensure_same_process(expected: &ProcessInfo, current: &ProcessInfo) -> anyhow::Result<()> {
    if !same_process(expected, current) {
        return Err(pid_reused_error(expected.pid));
    }
    Ok(())
}

pub fn same_process(left: &ProcessInfo, right: &ProcessInfo) -> bool {
    left.pid == right.pid
        && identity_matches(
            &left.name,
            left.exe_path.as_deref(),
            left.start_time,
            &right.name,
            right.exe_path.as_deref(),
            right.start_time,
        )
}

/// Compares process identity for non-destructive snapshot presentation only.
///
/// Windows can withhold both the executable path and creation time for
/// protected processes. Treating every such PID as a new process makes two
/// consecutive snapshots report large, false start/exit counts. This relaxed
/// comparison is deliberately separate from [`same_process`], which remains
/// fail-closed for Close/Kill/Kill Tree validation.
pub fn same_process_for_snapshot(left: &ProcessInfo, right: &ProcessInfo) -> bool {
    matches_snapshot(
        left,
        right.pid,
        &right.name,
        right.start_time,
        right.exe_path.as_deref(),
    )
}

pub fn matches_snapshot(
    process: &ProcessInfo,
    pid: u32,
    name: &str,
    start_time: Option<SystemTime>,
    path: Option<&str>,
) -> bool {
    process.pid == pid
        && process.name.eq_ignore_ascii_case(name)
        && process.start_time == start_time
        && paths_do_not_conflict(process.exe_path.as_deref(), path)
}

pub fn target_list_changed(previous: &[ProcessInfo], current: &[ProcessInfo]) -> bool {
    let mut previous = previous.iter().map(identity_key).collect::<Vec<_>>();
    let mut current = current.iter().map(identity_key).collect::<Vec<_>>();
    previous.sort();
    current.sort();
    previous != current
}

fn identity_matches(
    expected_name: &str,
    expected_exe_path: Option<&str>,
    expected_start_time: Option<SystemTime>,
    current_name: &str,
    current_exe_path: Option<&str>,
    current_start_time: Option<SystemTime>,
) -> bool {
    if !expected_name.eq_ignore_ascii_case(current_name) {
        return false;
    }

    let start_time_matches = match (expected_start_time, current_start_time) {
        (Some(expected), Some(current)) => expected == current,
        _ => false,
    };
    if !start_time_matches {
        return false;
    }

    paths_do_not_conflict(expected_exe_path, current_exe_path)
}

fn paths_do_not_conflict(left: Option<&str>, right: Option<&str>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => left.eq_ignore_ascii_case(right),
        _ => true,
    }
}

fn identity_key(process: &ProcessInfo) -> (u32, String, Option<String>, Option<SystemTime>) {
    (
        process.pid,
        process.name.to_lowercase(),
        process.exe_path.as_ref().map(|path| path.to_lowercase()),
        process.start_time,
    )
}

fn pid_reused_error(pid: u32) -> anyhow::Error {
    anyhow!("PID {pid} may now be a different process. Reload and try again.")
}

#[cfg(windows)]
pub(crate) fn process_start_time(pid: u32) -> anyhow::Result<SystemTime> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid)
            .with_context(|| format!("failed to open PID {pid} for creation-time query"))?;
        let result = process_start_time_from_handle(handle, pid);
        let _ = CloseHandle(handle);
        result
    }
}

#[cfg(windows)]
pub(crate) fn process_start_time_from_handle(
    handle: windows::Win32::Foundation::HANDLE,
    pid: u32,
) -> anyhow::Result<SystemTime> {
    use windows::Win32::Foundation::FILETIME;
    use windows::Win32::System::Threading::GetProcessTimes;

    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    unsafe {
        GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user)
            .with_context(|| format!("failed to read PID {pid} creation time"))?;
    }
    system_time_from_filetime(creation)
}

#[cfg(windows)]
pub(crate) fn system_time_from_filetime(
    creation: windows::Win32::Foundation::FILETIME,
) -> anyhow::Result<SystemTime> {
    system_time_from_ticks(((creation.dwHighDateTime as u64) << 32) | creation.dwLowDateTime as u64)
}

#[cfg(windows)]
fn system_time_from_ticks(ticks: u64) -> anyhow::Result<SystemTime> {
    const WINDOWS_TO_UNIX_SECONDS: u64 = 11_644_473_600;
    const TICKS_PER_SECOND: u64 = 10_000_000;
    const NANOS_PER_TICK: u64 = 100;

    let unix_ticks = ticks
        .checked_sub(WINDOWS_TO_UNIX_SECONDS * TICKS_PER_SECOND)
        .context("invalid Windows process creation time")?;
    let duration = Duration::from_secs(unix_ticks / TICKS_PER_SECOND)
        + Duration::from_nanos((unix_ticks % TICKS_PER_SECOND) * NANOS_PER_TICK);
    UNIX_EPOCH
        .checked_add(duration)
        .context("Windows process creation time is out of range")
}

/// All fields come from the same SystemProcessInformation entry, including for
/// processes that cannot be opened. Never use this in place of handle validation.
#[cfg(windows)]
#[derive(Debug, Default)]
pub(crate) struct ProcessSample {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub name: String,
    pub start_time: Option<SystemTime>,
    pub ram_bytes: u64,
    pub virtual_memory_bytes: u64,
    pub cpu_ticks: u64,
    pub read_bytes: u64,
    pub write_bytes: u64,
}

/// Keep an aligned buffer across ticks. Only retry if the process list outgrows it.
#[cfg(windows)]
#[derive(Default)]
pub(crate) struct ProcessTable {
    buffer: Vec<u64>,
}

#[cfg(windows)]
impl ProcessTable {
    pub fn sample(&mut self) -> anyhow::Result<Vec<ProcessSample>> {
        use windows::Wdk::System::SystemInformation::{
            NtQuerySystemInformation, SystemProcessInformation,
        };
        use windows::Win32::Foundation::STATUS_INFO_LENGTH_MISMATCH;

        let mut bytes = size_of_val(self.buffer.as_slice()).max(1024 * 1024);
        loop {
            anyhow::ensure!(bytes <= 128 * 1024 * 1024, "process table exceeded 128 MiB");
            self.buffer.resize(bytes.div_ceil(size_of::<u64>()), 0);
            let mut used = 0;
            // SAFETY: the buffer is aligned and writable for at least 'bytes' bytes.
            let status = unsafe {
                NtQuerySystemInformation(
                    SystemProcessInformation,
                    self.buffer.as_mut_ptr().cast(),
                    bytes as u32,
                    &mut used,
                )
            };
            if status == STATUS_INFO_LENGTH_MISMATCH {
                bytes = (bytes * 2).max(used as usize);
                continue;
            }
            status
                .ok()
                .context("failed to query the Windows process table")?;
            anyhow::ensure!(used as usize <= bytes, "invalid process table length");
            // SAFETY: the zero-initialized storage covers the checked result length.
            let data = unsafe {
                std::slice::from_raw_parts(self.buffer.as_ptr().cast::<u8>(), used as usize)
            };
            return parse_process_table(data);
        }
    }
}

#[cfg(windows)]
fn parse_process_table(mut data: &[u8]) -> anyhow::Result<Vec<ProcessSample>> {
    use ntapi::ntexapi::SYSTEM_PROCESS_INFORMATION as Info;
    use std::mem::offset_of;

    // The binding ends with a one-element flexible thread array. A process may
    // have no threads, so only require (and read) the fixed portion of each entry.
    const HEADER: usize = offset_of!(Info, Threads);
    let mut rows = Vec::new();
    loop {
        anyhow::ensure!(data.len() >= HEADER, "truncated process table header");
        macro_rules! field {
            ($ty:ty, $($name:tt)+) => {{
                const OFFSET: usize = offset_of!(Info, $($name)+);
                const { assert!(OFFSET + size_of::<$ty>() <= HEADER) };
                <$ty>::from_ne_bytes(*data[OFFSET..].first_chunk().unwrap())
            }};
        }
        let next = field!(u32, NextEntryOffset) as usize;
        let len = if next == 0 { data.len() } else { next };
        anyhow::ensure!(
            (HEADER..=data.len()).contains(&len),
            "invalid process table offset"
        );
        let pid = u32::try_from(field!(usize, UniqueProcessId))?;
        let parent = u32::try_from(field!(usize, InheritedFromUniqueProcessId))?;
        let name_len = field!(u16, ImageName.Length) as usize;
        let name = if name_len == 0 {
            match pid {
                0 => "Idle".to_string(),
                4 => "System".to_string(),
                _ => format!("<no name> Process {pid}"),
            }
        } else {
            // ImageName is an absolute pointer into the entry. Validate the range
            // against the returned bytes instead of dereferencing that pointer.
            let offset = field!(usize, ImageName.Buffer)
                .checked_sub(data.as_ptr() as usize)
                .context("invalid process image pointer")?;
            anyhow::ensure!(
                offset >= HEADER && name_len.is_multiple_of(2),
                "invalid process image"
            );
            let bytes = data[..len]
                .get(offset..)
                .and_then(|tail| tail.get(..name_len))
                .context("truncated process image")?;
            char::decode_utf16(
                bytes
                    .chunks_exact(2)
                    .map(|w| u16::from_ne_bytes([w[0], w[1]])),
            )
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect()
        };
        rows.push(ProcessSample {
            pid,
            parent_pid: (parent != 0).then_some(parent),
            name,
            start_time: system_time_from_ticks(field!(u64, CreateTime)).ok(),
            ram_bytes: field!(usize, WorkingSetSize) as u64,
            virtual_memory_bytes: field!(usize, VirtualSize) as u64,
            cpu_ticks: field!(u64, KernelTime).saturating_add(field!(u64, UserTime)),
            read_bytes: field!(u64, ReadTransferCount),
            write_bytes: field!(u64, WriteTransferCount),
        });
        if next == 0 {
            return Ok(rows);
        }
        data = &data[next..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, name: &str, exe_path: Option<&str>, start_time: u64) -> ProcessInfo {
        ProcessInfo {
            pid,
            name: name.to_string(),
            exe_path: exe_path.map(str::to_string),
            start_time: Some(UNIX_EPOCH + Duration::from_secs(start_time)),
            ..Default::default()
        }
    }

    #[test]
    fn detects_same_identity_case_insensitively() {
        let left = process(10, "Python.exe", Some(r"C:\Python\python.exe"), 100);
        let right = process(10, "python.exe", Some(r"c:\python\PYTHON.EXE"), 100);
        assert!(same_process(&left, &right));
    }

    #[test]
    fn detects_reused_pid_when_start_time_differs() {
        let left = process(10, "python.exe", Some(r"C:\Python\python.exe"), 100);
        let right = process(10, "python.exe", Some(r"C:\Python\python.exe"), 101);
        assert!(!same_process(&left, &right));
    }

    #[test]
    fn detects_reused_pid_within_the_same_second() {
        let mut left = process(10, "python.exe", Some(r"C:\Python\python.exe"), 100);
        let mut right = left.clone();
        left.start_time = left.start_time.map(|time| time + Duration::from_nanos(100));
        right.start_time = right
            .start_time
            .map(|time| time + Duration::from_nanos(200));

        assert!(!same_process(&left, &right));
    }

    #[test]
    fn target_list_detects_subsecond_identity_changes() {
        let left = process(10, "python.exe", Some(r"C:\Python\python.exe"), 100);
        let mut right = left.clone();
        right.start_time = right
            .start_time
            .map(|time| time + Duration::from_nanos(100));

        assert!(target_list_changed(&[left], &[right]));
    }

    #[test]
    fn rejects_identity_when_start_time_is_unavailable() {
        let mut left = process(10, "python.exe", Some(r"C:\Python\python.exe"), 100);
        let mut right = left.clone();
        left.start_time = None;
        right.start_time = None;

        assert!(!same_process(&left, &right));
    }

    #[test]
    fn snapshot_identity_keeps_uninspectable_processes_continuous() {
        let mut left = process(10, "System", None, 100);
        let mut right = left.clone();
        left.start_time = None;
        right.start_time = None;

        assert!(same_process_for_snapshot(&left, &right));
        right.name = "Registry".to_string();
        assert!(!same_process_for_snapshot(&left, &right));

        right = left.clone();
        right.start_time = Some(UNIX_EPOCH + Duration::from_secs(100));
        assert!(!same_process_for_snapshot(&left, &right));
    }

    #[test]
    fn snapshot_identity_never_ignores_conflicting_known_metadata() {
        let left = process(10, "python.exe", Some(r"C:\Python\python.exe"), 100);
        let mut right = process(10, "python.exe", Some(r"C:\Other\python.exe"), 100);

        assert!(!same_process_for_snapshot(&left, &right));
        let mut left_without_start = left.clone();
        let mut right_without_start = right.clone();
        left_without_start.start_time = None;
        right_without_start.start_time = None;
        assert!(!same_process_for_snapshot(
            &left_without_start,
            &right_without_start
        ));

        right.exe_path = left.exe_path.clone();
        right.start_time = Some(UNIX_EPOCH + Duration::from_secs(101));
        assert!(!same_process_for_snapshot(&left, &right));
    }

    #[test]
    fn start_time_is_sufficient_when_one_executable_path_is_unavailable() {
        let left = process(10, "python.exe", Some(r"C:\Python\python.exe"), 100);
        let right = process(10, "python.exe", None, 100);

        assert!(same_process(&left, &right));
    }

    #[cfg(windows)]
    #[test]
    fn process_table_preserves_exact_handle_creation_time_and_metrics() {
        let mut table = ProcessTable::default();
        let pid = std::process::id();
        let exact = process_start_time(pid).unwrap();
        for _ in 0..2 {
            let entries = table.sample().unwrap();
            let current = entries.iter().find(|row| row.pid == pid).unwrap();
            assert_eq!(current.start_time, Some(exact));
            assert_eq!(
                current.name,
                std::env::current_exe()
                    .unwrap()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
            );
            assert!(current.ram_bytes > 0 && current.virtual_memory_bytes > 0);
            assert!(entries
                .iter()
                .any(|row| row.pid == 4 && row.name == "System"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn process_table_rejects_truncated_headers_offsets_and_image_pointers() {
        use ntapi::ntexapi::SYSTEM_PROCESS_INFORMATION as Info;
        use std::mem::offset_of;

        const HEADER: usize = offset_of!(Info, Threads);
        let mut bytes = [0_u8; HEADER];
        assert!(parse_process_table(&bytes[..HEADER - 1]).is_err());
        for next in [1_u32, HEADER as u32, u32::MAX] {
            bytes[..4].copy_from_slice(&next.to_ne_bytes());
            assert!(parse_process_table(&bytes).is_err());
        }
        bytes[..4].fill(0);
        let idle = parse_process_table(&bytes).unwrap();
        assert_eq!(idle[0].start_time, None);
        assert_eq!(idle[0].name, "Idle");
        bytes[offset_of!(Info, ImageName.Length)] = 2;
        assert!(parse_process_table(&bytes).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn preserves_windows_creation_time_subsecond_ticks() {
        use windows::Win32::Foundation::FILETIME;

        const WINDOWS_TO_UNIX_SECONDS: u64 = 11_644_473_600;
        const TICKS_PER_SECOND: u64 = 10_000_000;
        let ticks = (WINDOWS_TO_UNIX_SECONDS + 100) * TICKS_PER_SECOND + 123_456;
        let creation = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };

        let converted = system_time_from_filetime(creation).expect("valid FILETIME");
        assert_eq!(
            converted.duration_since(UNIX_EPOCH).expect("after epoch"),
            Duration::from_secs(100) + Duration::from_nanos(12_345_600)
        );
    }
}
