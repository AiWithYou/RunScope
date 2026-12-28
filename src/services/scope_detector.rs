use crate::model::{ProcessInfo, ProcessScope};
use crate::services::protection;
use crate::settings::Settings;
use std::collections::HashMap;
use std::time::SystemTime;

pub fn assign_scopes(processes: &mut [ProcessInfo], settings: &Settings) {
    ScopeCache::default().assign(processes, settings);
}

#[derive(Default)]
pub(crate) struct ScopeCache {
    settings: Option<Settings>,
    python_keywords: Vec<String>,
    codex_root_keywords: Vec<String>,
    previous: HashMap<u32, AncestryNode>,
}

impl ScopeCache {
    pub fn assign(&mut self, processes: &mut [ProcessInfo], settings: &Settings) {
        // Each generation owns the entire cache. Compare the actual rules once
        // per tick so changes cannot be missed through hash collisions.
        if self.settings.as_ref().is_none_or(|old| {
            old.python_keywords != settings.python_keywords
                || old.codex_root_keywords != settings.codex_root_keywords
                || old.protected_process_names != settings.protected_process_names
        }) {
            self.previous.clear();
            self.python_keywords = lowercase_keywords(&settings.python_keywords);
            self.codex_root_keywords = lowercase_keywords(&settings.codex_root_keywords);
            self.settings = Some(settings.clone());
        }

        let mut ancestry = HashMap::with_capacity(processes.len());
        for p in processes.iter_mut() {
            let mut node = self
                .previous
                .remove(&p.pid)
                .filter(|entry| {
                    p.start_time.is_some()
                        && entry.start_time == p.start_time
                        && entry.name == p.name
                })
                .unwrap_or_else(|| AncestryNode {
                    start_time: p.start_time,
                    name: p.name.clone(),
                    parent_pid: p.parent_pid,
                    root_candidate: is_root_candidate(p, &self.codex_root_keywords),
                    python_related: is_python_related(p, &self.python_keywords),
                    protection_reason: protection_reason(p, settings),
                });
            node.parent_pid = p.parent_pid;
            p.python_related = node.python_related;
            p.protected = node.protection_reason.is_some();
            p.protection_reason = node.protection_reason.map(str::to_owned);
            ancestry.insert(p.pid, node);
        }
        // A parent can disappear or a GPU context can change on a cache hit.
        for p in processes {
            p.codex_related = is_codex_related(p.pid, &ancestry);
            p.scope = if p.protected {
                ProcessScope::Protected
            } else if p.codex_related && p.is_gpu_active() {
                ProcessScope::CodexGpu
            } else if p.codex_related {
                ProcessScope::CodexTerminal
            } else if p.is_gpu_active() {
                ProcessScope::GpuActive
            } else if p.python_related {
                ProcessScope::Python
            } else {
                ProcessScope::Normal
            };
        }
        self.previous = ancestry;
    }
}

fn protection_reason(p: &ProcessInfo, settings: &Settings) -> Option<&'static str> {
    if p.pid == std::process::id() {
        Some("Current RunScope process")
    } else if protection::is_critical(&p.name) {
        Some("Built-in critical process")
    } else if protection::is_configured(&p.name, settings) {
        Some("Configured protected process name")
    } else {
        None
    }
}

struct AncestryNode {
    start_time: Option<SystemTime>,
    name: String,
    parent_pid: Option<u32>,
    root_candidate: bool,
    python_related: bool,
    protection_reason: Option<&'static str>,
}

fn is_python_related(p: &ProcessInfo, python_keywords: &[String]) -> bool {
    let python_executable = [
        "python.exe",
        "pythonw.exe",
        "py.exe",
        "python",
        "pythonw",
        "py",
    ]
    .iter()
    .any(|name| p.name.eq_ignore_ascii_case(name))
        || [r"\python.exe", r"\pythonw.exe", r"\py.exe"]
            .iter()
            .any(|suffix| {
                ends_with_ignore_ascii_case(p.exe_path.as_deref().unwrap_or_default(), suffix)
            });

    for keyword in python_keywords {
        if keyword == ".py" {
            if python_executable && p.metadata_contains(".py") {
                return true;
            }
            continue;
        }
        if matches_keyword(p, keyword) {
            return true;
        }
    }

    python_executable
}

fn is_root_candidate(p: &ProcessInfo, codex_root_keywords: &[String]) -> bool {
    codex_root_keywords
        .iter()
        .any(|keyword| matches_keyword(p, keyword))
}

fn matches_keyword(p: &ProcessInfo, keyword: &str) -> bool {
    p.metadata_contains(keyword)
        || (keyword.contains(' ')
            && crate::model::contains_lowercase(
                &format!(
                    "{} {} {}",
                    p.name,
                    p.exe_path.as_deref().unwrap_or_default(),
                    p.command_line.as_deref().unwrap_or_default()
                ),
                keyword,
            ))
}

fn lowercase_keywords(keywords: &[String]) -> Vec<String> {
    keywords
        .iter()
        .map(|keyword| keyword.to_lowercase())
        .collect()
}

fn ends_with_ignore_ascii_case(value: &str, suffix: &str) -> bool {
    value
        .get(value.len().saturating_sub(suffix.len())..)
        .is_some_and(|ending| ending.eq_ignore_ascii_case(suffix))
}

fn is_codex_related(pid: u32, ancestry: &HashMap<u32, AncestryNode>) -> bool {
    let mut current_pid = Some(pid);
    for _ in 0..40 {
        let Some(pid) = current_pid else {
            return false;
        };
        let Some(current) = ancestry.get(&pid) else {
            return false;
        };
        if current.root_candidate {
            return true;
        }
        current_pid = current.parent_pid;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, UNIX_EPOCH};

    #[test]
    fn cache_invalidates_each_classification_setting() {
        let mut cache = ScopeCache::default();
        let mut settings = Settings::default();
        let mut row = ProcessInfo {
            pid: 999_999,
            name: "worker.exe".into(),
            command_line: Some("--serve".into()),
            start_time: Some(UNIX_EPOCH),
            ..Default::default()
        };
        let mut classify = |settings: &Settings| {
            cache.assign(std::slice::from_mut(&mut row), settings);
            row.scope
        };
        assert_eq!(classify(&settings), ProcessScope::Normal);
        settings.python_keywords.push("--SERVE".into());
        assert_eq!(classify(&settings), ProcessScope::Python);
        settings.codex_root_keywords.push("worker.exe".into());
        assert_eq!(classify(&settings), ProcessScope::CodexTerminal);
        settings.protected_process_names.push("WORKER.EXE".into());
        assert_eq!(classify(&settings), ProcessScope::Protected);
        assert_eq!(classify(&Settings::default()), ProcessScope::Normal);
        assert!(row.protection_reason.is_none());
    }

    #[test]
    fn warm_cache_tracks_gpu_changes_parent_exit_and_pid_reuse() {
        let mut cache = ScopeCache::default();
        let settings = Settings::default();
        let mut rows = [
            ProcessInfo {
                pid: 10,
                name: "cmd.exe".into(),
                start_time: Some(UNIX_EPOCH),
                ..Default::default()
            },
            ProcessInfo {
                pid: 20,
                parent_pid: Some(10),
                name: "worker.exe".into(),
                start_time: Some(UNIX_EPOCH),
                ..Default::default()
            },
        ];
        cache.assign(&mut rows, &settings);
        assert_eq!(rows[1].scope, ProcessScope::CodexTerminal);
        rows[1].gpu = Some(Default::default());
        cache.assign(&mut rows, &settings);
        assert_eq!(rows[1].scope, ProcessScope::CodexGpu);
        cache.assign(&mut rows[1..], &settings);
        assert_eq!(rows[1].scope, ProcessScope::GpuActive);
        assert!(!cache.previous.contains_key(&10));
        rows[1].gpu = None;
        rows[1].start_time = Some(UNIX_EPOCH + Duration::from_nanos(100));
        rows[1].command_line = Some("uvicorn".into());
        cache.assign(&mut rows[1..], &settings);
        assert_eq!(rows[1].scope, ProcessScope::Python);
        rows[1].name = "lsass.exe".into();
        cache.assign(&mut rows[1..], &settings);
        assert_eq!(rows[1].scope, ProcessScope::Protected);
        rows[1].command_line = None;
        rows[1].start_time = None;
        cache.assign(&mut rows[1..], &settings);
        rows[1].name = "worker.exe".into();
        cache.assign(&mut rows[1..], &settings);
        assert_eq!(rows[1].scope, ProcessScope::Normal);
    }

    #[test]
    fn propagates_root_classification_to_descendants_without_process_clones() {
        let settings = Settings {
            codex_root_keywords: vec!["terminal.exe".to_string()],
            ..Default::default()
        };
        let mut processes = vec![
            ProcessInfo {
                pid: 10,
                name: "terminal.exe".to_string(),
                ..Default::default()
            },
            ProcessInfo {
                pid: 20,
                parent_pid: Some(10),
                name: "worker.exe".to_string(),
                ..Default::default()
            },
        ];

        assign_scopes(&mut processes, &settings);

        assert!(processes[0].codex_related);
        assert!(processes[1].codex_related);
        assert_eq!(processes[1].scope, ProcessScope::CodexTerminal);
    }

    #[test]
    fn built_in_critical_process_is_protected_with_empty_user_list() {
        let mut settings = Settings::default();
        settings.protected_process_names.clear();
        let mut processes = vec![ProcessInfo {
            pid: 999_999,
            name: "lsass.exe".to_string(),
            ..Default::default()
        }];

        assign_scopes(&mut processes, &settings);

        assert!(processes[0].protected);
        assert_eq!(
            processes[0].protection_reason.as_deref(),
            Some("Built-in critical process")
        );
    }

    #[test]
    fn custom_keywords_can_cross_metadata_fields() {
        let settings = Settings {
            python_keywords: vec!["WORKER /bin".into()],
            codex_root_keywords: vec!["/bin/run --serve".into()],
            ..Default::default()
        };
        let mut row = ProcessInfo {
            pid: 1234,
            name: "worker".into(),
            exe_path: Some("/bin/run".into()),
            command_line: Some("--serve".into()),
            ..Default::default()
        };
        assign_scopes(std::slice::from_mut(&mut row), &settings);
        assert!(row.python_related && row.codex_related);
    }

    #[test]
    fn keyword_detection_remains_case_insensitive() {
        let settings = Settings {
            python_keywords: vec!["UVICORN".to_string()],
            codex_root_keywords: vec!["TERMINAL.EXE".to_string()],
            ..Default::default()
        };
        let mut processes = vec![
            ProcessInfo {
                pid: 10,
                name: "Terminal.exe".to_string(),
                ..Default::default()
            },
            ProcessInfo {
                pid: 20,
                parent_pid: Some(10),
                name: "worker.exe".to_string(),
                command_line: Some("uvicorn app:api".to_string()),
                ..Default::default()
            },
        ];

        assign_scopes(&mut processes, &settings);

        assert!(processes[1].python_related);
        assert!(processes[1].codex_related);
    }
}
