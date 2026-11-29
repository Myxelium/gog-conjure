use std::path::{Path, PathBuf};

use crate::gog::LibraryGame;

pub fn game_folder(download_root: &Path, title: &str) -> PathBuf {
    let relative = relative_folder(title);
    if relative.as_os_str().is_empty() {
        let fallback = sanitize_filename::sanitize(title);
        download_root.join(if fallback.is_empty() {
            "game".to_string()
        } else {
            fallback
        })
    } else {
        download_root.join(relative)
    }
}

/// `/` and `\` in a folder template are subfolders. Each piece is sanitized on its own.
pub fn relative_folder(label: &str) -> PathBuf {
    let mut path = PathBuf::new();
    for part in label.split(['/', '\\']) {
        let clean = sanitize_filename::sanitize(part.trim());
        if clean.is_empty() || clean == "." || clean == ".." {
            continue;
        }
        path.push(clean);
    }
    path
}

/// Preview of [`relative_folder`], always using `/` between parts.
pub fn folder_path_display(label: &str) -> String {
    relative_folder(label)
        .components()
        .map(|component| component.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/")
}

/// Values a folder-name template can refer to. Missing fields become empty.
pub struct FolderFields<'a> {
    pub id: u64,
    pub title: &'a str,
    pub slug: Option<&'a str>,
    pub year: Option<&'a str>,
    pub studio: Option<&'a str>,
    pub developers: Option<&'a str>,
    pub publisher: Option<&'a str>,
    pub publishers: Option<&'a str>,
    pub genre: Option<&'a str>,
    pub category: Option<&'a str>,
}

impl<'a> FolderFields<'a> {
    pub fn from_game(game: &'a LibraryGame, title: &'a str) -> Self {
        Self {
            id: game.id,
            title: if title.is_empty() { game.title.as_str() } else { title },
            slug: game.slug.as_deref(),
            year: game.year.as_deref(),
            studio: game.developer.as_deref(),
            developers: game.developers.as_deref(),
            publisher: game.publisher.as_deref(),
            publishers: game.publishers.as_deref(),
            genre: game.genres.as_deref(),
            category: game.category.as_deref(),
        }
    }
}

/// Expand `{title}`, `{slug}`, `{studio}`, `{year}`, and the other library fields.
/// An empty template, or one that expands to nothing, uses the game title.
pub fn folder_label(template: &str, fields: &FolderFields<'_>) -> String {
    let template = if template.trim().is_empty() {
        "{title}"
    } else {
        template
    };
    let id = fields.id.to_string();
    let mut out = String::new();
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '{' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|c| *c == '}') {
                let name: String = chars[i + 1..i + 1 + rel_end].iter().collect();
                out.push_str(field_value(name.trim(), fields, &id));
                i += rel_end + 2;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    let tidy = tidy_folder_name(&out);
    if tidy.is_empty() {
        fields.title.to_string()
    } else {
        tidy
    }
}

fn field_value<'a>(name: &str, fields: &'a FolderFields<'a>, id: &'a str) -> &'a str {
    let key = name.to_ascii_lowercase();
    let value = match key.as_str() {
        "title" | "game" => Some(fields.title),
        "slug" => fields.slug,
        "id" => Some(id),
        "year" => fields.year,
        "studio" | "developer" => fields.studio,
        "developers" => fields.developers.or(fields.studio),
        "publisher" => fields.publisher,
        "publishers" => fields.publishers.or(fields.publisher),
        "genre" | "genres" => fields.genre.or(fields.category),
        "category" => fields.category.or(fields.genre),
        _ => None,
    };
    value.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("")
}

fn tidy_folder_name(raw: &str) -> String {
    let mut s = raw.replace("()", "").replace("( )", "");
    let mut collapsed = String::new();
    let mut spaced = false;
    for ch in s.chars() {
        if ch.is_whitespace() {
            if !spaced && !collapsed.is_empty() {
                collapsed.push(' ');
            }
            spaced = true;
        } else {
            spaced = false;
            collapsed.push(ch);
        }
    }
    s = collapsed;
    loop {
        let next = s
            .trim()
            .trim_matches(|c: char| matches!(c, '-' | '_' | '|' | '/' | '\\' | '·'))
            .trim()
            .to_string();
        if next == s {
            break;
        }
        s = next;
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> FolderFields<'static> {
        FolderFields {
            id: 42,
            title: "Stardew Valley",
            slug: Some("stardew_valley"),
            year: Some("2016"),
            studio: Some("ConcernedApe"),
            developers: Some("ConcernedApe"),
            publisher: Some("Chucklefish Games"),
            publishers: Some("Chucklefish Games, ConcernedApe"),
            genre: Some("Simulation"),
            category: Some("Simulation"),
        }
    }

    #[test]
    fn default_template_is_the_game_title() {
        assert_eq!(folder_label("{title}", &fields()), "Stardew Valley");
        assert_eq!(folder_label("", &fields()), "Stardew Valley");
    }

    #[test]
    fn template_mixes_studio_game_and_year() {
        assert_eq!(
            folder_label("{studio} - {game} ({year})", &fields()),
            "ConcernedApe - Stardew Valley (2016)"
        );
    }

    #[test]
    fn missing_studio_does_not_leave_a_leading_dash() {
        let mut sample = fields();
        sample.studio = None;
        sample.developers = None;
        assert_eq!(
            folder_label("{studio} - {game} ({year})", &sample),
            "Stardew Valley (2016)"
        );
    }

    #[test]
    fn slug_and_unknown_variables() {
        assert_eq!(folder_label("{slug}", &fields()), "stardew_valley");
        assert_eq!(folder_label("{nope}", &fields()), "Stardew Valley");
    }

    #[test]
    fn slash_and_backslash_are_subfolders() {
        let root = Path::new("/games");
        assert_eq!(
            game_folder(root, "ConcernedApe/Stardew Valley"),
            PathBuf::from("/games/ConcernedApe/Stardew Valley")
        );
        assert_eq!(
            game_folder(root, r"ConcernedApe\Stardew Valley"),
            PathBuf::from("/games/ConcernedApe/Stardew Valley")
        );
        assert_eq!(
            game_folder(root, "../ConcernedApe//Stardew Valley"),
            PathBuf::from("/games/ConcernedApe/Stardew Valley")
        );
        assert_eq!(
            folder_path_display("{studio}/{game}"),
            "{studio}/{game}"
        );
    }
}
