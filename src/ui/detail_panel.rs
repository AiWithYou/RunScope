use crate::app::WatcherApp;
use crate::model::ProcessInfo;
use crate::services::formatter;
use std::collections::HashSet;

#[derive(Default)]
enum DetailAction {
    #[default]
    None,
    Status(&'static str),
    Select(u32),
    OpenWeb,
    Reveal,
    OpenFolder,
    OpenCwd,
    Close,
    Kill,
    KillTree,
    CopySummary,
    CopyJson,
}

pub fn draw(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    app: &mut WatcherApp,
    now: std::time::SystemTime,
) {
    if let Some(pid) = app.selected_pid {
        app.ensure_cwd(pid);
    }
    let Some(process) = app.selected_process() else {
        ui.label("Select a process row to inspect details and use process actions.");
        return;
    };

    let mut action = DetailAction::None;
    egui::ScrollArea::vertical()
        .id_source((
            "detail_panel_scroll",
            process.pid,
            process.start_time.and_then(|time| {
                time.duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|duration| duration.as_secs())
            }),
        ))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            draw_action_card(ui, ctx, app, process, &mut action);
            ui.add_space(6.0);
            draw_summary_card(ui, process, now);
            ui.add_space(6.0);
            draw_local_web_card(ui, ctx, process, &mut action);
            ui.add_space(6.0);
            draw_details_card(ui, process);
            ui.add_space(6.0);
            draw_children_card(ui, app, process, &mut action);
        });
    match action {
        DetailAction::None => {}
        DetailAction::Status(status) => app.status = status.into(),
        DetailAction::Select(pid) => app.select_pid(pid),
        DetailAction::OpenWeb => app.open_selected_local_web(ctx),
        DetailAction::Reveal => app.reveal_selected_executable(),
        DetailAction::OpenFolder => app.open_selected_executable_folder(),
        DetailAction::OpenCwd => app.open_selected_working_directory(),
        DetailAction::Close => app.request_close_selected(),
        DetailAction::Kill => app.request_kill_selected(),
        DetailAction::KillTree => app.request_kill_tree_selected(),
        DetailAction::CopySummary => app.copy_selected_summary(ctx),
        DetailAction::CopyJson => app.copy_selected_json(ctx),
    }
}

fn draw_summary_card(ui: &mut egui::Ui, process: &ProcessInfo, now: std::time::SystemTime) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(&process.name);
            metric(ui, "PID", process.pid.to_string());
            metric(
                ui,
                "RAM",
                format!("{} MB", formatter::bytes_to_mb_text(process.ram_bytes)),
            );
            metric(
                ui,
                "VRAM",
                format!(
                    "{} MB",
                    formatter::optional_bytes_to_mb_text(process.vram_bytes())
                ),
            );
            metric(ui, "Age", formatter::age_text_at(process.start_time, now));
            metric(ui, "State", process.snapshot_state.to_string());
            if process.ram_delta_bytes.is_some() {
                metric(
                    ui,
                    "RAM delta",
                    format!(
                        "{} MB",
                        formatter::optional_delta_mb_text(process.ram_delta_bytes)
                    ),
                );
            }
            if process.vram_delta_bytes.is_some() {
                metric(
                    ui,
                    "VRAM delta",
                    format!(
                        "{} MB",
                        formatter::optional_delta_mb_text(process.vram_delta_bytes)
                    ),
                );
            }
            metric(
                ui,
                "Parent",
                format!(
                    "{} ({})",
                    process.parent_name.as_deref().unwrap_or_default(),
                    process
                        .parent_pid
                        .map(|pid| pid.to_string())
                        .unwrap_or_default()
                ),
            );
            metric(ui, "Scope", process.scope.to_string());
            if process.protected {
                metric(
                    ui,
                    "Protected",
                    process
                        .protection_reason
                        .clone()
                        .unwrap_or_else(|| "true".to_string()),
                );
            }
        });
    });
}

fn draw_action_card(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    app: &WatcherApp,
    process: &ProcessInfo,
    action: &mut DetailAction,
) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong("Open");
            if ui
                .add_enabled(
                    process.primary_local_web_url().is_some(),
                    egui::Button::new("Open Local Web"),
                )
                .clicked()
            {
                *action = DetailAction::OpenWeb;
            }
            if ui
                .add_enabled(
                    process.exe_path.is_some(),
                    egui::Button::new("Show EXE in Explorer"),
                )
                .on_hover_text("Select the executable in Windows Explorer.")
                .clicked()
            {
                *action = DetailAction::Reveal;
            }
            if ui
                .add_enabled(
                    process.exe_path.is_some(),
                    egui::Button::new("Open EXE Folder"),
                )
                .on_hover_text("Open the executable folder in Windows Explorer.")
                .clicked()
            {
                *action = DetailAction::OpenFolder;
            }
            if ui
                .add_enabled(process.cwd.is_some(), egui::Button::new("Open CWD"))
                .on_hover_text("Open the process working directory in Windows Explorer.")
                .clicked()
            {
                *action = DetailAction::OpenCwd;
            }
            if let Some(parent_pid) = process.parent_pid {
                let parent_available = app.index_of(parent_pid).is_some();
                if ui
                    .add_enabled(parent_available, egui::Button::new("Select Parent"))
                    .clicked()
                {
                    *action = DetailAction::Select(parent_pid);
                }
            }
            ui.separator();
            ui.strong("Terminate");
            if ui
                .add_enabled(!process.protected, egui::Button::new("Close"))
                .clicked()
            {
                *action = DetailAction::Close;
            }
            if ui
                .add_enabled(!process.protected, egui::Button::new("Kill"))
                .clicked()
            {
                *action = DetailAction::Kill;
            }
            if ui
                .add_enabled(!process.protected, egui::Button::new("Kill Tree"))
                .clicked()
            {
                *action = DetailAction::KillTree;
            }
        });
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            ui.strong("Copy");
            if ui.button("Copy PID").clicked() {
                ctx.copy_text(process.pid.to_string());
                *action = DetailAction::Status("Copied PID.");
            }
            if ui.button("Copy Name").clicked() {
                ctx.copy_text(process.name.clone());
                *action = DetailAction::Status("Copied process name.");
            }
            if ui
                .add_enabled(process.exe_path.is_some(), egui::Button::new("Copy Path"))
                .clicked()
            {
                ctx.copy_text(process.exe_path.clone().unwrap_or_default());
                *action = DetailAction::Status("Copied executable path.");
            }
            if ui
                .add_enabled(
                    process.command_line.is_some(),
                    egui::Button::new("Copy Command"),
                )
                .clicked()
            {
                ctx.copy_text(process.command_line.clone().unwrap_or_default());
                *action = DetailAction::Status("Copied command line.");
            }
            if ui
                .add_enabled(process.cwd.is_some(), egui::Button::new("Copy CWD"))
                .clicked()
            {
                ctx.copy_text(process.cwd.clone().unwrap_or_default());
                *action = DetailAction::Status("Copied working directory.");
            }
            if ui.button("Copy Summary").clicked() {
                *action = DetailAction::CopySummary;
            }
            if ui.button("Copy JSON").clicked() {
                *action = DetailAction::CopyJson;
            }
        });
    });
}

fn draw_local_web_card(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    process: &ProcessInfo,
    action: &mut DetailAction,
) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("Local Web");
        if process.local_endpoints.is_empty() {
            ui.label("No local listening ports found for this PID.");
            return;
        }
        if ui.button("Copy all URLs").clicked() {
            ctx.copy_text(process.local_web_summary());
            *action = DetailAction::Status("Copied Local Web URLs.");
        }
        for endpoint in &process.local_endpoints {
            ui.horizontal(|ui| {
                ui.monospace(format!("{}:{} ->", endpoint.bind_address, endpoint.port));
                ui.hyperlink_to(&endpoint.url, &endpoint.url);
            });
        }
    });
}

fn draw_details_card(ui: &mut egui::Ui, process: &ProcessInfo) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("Details");
        ui.monospace(format!(
            "Path        : {}",
            process.exe_path.as_deref().unwrap_or_default()
        ));
        ui.monospace(format!(
            "CommandLine : {}",
            process.command_line.as_deref().unwrap_or_default()
        ));
        ui.monospace(format!(
            "CWD         : {}",
            process.cwd.as_deref().unwrap_or_default()
        ));
        ui.monospace(format!(
            "Virtual Mem : {} MB",
            formatter::bytes_to_mb_text(process.virtual_memory_bytes)
        ));
        ui.monospace(format!("Python      : {}", process.python_related));
        ui.monospace(format!("Codex/Claude: {}", process.codex_related));
        if let Some(gpu) = &process.gpu {
            ui.monospace(format!(
                "GPU         : devices [{}] {} {:?}",
                if gpu.device_indices.is_empty() {
                    "unknown".to_string()
                } else {
                    gpu.device_indices
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                },
                gpu.device_names.join(", "),
                gpu.process_type
            ));
        }
    });
}

fn draw_children_card(
    ui: &mut egui::Ui,
    app: &WatcherApp,
    process: &ProcessInfo,
    action: &mut DetailAction,
) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.strong("Child processes");
        if process.children.is_empty() {
            ui.label("No child processes in the loaded snapshot.");
            return;
        }

        let mut rows = Vec::new();
        let mut visited = HashSet::new();
        collect_child_rows(app, process.pid, 0, &mut visited, &mut rows);
        for row in rows.iter().take(60) {
            ui.horizontal(|ui| {
                ui.add_space(row.depth as f32 * 16.0);
                if ui
                    .selectable_label(
                        false,
                        format!(
                            "PID {:>6}  {:<28} RAM {:>8} MB  VRAM {:>8} MB",
                            row.pid, row.name, row.ram_mb, row.vram_mb
                        ),
                    )
                    .clicked()
                {
                    *action = DetailAction::Select(row.pid);
                }
            });
        }
        if rows.len() > 60 {
            ui.label(format!("{} more child rows omitted.", rows.len() - 60));
        }
    });
}

struct ChildRow {
    depth: usize,
    pid: u32,
    name: String,
    ram_mb: String,
    vram_mb: String,
}

fn collect_child_rows(
    app: &WatcherApp,
    pid: u32,
    depth: usize,
    visited: &mut HashSet<u32>,
    rows: &mut Vec<ChildRow>,
) {
    if !visited.insert(pid) {
        return;
    }
    let Some(process) = app.index_of(pid).map(|i| &app.processes()[i]) else {
        return;
    };
    for &child_pid in &process.children {
        if let Some(child) = app.index_of(child_pid).map(|i| &app.processes()[i]) {
            rows.push(ChildRow {
                depth,
                pid: child.pid,
                name: child.name.clone(),
                ram_mb: formatter::bytes_to_mb_text(child.ram_bytes),
                vram_mb: formatter::optional_bytes_to_mb_text(child.vram_bytes()),
            });
        }
        collect_child_rows(app, child_pid, depth + 1, visited, rows);
    }
}

fn metric(ui: &mut egui::Ui, label: &str, value: String) {
    ui.separator();
    ui.label(label);
    ui.monospace(value);
}
