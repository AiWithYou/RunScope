use super::theme;
use crate::app::WatcherApp;
use crate::model::ProcessInfo;
use crate::services::formatter;
use egui::{Button, RichText, Ui};
use std::collections::HashSet;

#[derive(Default)]
enum DetailAction {
    #[default]
    None,
    Deselect,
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
    egui::Frame::none()
        .inner_margin(egui::Margin::symmetric(14.0, 5.0))
        .show(ui, |ui| {
            draw_header(ui, process, &mut action);
            egui::ScrollArea::vertical()
                .id_source(("process_details", process.pid, process.start_time))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 19.0;
                    draw_summary(ui, app, process, now, &mut action);
                    draw_fields(ui, process);
                    if !process.local_endpoints.is_empty() {
                        draw_local_web(ui, ctx, process, &mut action);
                    }
                    if !process.children.is_empty() {
                        draw_children(ui, app, process, &mut action);
                    }
                });
        });
    match action {
        DetailAction::None => {}
        DetailAction::Deselect => app.selected_pid = None,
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

fn draw_header(ui: &mut Ui, process: &ProcessInfo, action: &mut DetailAction) {
    ui.horizontal(|ui| {
        let title = RichText::new(&process.name).heading().size(17.0);
        let max_width = (ui.available_width() - 510.0).max(200.0);
        ui.allocate_ui(egui::vec2((max_width - 100.0).min(340.0), 26.0), |ui| {
            ui.add(egui::Label::new(title).truncate())
                .on_hover_text(&process.name);
        });
        ui.colored_label(theme::muted(ui), format!("PID {}", process.pid));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button("Deselect")
                .on_hover_text("Hide process details (Esc)")
                .clicked()
            {
                *action = DetailAction::Deselect;
            }
            ui.separator();
            ui.add_enabled_ui(!process.protected, |ui| {
                ui.menu_button(
                    RichText::new("End process").color(ui.visuals().error_fg_color),
                    |ui| {
                        for (label, next) in [
                            ("Close...", DetailAction::Close),
                            ("Kill...", DetailAction::Kill),
                            ("Kill Tree...", DetailAction::KillTree),
                        ] {
                            if ui.button(label).clicked() {
                                *action = next;
                                ui.close_menu();
                            }
                        }
                    },
                );
            });
            ui.menu_button("Copy", |ui| {
                let pid = process.pid.to_string();
                for (label, text) in [
                    ("PID", Some(pid.as_str())),
                    ("Name", Some(process.name.as_str())),
                    ("Path", process.exe_path.as_deref()),
                    ("Command line", process.command_line.as_deref()),
                    ("CWD", process.cwd.as_deref()),
                ] {
                    if ui.add_enabled(text.is_some(), Button::new(label)).clicked() {
                        ui.ctx().copy_text(text.unwrap_or_default().to_owned());
                        *action = DetailAction::Status("Copied to clipboard.");
                        ui.close_menu();
                    }
                }
                ui.separator();
                if ui.button("Summary").clicked() {
                    *action = DetailAction::CopySummary;
                    ui.close_menu();
                }
                if ui.button("JSON").clicked() {
                    *action = DetailAction::CopyJson;
                    ui.close_menu();
                }
            });
            ui.menu_button("Open", |ui| {
                for (label, enabled, next) in [
                    (
                        "Show EXE in Explorer",
                        process.exe_path.is_some(),
                        DetailAction::Reveal,
                    ),
                    (
                        "Open EXE Folder",
                        process.exe_path.is_some(),
                        DetailAction::OpenFolder,
                    ),
                    ("Open CWD", process.cwd.is_some(), DetailAction::OpenCwd),
                ] {
                    if ui.add_enabled(enabled, Button::new(label)).clicked() {
                        *action = next;
                        ui.close_menu();
                    }
                }
            });
            if let Some(url) = process.primary_local_web_url() {
                if ui.button("Open Local Web").on_hover_text(url).clicked() {
                    *action = DetailAction::OpenWeb;
                }
            }
        });
    });
}

fn draw_summary(
    ui: &mut Ui,
    app: &WatcherApp,
    p: &ProcessInfo,
    now: std::time::SystemTime,
    action: &mut DetailAction,
) {
    ui.horizontal_wrapped(|ui| {
        let muted = theme::muted(ui);
        ui.colored_label(muted, "RAM");
        ui.monospace(format!(
            "{} MB",
            formatter::bytes_with_delta_mb_text(p.ram_bytes, p.ram_delta_bytes)
        ));
        ui.separator();
        ui.colored_label(muted, "VRAM");
        ui.monospace(
            p.vram_bytes()
                .map(|v| {
                    format!(
                        "{} MB",
                        formatter::bytes_with_delta_mb_text(v, p.vram_delta_bytes)
                    )
                })
                .unwrap_or_else(|| "N/A".into()),
        );
        ui.separator();
        ui.label(format!(
            "{}  ·  {}  ·  {}",
            p.scope,
            p.snapshot_state,
            formatter::age_text_at(p.start_time, now)
        ));
        if let Some(pid) = p.parent_pid {
            ui.separator();
            ui.colored_label(muted, "Parent");
            let label = format!("{} ({pid})", p.parent_name.as_deref().unwrap_or("PID"));
            if process_link(ui, app, pid, label) {
                *action = DetailAction::Select(pid);
            }
        }
        if p.protected {
            ui.colored_label(
                ui.visuals().error_fg_color,
                p.protection_reason.as_deref().unwrap_or("Protected"),
            );
        }
    });
}

fn process_link(ui: &mut Ui, app: &WatcherApp, pid: u32, label: String) -> bool {
    let visible = app
        .index_of(pid)
        .is_some_and(|i| app.visible_process_view().indices.binary_search(&i).is_ok());
    ui.add_enabled(visible, egui::Link::new(label))
        .on_disabled_hover_text("Outside the current results. Check the filters and snapshot.")
        .clicked()
}

fn draw_fields(ui: &mut Ui, p: &ProcessInfo) {
    egui::Grid::new("process_metadata")
        .spacing([16.0, 3.0])
        .max_col_width((ui.available_width() - 135.0).max(180.0))
        .show(ui, |ui| {
            for (label, text) in [
                ("Path", p.exe_path.as_deref()),
                ("CWD", p.cwd.as_deref()),
                ("Command", p.command_line.as_deref()),
            ] {
                ui.colored_label(theme::muted(ui), label);
                ui.add(
                    egui::Label::new(RichText::new(text.unwrap_or("N/A")).monospace())
                        .wrap()
                        .selectable(true),
                );
                ui.end_row();
            }
            ui.colored_label(theme::muted(ui), "Virtual memory");
            ui.horizontal_wrapped(|ui| {
                ui.monospace(format!(
                    "{} MB",
                    formatter::bytes_to_mb_text(p.virtual_memory_bytes)
                ));
                ui.separator();
                ui.colored_label(theme::muted(ui), "Detection");
                ui.label(format!(
                    "Python: {}    Codex/Claude: {}",
                    p.python_related, p.codex_related
                ));
            });
            ui.end_row();
            if let Some(gpu) = p.gpu.as_ref().filter(|g| {
                !g.device_indices.is_empty()
                    || !g.device_names.is_empty()
                    || g.process_type != crate::model::GpuProcessType::Unknown
            }) {
                let indices = gpu
                    .device_indices
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                ui.colored_label(theme::muted(ui), "GPU");
                ui.label(format!(
                    "Devices [{}] {} {:?}",
                    if indices.is_empty() {
                        "unknown"
                    } else {
                        &indices
                    },
                    gpu.device_names.join(", "),
                    gpu.process_type
                ));
                ui.end_row();
            }
        });
}

fn draw_local_web(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    process: &ProcessInfo,
    action: &mut DetailAction,
) {
    ui.separator();
    ui.vertical(|ui| {
        ui.strong("Local Web");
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

fn draw_children(
    ui: &mut egui::Ui,
    app: &WatcherApp,
    process: &ProcessInfo,
    action: &mut DetailAction,
) {
    ui.separator();
    ui.vertical(|ui| {
        ui.strong("Child processes");
        let mut rows = Vec::new();
        let mut visited = HashSet::new();
        collect_child_rows(app, process.pid, 0, &mut visited, &mut rows);
        for row in rows.iter().take(60) {
            ui.horizontal(|ui| {
                ui.add_space(row.depth as f32 * 16.0);
                if process_link(
                    ui,
                    app,
                    row.pid,
                    format!(
                        "PID {:>6}  {:<28} RAM {:>8} MB  VRAM {:>8} MB",
                        row.pid, row.name, row.ram_mb, row.vram_mb
                    ),
                ) {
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
