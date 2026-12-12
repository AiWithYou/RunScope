use crate::app::WatcherApp;
use crate::model::{ProcessInfo, ProcessScope, SortPreset};
use crate::services::formatter;
use crate::settings::TableView;

use super::theme;
use crate::app::{VisibleProcessStats, VisibleProcessView};
use egui::{Align2, Color32, FontId, Rect, Ui};

pub(super) const ROW_HEIGHT: f32 = 31.0;
const PAD: f32 = 9.0;

#[derive(Clone, Copy)]
enum Column {
    Name,
    Pid,
    Scope,
    Ram,
    Vram,
    Web,
    Age,
    ParentPid,
    Parent,
    Path,
    Command,
}

impl Column {
    fn title(self) -> &'static str {
        match self {
            Self::Name => "Process Name",
            Self::Pid => "PID",
            Self::Scope => "Scope",
            Self::Ram => "RAM MB",
            Self::Vram => "VRAM MB",
            Self::Web => "Local Web",
            Self::Age => "Age",
            Self::ParentPid => "Parent PID",
            Self::Parent => "Parent Name",
            Self::Path => "Executable Path",
            Self::Command => "Command Line",
        }
    }

    fn sorts(self) -> Option<(SortPreset, SortPreset)> {
        use SortPreset::*;
        match self {
            Self::Name => Some((NameAsc, NameDesc)),
            Self::Pid => Some((PidAsc, PidDesc)),
            Self::Ram => Some((RamDesc, RamAsc)),
            Self::Vram => Some((VramDesc, VramAsc)),
            Self::Age => Some((AgeNewest, AgeOldest)),
            _ => None,
        }
    }

    fn header(self, sort: SortPreset) -> (String, bool) {
        if matches!(
            (self, sort),
            (Self::Ram, SortPreset::RamGrowth) | (Self::Vram, SortPreset::VramGrowth)
        ) {
            return (format!("Δ {} ▼", self.title()), true);
        }
        if self.sorts().is_some_and(|(a, b)| sort == a || sort == b) {
            let ascending = matches!(
                sort,
                SortPreset::PidAsc
                    | SortPreset::NameAsc
                    | SortPreset::AgeNewest
                    | SortPreset::RamAsc
                    | SortPreset::VramAsc
            );
            (
                format!("{} {}", self.title(), if ascending { "▲" } else { "▼" }),
                true,
            )
        } else {
            (self.title().into(), false)
        }
    }
}

/// Header hit testing and data cells share the same layout at every scroll offset.
struct Columns {
    widths: [(Column, f32); 11],
    advanced: bool,
    width: f32,
}

impl Columns {
    fn new(available: f32, advanced: bool) -> Self {
        use Column::*;
        let compact = if advanced {
            1150.0
        } else {
            available.max(860.0)
        };
        let extra = (compact - 860.0).min(580.0);
        let memory = 136.0 + extra * 0.16;
        let web = 166.0 + extra * 0.2;
        let name = compact - 72.0 - 116.0 - memory * 2.0 - web - 98.0;
        let widths = [
            (Name, name),
            (Pid, 72.0),
            (Scope, 116.0),
            (Ram, memory),
            (Vram, memory),
            (Web, web),
            (Age, 98.0),
            (ParentPid, 100.0),
            (Parent, 190.0),
            (Path, 380.0),
            (Command, 520.0),
        ];
        let width = if advanced {
            widths
                .iter()
                .map(|(_, width)| width)
                .sum::<f32>()
                .max(available)
        } else {
            compact
        };
        Self {
            widths,
            advanced,
            width,
        }
    }

    fn cells(&self, row: Rect) -> impl Iterator<Item = (Column, Rect)> + '_ {
        let mut x = row.left();
        self.widths
            .iter()
            .take(if self.advanced { 11 } else { 7 })
            .map(move |&(column, width)| {
                let cell =
                    Rect::from_min_size(egui::pos2(x, row.top()), egui::vec2(width, row.height()));
                x += width;
                (column, cell)
            })
    }
}

enum TableAction {
    CopyCwd(u32),
    Opened(String),
    Close(u32),
    Kill(u32),
    KillTree(u32),
}

pub fn draw(
    ui: &mut egui::Ui,
    app: &mut WatcherApp,
    max_height: f32,
    view: &VisibleProcessView,
    now: std::time::SystemTime,
) {
    let advanced = app.settings.table_view == TableView::Advanced;
    let rows = &view.indices;
    let columns = Columns::new(ui.available_width(), advanced);
    let mut selected_pid = app.selected_pid.filter(|pid| {
        app.index_of(*pid)
            .is_some_and(|i| rows.binary_search(&i).is_ok())
    });
    let mut table_action = None;
    let scroll_request = app.take_table_scroll_request();
    let id = ui.make_persistent_id(egui::Id::new("process_table_scroll"));
    let offset = egui::scroll_area::State::load(ui.ctx(), id)
        .unwrap_or_default()
        .offset;
    let requested_sort = draw_header(
        ui,
        &columns,
        app.sort,
        if advanced { offset.x } else { 0.0 },
    );
    let body_height = (max_height - ROW_HEIGHT - ui.spacing().item_spacing.y)
        .max(0.0)
        .min(ui.available_height());

    let mut area = egui::ScrollArea::new([advanced, true])
        .id_source("process_table_scroll")
        .max_height(body_height)
        .auto_shrink([false, false]);
    if !advanced {
        area = area.horizontal_scroll_offset(0.0);
    }
    if let Some(row) = scroll_request {
        let top = row as f32 * (ROW_HEIGHT + ui.spacing().item_spacing.y);
        let bottom = top + ROW_HEIGHT;
        if top < offset.y {
            area = area.vertical_scroll_offset(top);
        } else if bottom > offset.y + body_height {
            area = area.vertical_scroll_offset((bottom - body_height).max(0.0));
        }
    }
    let output = area.show_rows(ui, ROW_HEIGHT, rows.len(), |ui, visible_rows| {
        ui.set_min_width(columns.width);
        for row in visible_rows {
            let process = &app.processes()[rows[row]];
            let selected = selected_pid == Some(process.pid);
            draw_process_row(
                ui,
                process,
                row,
                RowDisplay {
                    selected,
                    columns: &columns,
                    stats: view.stats,
                    now,
                },
                &mut selected_pid,
                &mut table_action,
            );
        }
    });
    if output.state.offset.x != offset.x {
        ui.ctx().request_repaint();
    }

    app.selected_pid = selected_pid;
    if let Some(sort) = requested_sort {
        app.set_sort(sort);
    }
    if let Some(action) = table_action {
        match action {
            TableAction::Opened(url) => app.status = format!("Opened {url}"),
            TableAction::CopyCwd(pid) => {
                app.ensure_cwd(pid);
                if let Some(cwd) = app
                    .index_of(pid)
                    .and_then(|i| app.processes()[i].cwd.as_ref())
                {
                    ui.ctx().copy_text(cwd.clone());
                    app.status = "Copied working directory.".into();
                } else {
                    app.status = "Working directory unavailable.".into();
                }
            }
            TableAction::Close(pid) => {
                app.selected_pid = Some(pid);
                app.request_close_selected();
            }
            TableAction::Kill(pid) => {
                app.selected_pid = Some(pid);
                app.request_kill_selected();
            }
            TableAction::KillTree(pid) => {
                app.selected_pid = Some(pid);
                app.request_kill_tree_selected();
            }
        }
    }
}

fn draw_header(
    ui: &mut Ui,
    columns: &Columns,
    sort: SortPreset,
    offset: f32,
) -> Option<SortPreset> {
    let (row, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), ROW_HEIGHT),
        egui::Sense::hover(),
    );
    ui.painter()
        .rect_filled(row, 0.0, ui.visuals().extreme_bg_color);
    ui.painter()
        .hline(row.x_range(), row.bottom(), ui.visuals().window_stroke);
    let mut requested = None;
    for (i, (column, cell)) in columns
        .cells(row.translate(egui::vec2(-offset, 0.0)))
        .enumerate()
    {
        if !ui.is_rect_visible(cell) {
            continue;
        }
        let (text, active) = column.header(sort);
        if let Some((first, second)) = column.sorts() {
            let response = ui
                .interact(cell, ui.id().with(("column", i)), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if response.hovered() {
                ui.painter()
                    .rect_filled(cell, 0.0, ui.visuals().widgets.hovered.bg_fill);
            }
            if response.clicked() {
                requested = Some(if sort == first { second } else { first });
            }
        }
        let right = matches!(
            column,
            Column::Pid | Column::Ram | Column::Vram | Column::ParentPid
        );
        let color = if active {
            ui.visuals().hyperlink_color
        } else {
            theme::muted(ui)
        };
        paint_text(
            ui,
            cell,
            &text,
            right,
            color,
            egui::TextStyle::Button.resolve(ui.style()),
        );
        if active {
            ui.painter().hline(
                cell.x_range(),
                cell.bottom() - 1.0,
                egui::Stroke::new(2.0_f32, color),
            );
        }
    }
    requested
}

struct RowDisplay<'a> {
    selected: bool,
    columns: &'a Columns,
    stats: VisibleProcessStats,
    now: std::time::SystemTime,
}

fn draw_process_row(
    ui: &mut Ui,
    process: &ProcessInfo,
    row: usize,
    display: RowDisplay<'_>,
    selected_pid: &mut Option<u32>,
    table_action: &mut Option<TableAction>,
) {
    let RowDisplay {
        selected,
        columns,
        stats,
        now,
    } = display;
    // A context menu must follow the process, not its old position in the list.
    let (_, rect) = ui.allocate_space(egui::vec2(columns.width, ROW_HEIGHT));
    let response = ui.interact(
        rect,
        ui.id()
            .with((process.pid, process.start_time, &process.name)),
        egui::Sense::click(),
    );
    let v = ui.visuals();
    let row_fill = if selected {
        v.selection.bg_fill
    } else if response.hovered() {
        v.widgets.hovered.bg_fill
    } else if row.is_multiple_of(2) {
        v.panel_fill
    } else {
        v.faint_bg_color
    };
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect_filled(rect, 0.0, row_fill);
    if selected {
        painter.rect_filled(
            Rect::from_min_size(rect.min, egui::vec2(3.0, rect.height())),
            0.0,
            v.hyperlink_color,
        );
    }
    let body = egui::TextStyle::Body.resolve(ui.style());
    let mono = egui::TextStyle::Monospace.resolve(ui.style());
    let ink = v.text_color();
    let muted = theme::muted(ui);
    let local_web_url = process.primary_local_web_url();
    let mut hovered_local_web = false;
    for (column, cell) in columns.cells(rect) {
        if !ui.is_rect_visible(cell) {
            continue;
        }
        match column {
            Column::Name => {
                let mut name = cell;
                if process.snapshot_state == crate::model::SnapshotState::New {
                    name.max.x -= 45.0;
                    let mut tag = cell;
                    tag.min.x = name.right();
                    paint_text(
                        ui,
                        tag,
                        "New",
                        true,
                        theme::teal(ui),
                        FontId::proportional(12.0),
                    );
                }
                name.min.x += 5.0;
                paint_text(
                    ui,
                    name,
                    &process.name,
                    false,
                    ink,
                    egui::TextStyle::Button.resolve(ui.style()),
                );
            }
            Column::Pid => paint_text(
                ui,
                cell,
                &process.pid.to_string(),
                true,
                muted,
                mono.clone(),
            ),
            Column::Scope => paint_scope_badge(ui, cell, process.scope, selected),
            Column::Ram => memory_cell(
                ui,
                cell,
                Some(process.ram_bytes),
                process.ram_delta_bytes,
                stats.max_ram,
                v.hyperlink_color,
            ),
            Column::Vram => memory_cell(
                ui,
                cell,
                process.vram_bytes(),
                process.vram_delta_bytes,
                stats.max_vram,
                theme::teal(ui),
            ),
            Column::Web => {
                if local_web_url.is_some() {
                    hovered_local_web = response.hover_pos().is_some_and(|p| cell.contains(p));
                    paint_text(
                        ui,
                        cell,
                        &process.local_web_table_text(),
                        false,
                        v.hyperlink_color,
                        body.clone(),
                    );
                }
            }
            Column::Age => paint_text(
                ui,
                cell,
                &formatter::age_text_at(process.start_time, now),
                false,
                muted,
                mono.clone(),
            ),
            Column::ParentPid => {
                if let Some(pid) = process.parent_pid {
                    paint_text(ui, cell, &pid.to_string(), true, muted, mono.clone());
                }
            }
            Column::Parent => paint_text(
                ui,
                cell,
                process.parent_name.as_deref().unwrap_or_default(),
                false,
                ink,
                body.clone(),
            ),
            Column::Path => paint_text(
                ui,
                cell,
                process.exe_path.as_deref().unwrap_or_default(),
                false,
                ink,
                mono.clone(),
            ),
            Column::Command => paint_text(
                ui,
                cell,
                process.command_line.as_deref().unwrap_or_default(),
                false,
                ink,
                mono.clone(),
            ),
        }
    }

    let response = if hovered_local_web && local_web_url.is_some() {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_ui(|ui| {
                ui.label(process.local_web_summary());
            })
    } else if response.hovered() {
        response.on_hover_text(format!(
            "{}  ·  PID {}  ·  {}\nRAM {} MB\nVRAM {} (MB)",
            process.name,
            process.pid,
            process.snapshot_state,
            formatter::bytes_with_delta_mb_text(process.ram_bytes, process.ram_delta_bytes),
            formatter::optional_bytes_with_delta_mb_text(
                process.vram_bytes(),
                process.vram_delta_bytes
            )
        ))
    } else {
        response
    };

    if response.double_clicked() {
        *selected_pid = Some(process.pid);
        if let Some(url) = local_web_url {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            *table_action = Some(TableAction::Opened(url.to_string()));
        }
    } else if response.clicked() {
        *selected_pid = Some(process.pid);
        if hovered_local_web {
            if let Some(url) = local_web_url {
                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                *table_action = Some(TableAction::Opened(url.to_string()));
            }
        }
    }
    attach_context_menu(response, process, table_action);
}

fn memory_cell(
    ui: &Ui,
    cell: Rect,
    bytes: Option<u64>,
    delta: Option<i64>,
    max: u64,
    color: Color32,
) {
    let Some(bytes) = bytes else {
        paint_text(
            ui,
            cell,
            "N/A",
            true,
            theme::muted(ui),
            FontId::monospace(13.0),
        );
        return;
    };
    // Each column is scaled to its own largest visible value, not system capacity.
    if bytes > 0 && max > 0 {
        let right = cell.right() - PAD;
        let width = (cell.width() - 2.0 * PAD) * (bytes as f32 / max as f32);
        if width >= 1.0 {
            ui.painter().hline(
                right - width..=right,
                cell.bottom() - 2.0,
                egui::Stroke::new(2.0_f32, color.gamma_multiply(0.6)),
            );
        }
    }
    if let Some(change) = delta.filter(|d| *d != 0) {
        let mut left = cell;
        let mut right = cell;
        left.max.x = cell.right() - 65.0;
        right.min.x = left.right() - PAD;
        let change_color = if change > 0 {
            ui.visuals().warn_fg_color
        } else {
            theme::teal(ui)
        };
        paint_text(
            ui,
            left,
            &formatter::optional_delta_mb_text(Some(change)),
            true,
            change_color,
            FontId::monospace(12.5),
        );
        paint_text(
            ui,
            right,
            &formatter::bytes_to_mb_text(bytes),
            true,
            ui.visuals().text_color(),
            FontId::monospace(14.0),
        );
    } else {
        paint_text(
            ui,
            cell,
            &formatter::bytes_to_mb_text(bytes),
            true,
            ui.visuals().text_color(),
            FontId::monospace(14.0),
        );
    }
}

fn paint_text(ui: &Ui, rect: Rect, text: &str, right: bool, color: Color32, font: FontId) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, color);
    job.wrap.max_width = (rect.width() - PAD * 2.0).max(1.0);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let galley = ui.painter().layout_job(job);
    let anchor = if right {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    let pos = if right {
        rect.right_center() - egui::vec2(PAD, 0.0)
    } else {
        rect.left_center() + egui::vec2(PAD, 0.0)
    };
    let origin = anchor.anchor_size(pos, galley.size()).min;
    ui.painter()
        .with_clip_rect(rect.intersect(ui.clip_rect()))
        .galley(origin, galley, color);
}

fn paint_scope_badge(ui: &egui::Ui, rect: egui::Rect, scope: ProcessScope, selected: bool) {
    let (fill, stroke, text_color) = scope_badge_style(scope, selected, ui.visuals().dark_mode);
    let label = scope.as_str();
    let badge_width = ((label.chars().count() as f32 * 7.0) + 18.0).min(rect.width() - 12.0);
    let badge_rect = egui::Rect::from_min_size(
        egui::pos2(rect.left() + PAD, rect.top() + 5.0),
        egui::vec2(badge_width.max(44.0), ROW_HEIGHT - 10.0),
    );
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    painter.rect(badge_rect, 4.0, fill, stroke);
    painter.text(
        badge_rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::TextStyle::Small.resolve(ui.style()),
        text_color,
    );
}

fn scope_badge_style(
    scope: ProcessScope,
    selected: bool,
    dark: bool,
) -> (egui::Color32, egui::Stroke, egui::Color32) {
    let (fill, text) = match scope {
        ProcessScope::CodexGpu => (
            egui::Color32::from_rgb(211, 232, 245),
            egui::Color32::from_rgb(28, 73, 101),
        ),
        ProcessScope::CodexTerminal => (
            egui::Color32::from_rgb(229, 224, 246),
            egui::Color32::from_rgb(66, 55, 112),
        ),
        ProcessScope::Python => (
            egui::Color32::from_rgb(219, 239, 222),
            egui::Color32::from_rgb(48, 91, 55),
        ),
        ProcessScope::GpuActive => (
            egui::Color32::from_rgb(218, 238, 240),
            egui::Color32::from_rgb(42, 91, 94),
        ),
        ProcessScope::Protected => (
            egui::Color32::from_rgb(242, 224, 224),
            egui::Color32::from_rgb(111, 44, 44),
        ),
        ProcessScope::Normal => (
            egui::Color32::from_rgb(232, 234, 236),
            egui::Color32::from_rgb(72, 76, 80),
        ),
    };
    let (fill, text) = if dark { (text, fill) } else { (fill, text) };
    let stroke = if selected {
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(80, 120, 150))
    } else {
        egui::Stroke::new(1.0_f32, fill)
    };
    (fill, stroke, text)
}

fn attach_context_menu(
    response: egui::Response,
    process: &ProcessInfo,
    table_action: &mut Option<TableAction>,
) {
    response.context_menu(|ui| {
        draw_process_context_menu(ui, process, table_action);
    });
}

fn draw_process_context_menu(
    ui: &mut egui::Ui,
    process: &ProcessInfo,
    table_action: &mut Option<TableAction>,
) {
    if let Some(url) = process.primary_local_web_url() {
        if ui.button("Open Local Web").clicked() {
            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
            *table_action = Some(TableAction::Opened(url.to_string()));
            ui.close_menu();
        }
        if ui.button("Copy URL").clicked() {
            ui.ctx().copy_text(url.to_string());
            ui.close_menu();
        }
        if process.local_web_port_count() > 1 && ui.button("Copy All URLs").clicked() {
            ui.ctx().copy_text(process.local_web_summary());
            ui.close_menu();
        }
    } else {
        ui.add_enabled(false, egui::Button::new("Open Local Web"));
        ui.add_enabled(false, egui::Button::new("Copy URL"));
    }

    ui.separator();
    if ui.button("Copy PID").clicked() {
        ui.ctx().copy_text(process.pid.to_string());
        ui.close_menu();
    }
    if ui.button("Copy Process Name").clicked() {
        ui.ctx().copy_text(process.name.clone());
        ui.close_menu();
    }
    if let Some(path) = &process.exe_path {
        if ui.button("Copy Path").clicked() {
            ui.ctx().copy_text(path.clone());
            ui.close_menu();
        }
    } else {
        ui.add_enabled(false, egui::Button::new("Copy Path"));
    }
    if let Some(command_line) = &process.command_line {
        if ui.button("Copy Command Line").clicked() {
            ui.ctx().copy_text(command_line.clone());
            ui.close_menu();
        }
    } else {
        ui.add_enabled(false, egui::Button::new("Copy Command Line"));
    }
    if ui
        .add_enabled(
            !process.cwd_queried || process.cwd.is_some(),
            egui::Button::new("Copy CWD"),
        )
        .clicked()
    {
        *table_action = Some(TableAction::CopyCwd(process.pid));
        ui.close_menu();
    }
    ui.separator();
    if process.protected {
        ui.add_enabled(false, egui::Button::new("Close"));
        ui.add_enabled(false, egui::Button::new("Kill"));
        ui.add_enabled(false, egui::Button::new("Kill Tree"));
    } else {
        if ui.button("Close").clicked() {
            *table_action = Some(TableAction::Close(process.pid));
            ui.close_menu();
        }
        if ui.button("Kill").clicked() {
            *table_action = Some(TableAction::Kill(process.pid));
            ui.close_menu();
        }
        if ui.button("Kill Tree").clicked() {
            *table_action = Some(TableAction::KillTree(process.pid));
            ui.close_menu();
        }
    }
}
