use egui::{Color32, FontId, RichText, Stroke, TextStyle, Ui};

pub fn install(ctx: &egui::Context) {
    ctx.style_mut(|style| {
        let heading = egui::FontFamily::Name("heading".into());
        style.text_styles.extend([
            (TextStyle::Heading, FontId::new(20.0, heading.clone())),
            (TextStyle::Button, FontId::new(14.0, heading)),
            (TextStyle::Body, FontId::proportional(14.0)),
            (TextStyle::Monospace, FontId::monospace(14.0)),
            (TextStyle::Small, FontId::proportional(12.5)),
        ]);
        style.spacing.item_spacing = egui::vec2(7.0, 5.0);
        style.spacing.button_padding = egui::vec2(9.0, 4.0);
        style.spacing.interact_size.y = 26.0;
        style.spacing.combo_width = 56.0;
        style.spacing.menu_margin = egui::Margin::same(6.0);
        style.spacing.window_margin = egui::Margin::same(14.0);
        let v = &mut style.visuals;
        let color = |light, dark| rgb(if v.dark_mode { dark } else { light });
        let ink = color(0x172946, 0xe6eefb);
        let muted = color(0x526680, 0xa3b4ce);
        let border = color(0xd9e1ed, 0x303e54);
        let control = color(0xeff3f9, 0x253349);
        let paper = color(0xffffff, 0x141d2c);
        v.panel_fill = paper;
        v.window_fill = paper;
        v.window_stroke = Stroke::new(1.0_f32, border);
        v.extreme_bg_color = color(0xf6f8fc, 0x0f1725);
        v.faint_bg_color = color(0xf9fbfe, 0x182334);
        v.hyperlink_color = color(0x1858c2, 0x85baff);
        v.selection.bg_fill = color(0xdceaff, 0x213f67);
        v.selection.stroke = Stroke::new(1.5_f32, color(0x114296, 0xd5e9ff));
        v.error_fg_color = color(0xb12742, 0xff9aab);
        v.warn_fg_color = color(0x944200, 0xffb574);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, ink);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, border);
        v.widgets.noninteractive.bg_fill = control;
        v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, ink);
        v.widgets.inactive.bg_fill = control;
        v.widgets.inactive.weak_bg_fill = control;
        v.widgets.inactive.bg_stroke = Stroke::NONE;
        v.widgets.hovered.bg_fill = color(0xe3ecfa, 0x344661);
        v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
        v.widgets.hovered.fg_stroke = Stroke::new(1.5_f32, ink);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, muted);
        v.widgets.active.fg_stroke = Stroke::new(1.5_f32, ink);
        v.widgets.active.bg_fill = v.selection.bg_fill;
        v.widgets.active.weak_bg_fill = v.selection.bg_fill;
        v.widgets.active.bg_stroke = Stroke::new(1.0_f32, v.hyperlink_color);
        for w in [
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.rounding = 5.0.into();
            w.expansion = 0.0;
        }
    });
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

pub fn muted(ui: &Ui) -> Color32 {
    rgb(if ui.visuals().dark_mode {
        0xa3b4ce
    } else {
        0x526680
    })
}

pub fn teal(ui: &Ui) -> Color32 {
    rgb(if ui.visuals().dark_mode {
        0x5edbca
    } else {
        0x00766f
    })
}

pub fn primary(label: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(label).color(Color32::WHITE))
        .fill(rgb(0x225bd2))
        .min_size(egui::vec2(110.0, 30.0))
}
