use egui::{TextEdit, Ui};

use crate::theme;

const VARIABLES: &[&str] = &[
    "title",
    "game",
    "slug",
    "id",
    "year",
    "studio",
    "developer",
    "developers",
    "publisher",
    "publishers",
    "genre",
    "category",
];

/// Returns true when the folder template changed.
pub fn show(ui: &mut Ui, template: &mut String, preview: &str) -> bool {
    let before = template.clone();
    ui.heading(theme::header("Settings"));
    ui.add_space(8.0);

    let id = theme::hover_id(ui, "settings_folders");
    let hovered = theme::was_hovered(ui, id);
    let card = theme::glass_card(hovered, false).show(ui, |ui| {
        theme::expand_x(ui);
        ui.set_max_width(560.0);
        ui.label(theme::header("Download folders"));
        ui.label(theme::meta(
            "Build the folder name from GOG fields. The default {title} is the game title this app has always used. / or \\ starts a subfolder.",
        ));
        ui.add_space(6.0);
        ui.add(
            TextEdit::singleline(template)
                .hint_text("{title}")
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(12, 8)),
        );
        ui.add_space(6.0);
        ui.label(theme::meta("Insert a field"));
        ui.horizontal_wrapped(|ui| {
            for name in VARIABLES {
                if ui.button(format!("{{{name}}}")).clicked() {
                    if !template.is_empty() && !template.ends_with(' ') && !template.ends_with('-')
                    {
                        template.push(' ');
                    }
                    template.push('{');
                    template.push_str(name);
                    template.push('}');
                }
            }
        });
        ui.add_space(6.0);
        ui.label(theme::meta(format!("Preview: {preview}")));
        ui.label(theme::meta(
            "{game} is the title. {studio} and {developer} are the first developer. {year} is the release year. Empty fields are left out.",
        ));
    });
    theme::store_hover_rect(ui, id, card.response.rect);
    template != &before
}
