use crate::collectors::gpu_nvml::VramUsage;
use crate::model::GpuProcessType;
use anyhow::{bail, Context};
use std::collections::HashMap;
use std::sync::{mpsc, OnceLock};
use std::time::Duration;
use windows::Win32::System::Performance::PDH_RAW_COUNTER_ITEM_W;

/// One bounded worker owns the native PDH query. A stalled driver cannot create
/// an unbounded succession of threads or freeze the UI/recorder indefinitely.
pub fn collect_vram_by_pid_windows_perf() -> anyhow::Result<HashMap<u32, VramUsage>> {
    type Reply = mpsc::Sender<anyhow::Result<HashMap<u32, VramUsage>>>;
    static WORKER: OnceLock<Result<mpsc::SyncSender<Reply>, String>> = OnceLock::new();
    let worker = WORKER.get_or_init(|| {
        let (tx, rx) = mpsc::sync_channel::<Reply>(1);
        std::thread::Builder::new()
            .name("runscope-pdh".into())
            .spawn(move || {
                let mut query = None;
                while let Ok(reply) = rx.recv() {
                    let result = (|| {
                        if query.is_none() {
                            query = Some(Query::new()?);
                        }
                        query.as_mut().expect("query initialized").collect()
                    })();
                    if result.is_err() {
                        query = None;
                    }
                    let _ = reply.send(result);
                }
            })
            .map(|_| tx)
            .map_err(|error| error.to_string())
    });
    let worker = worker
        .as_ref()
        .map_err(|error| anyhow::anyhow!("PDH worker: {error}"))?;
    let (tx, rx) = mpsc::channel();
    worker
        .try_send(tx)
        .context("PDH worker busy or disconnected")?;
    rx.recv_timeout(Duration::from_millis(1000))
        .context("PDH query timed out or disconnected")?
}

struct Query {
    handle: isize,
    counter: isize,
    buffer: Vec<PDH_RAW_COUNTER_ITEM_W>,
}

impl Query {
    fn new() -> anyhow::Result<Self> {
        use windows::core::{w, PCWSTR};
        use windows::Win32::System::Performance::{PdhAddEnglishCounterW, PdhOpenQueryW};
        let mut handle = 0;
        check(
            unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) },
            "PdhOpenQueryW",
        )?;
        let mut query = Self {
            handle,
            counter: 0,
            buffer: Vec::new(),
        };
        // Language-neutral counter names: unlike typeperf, works on non-English Windows.
        check(
            unsafe {
                PdhAddEnglishCounterW(
                    handle,
                    w!(r"\GPU Process Memory(*)\Dedicated Usage"),
                    0,
                    &mut query.counter,
                )
            },
            "PdhAddEnglishCounterW",
        )?;
        Ok(query)
    }

    fn collect(&mut self) -> anyhow::Result<HashMap<u32, VramUsage>> {
        use windows::Win32::System::Performance::{PdhCollectQueryData, PdhGetRawCounterArrayW};
        const MORE_DATA: u32 = 0x800007D2; // PDH_MORE_DATA, pdhmsg.h
        check(
            unsafe { PdhCollectQueryData(self.handle) },
            "PdhCollectQueryData",
        )?;
        for _ in 0..3 {
            // Only a zero-size probe reliably returns the required size after PDH_MORE_DATA.
            let mut bytes = 0;
            let mut count = 0;
            let status =
                unsafe { PdhGetRawCounterArrayW(self.counter, &mut bytes, &mut count, None) };
            if status != MORE_DATA {
                check(status, "PdhGetRawCounterArrayW(size)")?;
            }
            if bytes == 0 {
                return Ok(HashMap::new());
            }
            if bytes > 16 * 1024 * 1024 {
                bail!("PDH array exceeds 16 MiB");
            }
            // Typed allocation guarantees alignment, including the trailing UTF-16 names.
            let item_size = std::mem::size_of::<PDH_RAW_COUNTER_ITEM_W>();
            let slots = (bytes as usize).div_ceil(item_size);
            if self.buffer.len() < slots {
                self.buffer.resize(slots, PDH_RAW_COUNTER_ITEM_W::default());
            }
            let capacity_bytes = slots * item_size;
            bytes = capacity_bytes as u32;
            let status = unsafe {
                PdhGetRawCounterArrayW(
                    self.counter,
                    &mut bytes,
                    &mut count,
                    Some(self.buffer.as_mut_ptr()),
                )
            };
            if status == MORE_DATA {
                continue;
            }
            check(status, "PdhGetRawCounterArrayW")?;
            // Bound both items and names by this result, excluding stale bytes from prior samples.
            let used = bytes as usize;
            if used > capacity_bytes || count as usize > used / item_size {
                bail!("PDH returned an invalid array size or item count");
            }
            let begin = self.buffer.as_ptr() as usize;
            let end = begin + used;
            let mut map = HashMap::new();
            for item in &self.buffer[..count as usize] {
                if item.RawValue.CStatus > 1 || item.RawValue.FirstValue <= 0 {
                    continue;
                }
                let address = item.szName.0 as usize;
                if address < begin || address >= end || !address.is_multiple_of(2) {
                    continue;
                }
                let name_units =
                    unsafe { std::slice::from_raw_parts(item.szName.0, (end - address) / 2) };
                let Some(length) = name_units.iter().position(|unit| *unit == 0) else {
                    continue;
                };
                let Some(pid) = pid_from_instance(&name_units[..length]) else {
                    continue;
                };
                let bytes = item.RawValue.FirstValue as u64;
                map.entry(pid)
                    .and_modify(|usage: &mut VramUsage| {
                        usage.bytes = usage.bytes.saturating_add(bytes)
                    })
                    .or_insert_with(|| VramUsage {
                        bytes,
                        device_indices: Vec::new(),
                        device_names: vec!["Windows GPU Process Memory (PDH)".into()],
                        process_type: GpuProcessType::Unknown,
                    });
            }
            return Ok(map);
        }
        bail!("PDH array kept resizing")
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::System::Performance::PdhCloseQuery(self.handle);
        }
    }
}

fn check(status: u32, operation: &str) -> anyhow::Result<()> {
    if status != 0 {
        bail!("{operation}: PDH status 0x{status:08X}");
    }
    Ok(())
}

fn pid_from_instance(name: &[u16]) -> Option<u32> {
    const PREFIX: [u16; 4] = [b'p' as u16, b'i' as u16, b'd' as u16, b'_' as u16];
    let mut pid = 0u32;
    for &unit in name.strip_prefix(&PREFIX)? {
        if unit == b'_' as u16 {
            return (pid != 0).then_some(pid);
        }
        let digit = unit.checked_sub(b'0' as u16)?;
        if digit > 9 {
            return None;
        }
        pid = pid.checked_mul(10)?.checked_add(u32::from(digit))?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(text: &str) -> Option<u32> {
        pid_from_instance(&text.encode_utf16().collect::<Vec<_>>())
    }

    #[test]
    fn parses_pid_independent_of_localized_object_name() {
        assert_eq!(
            parse("pid_34728_luid_0x00000000_0x0001179E_phys_0"),
            Some(34728)
        );
        assert_eq!(parse("pid_0007_物理"), Some(7));
        assert_eq!(parse("pid_4294967295_"), Some(u32::MAX));
        let mut units: Vec<_> = "pid_12_".encode_utf16().collect();
        units.push(0xd800);
        assert_eq!(pid_from_instance(&units), Some(12));
    }

    #[test]
    fn rejects_malformed_zero_and_overflowing_instance_pids() {
        for name in [
            "",
            "pid_",
            "pid__suffix",
            "pid_0_luid_0",
            "pid_bad_luid_0",
            "unrelated_34728",
            "PID_12_",
            "pid_12",
            "pid_1\0_",
            "pid_+1_",
            "pid_-1_",
            "pid_１２_",
            "pid_4294967296_",
            "pid_99999999999_",
        ] {
            assert_eq!(parse(name), None, "{name:?}");
        }
    }
}
