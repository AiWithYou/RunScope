use crate::app::{PendingAction, WatcherApp};
use crate::services::formatter;

pub mod detail_panel;
pub mod process_table;
pub mod settings_panel;
pub mod theme;
mod toolbar;

const MIN_DETAIL_PANEL_HEIGHT: f32 = 120.0;
const MAX_DETAIL_PANEL_HEIGHT: f32 = 520.0;
const MIN_PROCESS_TABLE_HEIGHT: f32 = 160.0;
const SPLITTER_HEIGHT: f32 = 8.0;

pub fn draw(
    ctx: &egui::Context,
    app: &mut WatcherApp,
    recorder_open: &mut bool,
    recording: bool,
    stop: &mut bool,
) {
    let blocked = app.show_settings || *recorder_open || app.pending_action.is_some();
    let frame = egui::Frame::none().fill(ctx.style().visuals.panel_fill);
    egui::TopBottomPanel::top("toolbar")
        .frame(frame.inner_margin(egui::Margin::symmetric(14.0, 9.0)))
        .show(ctx, |ui| {
            if blocked {
                ui.disable();
            }
            toolbar::draw(ui, app, recorder_open, recording, stop);
        });
    egui::TopBottomPanel::bottom("status")
        .frame(
            frame
                .inner_margin(egui::Margin::symmetric(14.0, 3.0))
                .fill(ctx.style().visuals.extreme_bg_color),
        )
        .show(ctx, |ui| {
            if blocked {
                ui.disable();
            }
            toolbar::status(ui, app);
        });
    egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
        if blocked {
            ui.disable();
        }
        let view = app.visible_process_view();
        if view.indices.is_empty() {
            app.selected_pid = None;
            toolbar::empty(ui, app);
        } else {
            draw_process_split(ui, ctx, app, &view);
        }
    });

    draw_pending_dialog(ctx, app);
    settings_panel::draw(ctx, app);
}

fn draw_process_split(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    app: &mut WatcherApp,
    view: &crate::app::VisibleProcessView,
) {
    let now = std::time::SystemTime::now();
    let available_width = ui.available_width();
    let available_height = ui.available_height();
    if available_width <= 0.0 || available_height <= 0.0 {
        return;
    }
    let full_bottom = ui.cursor().min.y + available_height;

    let selected = app.selected_process().is_some();
    if !selected {
        app.selected_pid = None;
    }
    // Horizontal separators and scroll offsets account for their exact allocated heights.
    ui.spacing_mut().item_spacing.y = 0.0;
    let detail_height = clamped_detail_panel_height(app.detail_panel_height, available_height);
    let table_height = if selected {
        table_height_for(available_height, detail_height)
    } else {
        available_height
    };

    let (table_rect, _) = ui.allocate_exact_size(
        egui::vec2(available_width, table_height),
        egui::Sense::hover(),
    );
    let mut table_ui = ui.child_ui(table_rect, egui::Layout::top_down(egui::Align::LEFT), None);
    table_ui.set_clip_rect(table_rect);
    process_table::draw(&mut table_ui, app, table_rect.height(), view, now);
    if !selected {
        if let Some(pid) = app.selected_pid {
            app.select_pid(pid);
            ctx.request_repaint();
        }
        return;
    }

    let (splitter_rect, resize_response) = ui.allocate_exact_size(
        egui::vec2(available_width, SPLITTER_HEIGHT),
        egui::Sense::drag(),
    );
    draw_splitter(ui, splitter_rect, &resize_response);

    if resize_response.hovered() || resize_response.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if resize_response.dragged() {
        if let Some(pointer) = resize_response.interact_pointer_pos() {
            let requested = full_bottom - pointer.y - SPLITTER_HEIGHT * 0.5;
            app.detail_panel_height = clamped_detail_panel_height(requested, available_height);
            ctx.request_repaint();
        }
    }

    let (detail_rect, _) = ui.allocate_exact_size(
        egui::vec2(available_width, detail_height),
        egui::Sense::hover(),
    );
    let mut detail_ui = ui.child_ui(detail_rect, egui::Layout::top_down(egui::Align::LEFT), None);
    detail_ui.set_clip_rect(detail_rect);
    detail_ui.spacing_mut().item_spacing.y = 5.0;
    detail_panel::draw(&mut detail_ui, ctx, app, now);
}

fn clamped_detail_panel_height(requested: f32, full_height: f32) -> f32 {
    let usable_height = (full_height - SPLITTER_HEIGHT).max(0.0);
    if usable_height <= MIN_PROCESS_TABLE_HEIGHT {
        return (usable_height * 0.4).max(0.0);
    }

    let max_detail = (usable_height - MIN_PROCESS_TABLE_HEIGHT).min(MAX_DETAIL_PANEL_HEIGHT);
    let min_detail = MIN_DETAIL_PANEL_HEIGHT.min(max_detail);
    let requested = if requested > 0.0 {
        requested
    } else {
        // Until the user drags the splitter, reserve space for whole process rows.
        let target = if full_height < 430.0 { 140.0 } else { 166.0 };
        let row = process_table::ROW_HEIGHT;
        usable_height - ((usable_height - target) / row).round() * row
    };
    requested.clamp(min_detail, max_detail)
}

fn table_height_for(full_height: f32, detail_height: f32) -> f32 {
    (full_height - detail_height - SPLITTER_HEIGHT).max(0.0)
}

fn draw_splitter(ui: &mut egui::Ui, rect: egui::Rect, response: &egui::Response) {
    let visuals = ui.visuals();
    let fill = visuals.extreme_bg_color;
    let stroke = if response.hovered() || response.dragged() {
        visuals.widgets.hovered.fg_stroke
    } else {
        visuals.widgets.noninteractive.bg_stroke
    };
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, fill);
    painter.line_segment(
        [
            egui::pos2(rect.left(), rect.center().y),
            egui::pos2(rect.right(), rect.center().y),
        ],
        stroke,
    );
}

fn draw_pending_dialog(ctx: &egui::Context, app: &mut WatcherApp) {
    let Some(action) = app.pending_action.clone() else {
        return;
    };

    let (title, confirm_label, description, targets) = match &action {
        PendingAction::Close { targets } => (
            "Close process",
            "Close",
            "The selected process will be asked to close.",
            targets,
        ),
        PendingAction::Kill { targets } => (
            "Kill process",
            "Kill",
            "The selected process will be terminated.",
            targets,
        ),
        PendingAction::KillTree { targets } => (
            "Kill process tree",
            "Kill Tree",
            "These processes will be terminated.",
            targets,
        ),
    };

    let screen_rect = ctx.screen_rect();
    egui::Area::new(egui::Id::new("pending_action_backdrop"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen_rect.min)
        .show(ctx, |ui| {
            let (rect, _) =
                ui.allocate_exact_size(screen_rect.size(), egui::Sense::click_and_drag());
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(96));
        });

    egui::Window::new(title)
        .order(egui::Order::Foreground)
        .collapsible(false)
        .resizable(true)
        .default_width(670.0)
        .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
        .show(ctx, |ui| {
            ui.label(description);
            let ram_total = targets.iter().fold(0_u64, |total, process| {
                total.saturating_add(process.ram_bytes)
            });
            let vram_total = targets
                .iter()
                .filter_map(|p| p.vram_bytes())
                .reduce(u64::saturating_add);
            let endpoint_count = targets
                .iter()
                .map(|process| process.local_endpoints.len())
                .sum::<usize>();
            ui.horizontal_wrapped(|ui| {
                ui.strong(format!("{} target(s)", targets.len()));
                ui.separator();
                ui.label(format!(
                    "Snapshot RAM {}",
                    formatter::bytes_to_compact_text(ram_total)
                ));
                ui.separator();
                ui.label(format!(
                    "Known VRAM {}",
                    vram_total
                        .map(formatter::bytes_to_compact_text)
                        .unwrap_or_else(|| "N/A".into())
                ));
                ui.separator();
                ui.label(format!("Local Web {endpoint_count}"));
            })
            .response
            .on_hover_text(
                "Snapshot totals are informational; actual reclaimed memory can differ.",
            );
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .show(ui, |ui| {
                    for process in targets {
                        let local_web = process.local_web_summary();
                        ui.monospace(format!(
                            "PID {:>6}  {:<28} RAM {:>8} MB  VRAM {:>8} MB  {}",
                            process.pid,
                            process.name,
                            formatter::bytes_to_mb_text(process.ram_bytes),
                            formatter::optional_bytes_to_mb_text(process.vram_bytes()),
                            local_web
                        ));
                    }
                });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    app.cancel_pending_action();
                }
                if ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(confirm_label)
                                .color(egui::Color32::WHITE)
                                .strong(),
                        )
                        .fill(egui::Color32::from_rgb(145, 40, 40)),
                    )
                    .clicked()
                {
                    app.confirm_pending_action(ctx);
                }
            });
        });
}
