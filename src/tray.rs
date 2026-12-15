//! The tray icon of the Kanso running in its tmux session, a
//! StatusNotifierItem as Waybar and most panels show: a click brings Kanso
//! to the front (its window, else a new terminal), the menu also restarts
//! or quits it. It lives as long as that Kanso does, with or without a
//! terminal showing it.

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, ToolTip, TrayMethods};
use ratatui::style::Color;
use tokio::sync::mpsc::UnboundedSender;

use crate::app::msg::Msg;
use crate::singleton;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrayEvent {
    Restart,
    Quit,
}

struct KansoTray {
    tx: UnboundedSender<Msg>,
    /// Whether a terminal shows Kanso, as of the menu opening.
    shown: bool,
    icon: Vec<Icon>,
}

impl ksni::Tray for KansoTray {
    fn id(&self) -> String {
        "kanso".into()
    }

    fn title(&self) -> String {
        "Kanso".into()
    }

    fn icon_pixmap(&self) -> Vec<Icon> {
        self.icon.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: "Kanso".into(),
            ..Default::default()
        }
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        show();
    }

    fn menu_about_to_show(&mut self) {
        self.shown = singleton::shown();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        let send = |event| {
            Box::new(move |tray: &mut Self| {
                tracing::info!(?event, "asked from the tray");
                let _ = tray.tx.send(match event {
                    TrayEvent::Restart => Msg::Restart,
                    TrayEvent::Quit => Msg::Quit,
                });
            })
        };
        vec![
            StandardItem {
                label: if self.shown {
                    "Go to Kanso"
                } else {
                    "Open Kanso"
                }
                .into(),
                activate: Box::new(|_: &mut Self| show()),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Restart Kanso".into(),
                activate: send(TrayEvent::Restart),
                ..Default::default()
            }
            .into(),
            StandardItem {
                label: "Quit Kanso".into(),
                activate: send(TrayEvent::Quit),
                ..Default::default()
            }
            .into(),
        ]
    }
}

/// Focusing a window or starting a terminal waits on other programs, which
/// the tray's D-Bus handling should not.
fn show() {
    std::thread::spawn(singleton::show);
}

/// Shows the tray icon. Without a panel that shows tray icons there is
/// nothing to show it in, which is logged and otherwise harmless.
pub async fn spawn(tx: UnboundedSender<Msg>) {
    let accent = rgb(crate::ui::theme::accent(), (0xe0, 0x8f, 0x3c));
    let on_accent = rgb(crate::ui::theme::on_accent(), (0x1a, 0x1a, 0x1a));
    let tray = KansoTray {
        tx,
        shown: singleton::shown(),
        icon: [22, 32, 48, 64]
            .into_iter()
            .map(|size| icon(size, accent, on_accent))
            .collect(),
    };
    match tray.spawn().await {
        // The icon stays up without its handle, until Kanso exits.
        Ok(_) => tracing::info!("tray icon shown"),
        Err(err) => tracing::warn!(%err, "no tray icon"),
    }
}

fn rgb(color: Color, fallback: (u8, u8, u8)) -> (u8, u8, u8) {
    match color {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => fallback,
    }
}

/// A lowercase k, five by seven.
const GLYPH: [&str; 7] = [
    "X....", "X....", "X..X.", "X.X..", "XX...", "X.X..", "X..X.",
];

/// Kanso's mark as in its title bar: a k on the accent color, in a square
/// with rounded corners. ARGB, a byte each, as the tray protocol wants.
fn icon(size: i32, accent: (u8, u8, u8), on_accent: (u8, u8, u8)) -> Icon {
    let n = size;
    let radius = n / 5;
    let scale = (n * 3 / 5 / 7).max(1);
    let (glyph_w, glyph_h) = (5 * scale, 7 * scale);
    // The k's stem and arms take its left four columns; centre those.
    let left = (n - 4 * scale) / 2;
    let top = (n - glyph_h) / 2;
    let mut data = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let inside = {
                let cx = x.clamp(radius, n - 1 - radius);
                let cy = y.clamp(radius, n - 1 - radius);
                (x - cx).pow(2) + (y - cy).pow(2) <= radius.pow(2)
            };
            let (gx, gy) = (x - left, y - top);
            let ink = (0..glyph_w).contains(&gx)
                && (0..glyph_h).contains(&gy)
                && GLYPH[(gy / scale) as usize].as_bytes()[(gx / scale) as usize] == b'X';
            let (alpha, (r, g, b)) = match (inside, ink) {
                (false, _) => (0, (0, 0, 0)),
                (true, true) => (0xff, on_accent),
                (true, false) => (0xff, accent),
            };
            data.extend([alpha, r, g, b]);
        }
    }
    Icon {
        width: n,
        height: n,
        data,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "shows an icon in the desktop's tray"]
    async fn the_icon_registers_with_the_panel() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        spawn(tx).await;
        tokio::time::sleep(std::time::Duration::from_secs(4)).await;
        let out = std::process::Command::new("busctl")
            .args([
                "--user",
                "get-property",
                "org.kde.StatusNotifierWatcher",
                "/StatusNotifierWatcher",
                "org.kde.StatusNotifierWatcher",
                "RegisteredStatusNotifierItems",
            ])
            .output()
            .unwrap();
        let items = String::from_utf8_lossy(&out.stdout).into_owned();
        let me = format!("org.kde.StatusNotifierItem-{}-", std::process::id());
        assert!(items.contains(&me), "{items}");
    }

    #[test]
    fn the_icon_is_a_rounded_square_with_a_k() {
        let (accent, ink) = ((200, 100, 50), (10, 10, 10));
        let icon = icon(32, accent, ink);
        assert_eq!(icon.data.len(), 32 * 32 * 4);
        let pixel = |x: usize, y: usize| {
            let at = (y * 32 + x) * 4;
            (
                icon.data[at],
                (icon.data[at + 1], icon.data[at + 2], icon.data[at + 3]),
            )
        };
        assert_eq!(pixel(0, 0).0, 0, "corners are rounded off");
        assert_eq!(pixel(16, 2), (0xff, accent));
        let inked = (0..32 * 32)
            .filter(|i| pixel(i % 32, i / 32).1 == ink)
            .count();
        assert!(inked > 30, "the k shows: {inked}");
    }
}
