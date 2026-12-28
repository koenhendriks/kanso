//! The tray icon of the Kanso running in its tmux session, a
//! StatusNotifierItem as Waybar and most panels show: a click brings Kanso
//! to the front (its window, else a new terminal), the menu also restarts
//! or quits it. It lives as long as that Kanso does, with or without a
//! terminal showing it.

use ksni::menu::{MenuItem, StandardItem};
use ksni::{Icon, OfflineReason, ToolTip, TrayMethods};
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
    /// `[ui] quit_to_tray`, which holds only while a panel shows the icon.
    quit_to_tray: bool,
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

    fn watcher_online(&self) {
        tracing::info!("a panel is there: tray icon shown");
        let _ = self.tx.send(Msg::QuitToTray(self.quit_to_tray));
    }

    fn watcher_offline(&self, reason: OfflineReason) -> bool {
        tracing::info!(?reason, "no panel for the tray icon, waiting for one");
        let _ = self.tx.send(Msg::QuitToTray(false));
        true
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

/// Shows the tray icon, now or once a panel that shows them is there: at
/// login Kanso can start before the panel does. `Msg::QuitToTray` says
/// whether quitting can hide Kanso behind it, as panels come and go.
pub async fn spawn(tx: UnboundedSender<Msg>, quit_to_tray: bool) {
    let accent = rgb(crate::ui::theme::accent(), (0xe0, 0x8f, 0x3c));
    let on_accent = rgb(crate::ui::theme::on_accent(), (0x1a, 0x1a, 0x1a));
    // Before the icon starts, so a missing panel's answer comes after it.
    let _ = tx.send(Msg::QuitToTray(quit_to_tray));
    let tray = KansoTray {
        tx: tx.clone(),
        quit_to_tray,
        shown: singleton::shown(),
        icon: [16, 22, 24, 32, 48, 64]
            .into_iter()
            .map(|size| icon(size, accent, on_accent))
            .collect(),
    };
    match tray.assume_sni_available(true).spawn().await {
        // The icon stays up without its handle, until Kanso exits.
        Ok(_) => {
            tracing::debug!("tray icon started");
        }
        Err(err) => {
            tracing::warn!(%err, "no tray icon");
            let _ = tx.send(Msg::QuitToTray(false));
        }
    }
}

fn rgb(color: Color, fallback: (u8, u8, u8)) -> (u8, u8, u8) {
    match color {
        Color::Rgb(r, g, b) => (r, g, b),
        _ => fallback,
    }
}

/// The k's strokes, from and to, on a square of side 1: the stem, the arm
/// up to the right, the leg down from the arm.
const STROKES: [((f32, f32), (f32, f32)); 3] = [
    ((0.36, 0.22), (0.36, 0.78)),
    ((0.38, 0.60), (0.66, 0.40)),
    ((0.48, 0.53), (0.67, 0.78)),
];
const STROKE_WIDTH: f32 = 0.14;
const CORNER_RADIUS: f32 = 0.24;
/// Samples per pixel along each axis: edges are blended by how much of a
/// pixel they cover, so the mark stays legible at the 16 to 24 pixels a
/// panel draws it at.
const SAMPLES: i32 = 4;

/// Kanso's mark as in its title bar: a k on the accent color, in a square
/// with rounded corners. ARGB, a byte each, as the tray protocol wants.
fn icon(size: i32, accent: (u8, u8, u8), on_accent: (u8, u8, u8)) -> Icon {
    let n = size as f32;
    let mut data = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut square, mut ink) = (0, 0);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = (x as f32 + (sx as f32 + 0.5) / SAMPLES as f32) / n;
                    let py = (y as f32 + (sy as f32 + 0.5) / SAMPLES as f32) / n;
                    if in_square(px, py) {
                        square += 1;
                        if STROKES
                            .iter()
                            .any(|&(a, b)| distance_to(px, py, a, b) <= STROKE_WIDTH / 2.0)
                        {
                            ink += 1;
                        }
                    }
                }
            }
            let all = SAMPLES * SAMPLES;
            let alpha = (square * 255 / all) as u8;
            let mix = |a: u8, b: u8| {
                if square == 0 {
                    return 0;
                }
                ((i32::from(a) * (square - ink) + i32::from(b) * ink) / square) as u8
            };
            data.extend([
                alpha,
                mix(accent.0, on_accent.0),
                mix(accent.1, on_accent.1),
                mix(accent.2, on_accent.2),
            ]);
        }
    }
    Icon {
        width: size,
        height: size,
        data,
    }
}

fn in_square(x: f32, y: f32) -> bool {
    let r = CORNER_RADIUS;
    let (cx, cy) = (x.clamp(r, 1.0 - r), y.clamp(r, 1.0 - r));
    (x - cx).powi(2) + (y - cy).powi(2) <= r * r
}

fn distance_to(x: f32, y: f32, (ax, ay): (f32, f32), (bx, by): (f32, f32)) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    ((x - ax - t * dx).powi(2) + (y - ay - t * dy).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "shows an icon in the desktop's tray"]
    async fn the_icon_registers_with_the_panel() {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        spawn(tx, true).await;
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
        assert_eq!(pixel(31, 16), (0xff, accent), "the edge is solid");
        assert_eq!(pixel(16, 2), (0xff, accent));
        let inked = (0..32 * 32)
            .filter(|i| pixel(i % 32, i / 32).1 == ink)
            .count();
        assert!(inked > 30, "the k shows: {inked}");
    }

    /// `KANSO_ICON_PREVIEW=<dir>` writes the icon's sizes there as raw
    /// RGBA, to look at with `magick -size 32x32 -depth 8 rgba:32.rgba`.
    #[test]
    #[ignore = "writes files"]
    fn preview() {
        let dir = std::env::var("KANSO_ICON_PREVIEW").unwrap();
        for size in [16, 22, 32, 64] {
            let icon = icon(size, (0xe0, 0x8f, 0x3c), (0x1a, 0x1a, 0x1a));
            let rgba: Vec<u8> = icon
                .data
                .chunks(4)
                .flat_map(|p| [p[1], p[2], p[3], p[0]])
                .collect();
            std::fs::write(format!("{dir}/{size}.rgba"), rgba).unwrap();
        }
    }
}
