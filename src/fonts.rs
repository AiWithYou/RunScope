use std::path::Path;

pub fn install(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let proportional = egui::FontFamily::Proportional;
    let mono = egui::FontFamily::Monospace;
    for (family, path) in [
        (&proportional, r"C:\Windows\Fonts\segoeui.ttf"),
        (&mono, r"C:\Windows\Fonts\consola.ttf"),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert(path.into(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .entry(family.clone())
                .or_default()
                .insert(0, path.into());
        }
    }
    if let Some(bytes) = read_japanese_font() {
        fonts
            .font_data
            .insert("japanese".into(), egui::FontData::from_owned(bytes));
        for family in [&proportional, &mono] {
            fonts
                .families
                .entry(family.clone())
                .or_default()
                .push("japanese".into());
        }
    }
    let mut heading = fonts.families[&proportional].clone();
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
        fonts
            .font_data
            .insert("semibold".into(), egui::FontData::from_owned(bytes));
        heading.insert(0, "semibold".into());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("heading".into()), heading);
    ctx.set_fonts(fonts);
}

fn read_japanese_font() -> Option<Vec<u8>> {
    [
        r"C:\Windows\Fonts\NotoSansJP-VF.ttf",
        r"C:\Windows\Fonts\YuGothR.ttc",
        r"C:\Windows\Fonts\meiryo.ttc",
        r"C:\Windows\Fonts\msgothic.ttc",
    ]
    .iter()
    .find_map(|path| std::fs::read(Path::new(path)).ok())
}
