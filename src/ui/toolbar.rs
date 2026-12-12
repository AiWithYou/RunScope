use super::theme;
use crate::app::{QuickFilter, VisibleProcessStats, WatcherApp};
use crate::model::SortPreset;
use crate::services::formatter;
use crate::settings::TableView;
use egui::{Align, Button, ComboBox, Layout, RichText, Ui};

pub fn draw(
    ui: &mut Ui,
    app: &mut WatcherApp,
    recorder_open: &mut bool,
    recording: bool,
    stop: &mut bool,
) {
    let narrow = ui.available_width() < 1110.0;
    let loaded = app.last_updated.is_some();
    let ctx = ui.ctx().clone();
    ui.horizontal(|ui| {
        ui.heading("RunScope");
        ui.add_space(5.0);
        if loaded
            && ui
                .add_enabled(
                    !app.loading,
                    theme::primary(if app.loading {
                        "Loading..."
                    } else {
                        "Load / Reload"
                    }),
                )
                .on_hover_text("Collect a fresh snapshot (F5)")
                .clicked()
        {
            app.start_load(&ctx);
        }
        let mut auto = app.settings.auto_refresh_enabled();
        if ui
            .checkbox(&mut auto, if narrow { "Auto" } else { "Auto refresh" })
            .changed()
        {
            app.set_auto_refresh_enabled(auto);
        }
        let mut interval = app.settings.auto_refresh_interval_ms;
        ComboBox::from_id_source("refresh_interval")
            .width(55.0)
            .selected_text(format!("{}s", interval / 1000))
            .show_ui(ui, |ui| {
                for seconds in [2, 5, 10, 30, 60] {
                    ui.selectable_value(&mut interval, seconds * 1000, format!("{seconds}s"));
                }
            })
            .response
            .on_hover_text("Auto refresh interval");
        if interval != app.settings.auto_refresh_interval_ms {
            app.settings.auto_refresh_interval_ms = interval;
            app.save_settings_quietly();
        }
        if loaded {
            let pinned = app.comparison.is_pinned();
            if ui
                .add_enabled(
                    !app.loading,
                    Button::new(if pinned {
                        "Unpin baseline"
                    } else {
                        "Pin baseline"
                    })
                    .selected(pinned),
                )
                .on_hover_text(if pinned {
                    "Return to comparing the last two snapshots."
                } else {
                    "Compare future loads with this snapshot until you unpin it."
                })
                .clicked()
            {
                app.toggle_baseline();
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            menus(ui, app);
            ui.separator();
            if recording
                && ui
                    .button(RichText::new("Stop").color(ui.visuals().error_fg_color))
                    .clicked()
            {
                *stop = true;
            }
            let title = if recording {
                "Recording"
            } else {
                "Flight Recorder"
            };
            if ui.button(title).clicked() {
                *recorder_open = true;
            }
        });
    });
    if loaded
        || app.focus_search_requested
        || !app.search.is_empty()
        || ui.ctx().memory(|m| m.has_focus(search_id()))
    {
        ui.add_space(2.0);
        filters(ui, app, narrow);
    }
    if loaded {
        let stats = app.visible_process_stats();
        summary(ui, app, stats, narrow);
    }
}

fn menus(ui: &mut Ui, app: &mut WatcherApp) {
    let ctx = ui.ctx().clone();
    if ui.button("Settings").clicked() {
        app.open_settings_window();
    }
    ui.menu_button("Copy", |ui| {
        if ui.button("Visible table as TSV").clicked() {
            app.copy_visible_tsv(&ctx);
            ui.close_menu();
        }
        if ui.button("Visible PIDs").clicked() {
            app.copy_visible_pids(&ctx);
            ui.close_menu();
        }
        if ui
            .add_enabled(
                app.selected_process().is_some(),
                egui::Button::new("Selected as JSON"),
            )
            .clicked()
        {
            app.copy_selected_json(&ctx);
            ui.close_menu();
        }
        ui.separator();
        if ui.button("Diagnostics").clicked() {
            app.copy_diagnostics(&ctx);
            ui.close_menu();
        }
    });
    ui.menu_button("Help", |ui| {
        ui.strong("Keyboard");
        ui.monospace("F5 / Ctrl+R  Reload");
        ui.monospace("Ctrl+F       Focus search");
        ui.monospace("Up/Down      Move selection");
        ui.monospace("PageUp/Down  Move 10 rows");
        ui.monospace("Home/End     First/last row");
        ui.monospace("Enter        Open Local Web");
        ui.monospace("Ctrl+C       Copy summary");
        ui.monospace("Ctrl+Shift+C Copy visible TSV");
        ui.monospace("Delete       Review Kill");
        ui.monospace("Esc          Clear search, filters or selection");
        ui.separator();
        ui.strong("Memory bars");
        ui.label("Relative to the largest visible value in each column.");
        ui.separator();
        ui.strong("Search examples");
        ui.monospace("name:python -cmd:test");
        ui.monospace("port:7860 ram:>1024");
        ui.monospace("scope:gpu state:changed");
        ui.monospace("path:\"program files\"");
    });
}

fn search_id() -> egui::Id {
    egui::Id::new("runscope_search_text")
}

fn filters(ui: &mut Ui, app: &mut WatcherApp, narrow: bool) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 7.0;
        let reserved = if narrow { 688.0 } else { 904.0 };
        let width = (ui.available_width() - reserved).clamp(180.0, 520.0);
        let search = ui.add(egui::TextEdit::singleline(&mut app.search)
            .id(search_id()).desired_width(width)
            .margin(egui::Margin::symmetric(9.0, 5.0))
            .hint_text(if width > 265.0 { "Search name, PID, port or path    Ctrl+F" } else { "Search    Ctrl+F" }));
        if app.take_search_focus_request() { search.request_focus(); }
        if search.has_focus() && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            app.search.clear();
            search.surrender_focus();
        }
        search.on_hover_text("Combine terms with spaces. Use quotes for phrases and - to exclude. See Help for examples.");
        if ui.add_enabled(!app.search.is_empty(), Button::new("Clear").frame(false)).clicked() {
            app.search.clear();
        }
        ui.separator();
        quick_filter_button(ui, app, QuickFilter::All, "All");
        quick_filter_button(ui, app, QuickFilter::Python, "Python");
        quick_filter_button(ui, app, QuickFilter::GpuActive, "GPU Active");
        quick_filter_button(ui, app, QuickFilter::LocalWeb, "Local Web");
        if narrow {
            let extra = [app.settings.heavy_ram_only, app.settings.heavy_vram_only, app.settings.codex_related_only]
                .into_iter().filter(|active| *active).count();
            let label = if extra > 0 { format!("More ({extra})") } else { "More".into() };
            ui.menu_button(label, |ui| extra_filters(ui, app));
        } else {
            extra_filters(ui, app);
        }
        quick_filter_button(ui, app, QuickFilter::Changed, "New / Changed");
        let mut hide = !app.settings.show_system_processes;
        if ui.checkbox(&mut hide, "Hide protected").changed() {
            app.settings.show_system_processes = !hide;
            app.save_settings_quietly();
        }
    });
}

fn extra_filters(ui: &mut Ui, app: &mut WatcherApp) {
    quick_filter_button(ui, app, QuickFilter::CodexTerminal, "Codex/Claude");
    quick_filter_button(ui, app, QuickFilter::HeavyRam, "Heavy RAM");
    quick_filter_button(ui, app, QuickFilter::HeavyVram, "Heavy VRAM");
}

fn quick_filter_button(ui: &mut egui::Ui, app: &mut WatcherApp, filter: QuickFilter, label: &str) {
    if ui
        .selectable_label(app.quick_filter_active(filter), label)
        .clicked()
    {
        app.apply_quick_filter(filter);
    }
}

fn summary(ui: &mut Ui, app: &mut WatcherApp, stats: VisibleProcessStats, narrow: bool) {
    ui.horizontal(|ui| {
        let muted = theme::muted(ui);
        ui.label(
            RichText::new(format!(
                "{} / {} processes",
                stats.rows,
                app.processes().len()
            ))
            .color(muted),
        );
        ui.separator();
        ui.label(RichText::new("RAM").color(muted));
        ui.label(
            RichText::new(formatter::bytes_to_compact_text(stats.ram_bytes))
                .color(ui.visuals().hyperlink_color)
                .strong(),
        )
        .on_hover_text("Sum of visible working sets. Shared pages can count more than once.");
        ui.add_space(3.0);
        ui.label(RichText::new("VRAM").color(muted));
        let vram = if stats.known_vram_rows == 0 {
            "N/A".to_owned()
        } else {
            formatter::bytes_to_compact_text(stats.vram_bytes)
        };
        ui.label(RichText::new(vram).color(theme::teal(ui)).strong())
            .on_hover_text(format!(
                "Known VRAM for {} of {} visible processes.",
                stats.known_vram_rows, stats.rows
            ));
        if !narrow {
            ui.separator();
            ui.label(format!(
                "GPU {}    Web {}",
                stats.gpu_processes, stats.local_web_processes
            ));
        }
        if let Some(delta) = &app.comparison.summary {
            ui.separator();
            let label = format!(
                "{} new   {} changed   {} exited",
                delta.started,
                delta.changed,
                delta.exited.len()
            );
            ui.menu_button(label, |ui| {
                ui.set_width(500.0);
                ui.strong(if app.comparison.is_pinned() {
                    "All processes vs pinned baseline"
                } else {
                    "All processes vs previous snapshot"
                });
                ui.label(format!("Baseline captured {}.", age(delta.time)));
                ui.separator();
                if delta.exited.is_empty() {
                    ui.label("No processes disappeared.");
                    return;
                }
                ui.strong("Exited since baseline");
                ui.small("Values at the baseline, ordered by RAM. These rows are read-only.");
                egui::ScrollArea::vertical()
                    .max_height(230.0)
                    .show(ui, |ui| {
                        for &pid in &delta.exited {
                            if let Some(p) = app.comparison.exited(pid) {
                                ui.horizontal(|ui| {
                                    ui.monospace(format!(
                                        "{:>6}   RAM {:>8} MB   VRAM {:>8} MB",
                                        p.pid,
                                        formatter::bytes_to_mb_text(p.ram_bytes),
                                        formatter::optional_bytes_to_mb_text(p.vram_bytes)
                                    ));
                                    ui.add(egui::Label::new(&p.name).truncate());
                                });
                            }
                        }
                    });
            })
            .response
            .on_hover_text("All processes. Click to inspect exits and the comparison baseline.");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let mut view = app.settings.table_view;
            ComboBox::from_id_source("table_view")
                .selected_text(view.to_string())
                .width(104.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut view, TableView::Compact, "Compact");
                    ui.selectable_value(&mut view, TableView::Advanced, "Advanced");
                });
            if view != app.settings.table_view {
                app.set_table_view(view);
            }
            let mut sort = app.sort;
            ComboBox::from_id_source("sort_preset")
                .selected_text(sort.display_name())
                .width(153.0)
                .show_ui(ui, |ui| {
                    for preset in SortPreset::ALL {
                        ui.selectable_value(&mut sort, preset, preset.display_name());
                    }
                });
            if sort != app.sort {
                app.set_sort(sort);
            }
        });
    });
}

pub fn empty(ui: &mut Ui, app: &mut WatcherApp) {
    ui.add_space((ui.available_height() * 0.42 - 50.0).max(0.0));
    ui.vertical_centered(|ui| {
        if app.loading {
            ui.spinner();
            ui.heading("Collecting processes...");
        } else if app.last_updated.is_none() {
            ui.heading("Inspect running processes");
            ui.colored_label(
                theme::muted(ui),
                "Check RAM, VRAM and local servers in a single snapshot.",
            );
            ui.add_space(8.0);
            if ui.add(theme::primary("Load snapshot    F5")).clicked() {
                app.start_load(ui.ctx());
            }
        } else if app.settings.memory_changed_only && app.comparison.summary.is_none() {
            ui.heading("One more snapshot needed");
            ui.label("Reload to find new or changed processes.");
            if ui.button("Clear quick filters").clicked() {
                app.apply_quick_filter(QuickFilter::All);
            }
        } else {
            ui.heading("No matching processes");
            if (!app.search.is_empty() || app.has_active_quick_filters())
                && ui.button("Clear search and quick filters").clicked()
            {
                app.search.clear();
                app.apply_quick_filter(QuickFilter::All);
            }
        }
    });
}

pub fn status(ui: &mut Ui, app: &WatcherApp) {
    ui.horizontal(|ui| {
        if app.loading {
            ui.spinner();
        }
        if let Some(time) = app.last_updated {
            ui.colored_label(theme::muted(ui), format!("Updated {}", age(time)));
            ui.separator();
        }
        let width = if app.last_updated.is_some() {
            (ui.available_width() - 400.0).max(150.0)
        } else {
            ui.available_width()
        };
        ui.allocate_ui(egui::vec2(width, 23.0), |ui| {
            ui.add(egui::Label::new(&app.status).truncate())
                .on_hover_text(&app.status);
        });
        if app.last_updated.is_some() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let timing = app.timing_status.split(" (").next().unwrap_or_default();
                ui.colored_label(theme::muted(ui), timing)
                    .on_hover_text(&app.timing_status);
                ui.separator();
                let web = if app
                    .listener_status
                    .starts_with("Local listeners unavailable")
                {
                    "Web unavailable"
                } else {
                    &app.listener_status
                };
                ui.colored_label(theme::muted(ui), web)
                    .on_hover_text(&app.listener_status);
                ui.separator();
                let backend = app.vram_status.split(" (").next().unwrap_or_default();
                let backend = match backend {
                    "VRAM: Windows GPU Process Memory" => "VRAM: Windows",
                    "VRAM: NVML" | "VRAM: nvidia-smi" => backend,
                    _ => "VRAM unavailable",
                };
                ui.colored_label(theme::muted(ui), backend)
                    .on_hover_text(&app.vram_status);
            });
        }
    });
}

fn age(time: std::time::SystemTime) -> String {
    let seconds = time.elapsed().unwrap_or_default().as_secs();
    match seconds {
        0..=1 => "just now".into(),
        2..=59 => format!("{seconds}s ago"),
        60..=3599 => format!("{}m ago", seconds / 60),
        _ => format!("{}h {}m ago", seconds / 3600, seconds / 60 % 60),
    }
}
