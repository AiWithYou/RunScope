use crate::app::WatcherApp;
use crate::model::SortPreset;
use crate::settings::{RefreshMode, TableView};

pub fn draw(ctx: &egui::Context, app: &mut WatcherApp) {
    if !app.show_settings {
        return;
    }

    let mut open = app.show_settings;
    egui::Window::new("Settings")
        .open(&mut open)
        .resizable(true)
        .collapsible(false)
        .default_width(720.0)
        .min_width(560.0)
        .default_height(460.0)
        .max_height((ctx.screen_rect().height() - 100.0).max(240.0))
        .default_pos(
            (ctx.screen_rect().center() - egui::vec2(374.0, 255.0)).max(egui::pos2(10.0, 10.0)),
        )
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height((ui.available_height() - 78.0).max(120.0))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.spacing_mut().interact_size.y = 23.0;
                    let mut changed = false;
                    if ui.available_width() >= 650.0 {
                        ui.columns(2, |columns| {
                            changed |= draw_general(&mut columns[0], app);
                            changed |= draw_filters(&mut columns[1], app);
                        });
                    } else {
                        changed |= draw_general(ui, app);
                        changed |= draw_filters(ui, app);
                    }
                    ui.separator();
                    changed |= draw_protection(ui, app);
                    changed |= draw_keywords(ui, app);
                    if changed {
                        app.mark_settings_dirty();
                    }
                    draw_about(ui);
                });

            ui.separator();
            if app.settings_dirty {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    "Unsaved changes. Closing this window saves them automatically.",
                );
            } else {
                ui.label("Settings are saved.");
            }
            ui.horizontal_wrapped(|ui| {
                if ui.add(super::theme::primary("Save")).clicked() {
                    app.save_settings_from_editor();
                }
                if ui.button("Reload settings.json").clicked() {
                    app.reload_settings_from_disk();
                }
                if ui.button("Open settings.json").clicked() {
                    app.open_settings_json();
                }
                if ui.button("Reset to default").clicked() {
                    app.reset_settings_to_default();
                }
            });
        });
    if !open {
        app.close_settings_window();
    }
}

fn draw_general(ui: &mut egui::Ui, app: &mut WatcherApp) -> bool {
    let before = (
        app.settings.refresh_mode.clone(),
        app.settings.auto_refresh_interval_ms,
        app.sort,
        app.settings.table_view,
    );
    egui::CollapsingHeader::new("General")
        .default_open(true)
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Refresh mode");
                ui.selectable_value(
                    &mut app.settings.refresh_mode,
                    RefreshMode::Manual,
                    "Manual",
                );
                ui.selectable_value(&mut app.settings.refresh_mode, RefreshMode::Auto, "Auto");
            });

            ui.horizontal_wrapped(|ui| {
                ui.label("Refresh interval");
                egui::ComboBox::from_id_source("settings_refresh_interval")
                    .selected_text(format!("{}s", app.settings.auto_refresh_interval_ms / 1000))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut app.settings.auto_refresh_interval_ms, 2000, "2s");
                        ui.selectable_value(&mut app.settings.auto_refresh_interval_ms, 5000, "5s");
                        ui.selectable_value(
                            &mut app.settings.auto_refresh_interval_ms,
                            10000,
                            "10s",
                        );
                        ui.selectable_value(
                            &mut app.settings.auto_refresh_interval_ms,
                            30000,
                            "30s",
                        );
                        ui.selectable_value(
                            &mut app.settings.auto_refresh_interval_ms,
                            60000,
                            "60s",
                        );
                    });
            });

            ui.horizontal_wrapped(|ui| {
                ui.label("Default sort");
                let mut sort = app.sort;
                egui::ComboBox::from_id_source("settings_default_sort")
                    .selected_text(sort.display_name())
                    .show_ui(ui, |ui| {
                        for preset in SortPreset::ALL {
                            ui.selectable_value(&mut sort, preset, preset.display_name());
                        }
                    });
                if sort != app.sort {
                    app.sort = sort;
                    app.settings.default_sort = sort.as_settings_value().to_string();
                    app.resort();
                }
            });

            ui.horizontal_wrapped(|ui| {
                ui.label("Table view");
                ui.selectable_value(&mut app.settings.table_view, TableView::Compact, "Compact");
                ui.selectable_value(
                    &mut app.settings.table_view,
                    TableView::Advanced,
                    "Advanced",
                );
            });
        });
    before
        != (
            app.settings.refresh_mode.clone(),
            app.settings.auto_refresh_interval_ms,
            app.sort,
            app.settings.table_view,
        )
}

fn draw_filters(ui: &mut egui::Ui, app: &mut WatcherApp) -> bool {
    let before = (
        app.settings.python_only,
        app.settings.gpu_active_only,
        app.settings.local_web_only,
        app.settings.codex_related_only,
        app.settings.heavy_ram_only,
        app.settings.heavy_vram_only,
        app.settings.memory_changed_only,
        app.settings.heavy_ram_threshold_mb,
        app.settings.heavy_vram_threshold_mb,
        app.settings.show_system_processes,
    );
    egui::CollapsingHeader::new("Filters")
        .default_open(true)
        .show(ui, |ui| {
            ui.checkbox(&mut app.settings.python_only, "Python only");
            ui.checkbox(&mut app.settings.gpu_active_only, "GPU/VRAM active only");
            ui.checkbox(&mut app.settings.local_web_only, "Local Web only");
            ui.checkbox(
                &mut app.settings.codex_related_only,
                "Codex/Terminal related only",
            );
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut app.settings.heavy_ram_only, "Heavy RAM");
                ui.label("MB ≥");
                ui.add(
                    egui::DragValue::new(&mut app.settings.heavy_ram_threshold_mb)
                        .speed(128.0)
                        .range(0..=1_048_576),
                );
            });
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut app.settings.heavy_vram_only, "Heavy VRAM");
                ui.label("MB ≥");
                ui.add(
                    egui::DragValue::new(&mut app.settings.heavy_vram_threshold_mb)
                        .speed(128.0)
                        .range(0..=1_048_576),
                );
            });
            ui.checkbox(
                &mut app.settings.memory_changed_only,
                "New / changed since comparison baseline",
            );

            let mut hide_system = !app.settings.show_system_processes;
            if ui
                .checkbox(&mut hide_system, "Hide system/protected")
                .changed()
            {
                app.settings.show_system_processes = !hide_system;
            }
        });
    before
        != (
            app.settings.python_only,
            app.settings.gpu_active_only,
            app.settings.local_web_only,
            app.settings.codex_related_only,
            app.settings.heavy_ram_only,
            app.settings.heavy_vram_only,
            app.settings.memory_changed_only,
            app.settings.heavy_ram_threshold_mb,
            app.settings.heavy_vram_threshold_mb,
            app.settings.show_system_processes,
        )
}

fn draw_protection(ui: &mut egui::Ui, app: &mut WatcherApp) -> bool {
    let mut changed = false;
    egui::CollapsingHeader::new("Protection")
        .default_open(false)
        .show(ui, |ui| {
            ui.label("Additional protected process names");
            ui.small("Built-in Windows critical process protection cannot be disabled.");
            changed |= ui
                .add(
                    egui::TextEdit::multiline(&mut app.protected_process_names_text)
                        .desired_rows(10)
                        .code_editor(),
                )
                .changed();
        });
    changed
}

fn draw_keywords(ui: &mut egui::Ui, app: &mut WatcherApp) -> bool {
    let mut changed = false;
    egui::CollapsingHeader::new("Keywords")
        .default_open(false)
        .show(ui, |ui| {
            ui.label("Python keywords");
            changed |= ui
                .add(
                    egui::TextEdit::multiline(&mut app.python_keywords_text)
                        .desired_rows(8)
                        .code_editor(),
                )
                .changed();

            ui.label("Codex/Claude/Terminal root keywords");
            changed |= ui
                .add(
                    egui::TextEdit::multiline(&mut app.codex_root_keywords_text)
                        .desired_rows(8)
                        .code_editor(),
                )
                .changed();
        });
    changed
}

fn draw_about(ui: &mut egui::Ui) {
    egui::CollapsingHeader::new("About")
        .default_open(false)
        .show(ui, |ui| {
            ui.monospace(format!("RunScope {}", env!("CARGO_PKG_VERSION")));
            ui.monospace("Rust / egui / eframe / sysinfo / windows crate");
            ui.monospace("Manual snapshot mode by default");
        });
}
