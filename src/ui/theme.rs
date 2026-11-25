use ratatui::style::{Color, Modifier, Style};

use crate::domain::StatusCategory;

pub const ACCENT: Color = Color::Cyan;
pub const MUTED: Color = Color::DarkGray;
pub const ERROR: Color = Color::Red;

pub fn muted() -> Style {
    Style::new().fg(MUTED)
}

pub fn bold() -> Style {
    Style::new().add_modifier(Modifier::BOLD)
}

pub fn issue_type(name: &str) -> Style {
    match name.to_lowercase().as_str() {
        "bug" => Style::new().fg(Color::Red),
        "story" => Style::new().fg(Color::Green),
        "epic" => Style::new().fg(Color::Magenta),
        _ => Style::new().fg(Color::Blue),
    }
}

pub fn status(category: StatusCategory) -> Style {
    match category {
        StatusCategory::ToDo => Style::new().fg(Color::Gray),
        StatusCategory::InProgress => Style::new().fg(Color::Yellow),
        StatusCategory::Done => Style::new().fg(Color::Green),
    }
}
