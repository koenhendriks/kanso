//! Images drawn with the terminal's graphics protocol (kitty in Ghostty and
//! kitty, sixel, iTerm2), or with half blocks where there is none.
//!
//! Like the theme, this lives outside `State`: the picker is found once by
//! querying the terminal, and the encoded images are a cache of the
//! decoded ones in `State`, kept per size because encoding is slow.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use image::DynamicImage;
use ratatui::Frame;
use ratatui::layout::{Rect, Size};
use ratatui_image::picker::Picker;
use ratatui_image::protocol::Protocol;
use ratatui_image::sliced::{SignedPosition, SlicedImage, SlicedProtocol};
use ratatui_image::{Image, Resize};

static PICKER: OnceLock<Picker> = OnceLock::new();

thread_local! {
    static INLINE: RefCell<HashMap<(String, Size), Rc<SlicedProtocol>>> = RefCell::default();
    static FULL: RefCell<HashMap<(String, Size), Rc<Protocol>>> = RefCell::default();
}

/// Asks the terminal what it can draw. Must run in raw mode, before
/// anything else reads stdin.
pub fn init() {
    let started = Instant::now();
    let picker = Picker::from_query_stdio().unwrap_or_else(|err| {
        tracing::warn!(%err, "could not query the terminal's graphics support");
        Picker::halfblocks()
    });
    if picker.capabilities().is_empty() && started.elapsed() >= QUERY_TIMEOUT {
        unblock_query_reader();
    }
    let _ = PICKER.set(picker);
}

/// How long ratatui-image waits for the terminal to answer its query.
const QUERY_TIMEOUT: Duration = Duration::from_secs(2);

/// The query reads stdin on a thread of its own. When the terminal does
/// not answer (a detached tmux session, a terminal that drops the query),
/// that thread is still waiting after the query has given up, and takes
/// the first key pressed. Every terminal, tmux too, answers a status
/// request itself; that answer lets the thread finish instead.
fn unblock_query_reader() {
    use std::io::Write;

    tracing::debug!("the terminal did not answer the graphics query; images are drawn with blocks");
    let mut stdout = std::io::stdout();
    let _ = stdout.write_all(b"\x1b[5n").and_then(|()| stdout.flush());
    std::thread::sleep(Duration::from_millis(50));
}

/// Without a picker (tests) images are listed but not drawn.
pub fn enabled() -> bool {
    PICKER.get().is_some()
}

/// The terminal shows something else in between (Claude in the
/// foreground), after which it no longer has the images it was sent.
pub fn forget() {
    INLINE.with(|cache| cache.borrow_mut().clear());
    FULL.with(|cache| cache.borrow_mut().clear());
}

/// Cells for an image inside `max`: its own size, or smaller to fit,
/// keeping its proportions.
pub fn inline_size(image: &DynamicImage, max: Size) -> Option<Size> {
    let picker = PICKER.get()?;
    Some(Resize::Fit(None).size_for(image, picker.font_size(), max))
}

/// Draws the image `size` cells large with its top-left corner at
/// `position` relative to `area`; rows outside `area` are left out, so it
/// scrolls with the text around it.
pub fn render_inline(
    frame: &mut Frame,
    area: Rect,
    key: &str,
    image: &DynamicImage,
    size: Size,
    position: (i16, i16),
) {
    if let Some(picker) = PICKER.get() {
        draw_inline(frame, area, picker, (key, image, size), position);
    }
}

fn draw_inline(
    frame: &mut Frame,
    area: Rect,
    picker: &Picker,
    (key, image, size): (&str, &DynamicImage, Size),
    position: (i16, i16),
) {
    let cached = INLINE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = (key.to_owned(), size);
        if let Some(protocol) = cache.get(&entry) {
            return Some(protocol.clone());
        }
        let protocol =
            SlicedProtocol::new_with_resize(picker, image.clone(), size, Resize::Fit(None))
                .map_err(|err| tracing::warn!(%err, key, "could not encode image"))
                .ok()?;
        let protocol = Rc::new(protocol);
        cache.insert(entry, protocol.clone());
        Some(protocol)
    });
    if let Some(protocol) = cached {
        frame.render_widget(
            SlicedImage::new(&protocol, SignedPosition::from(position)),
            area,
        );
    }
}

/// Draws the image as large as fits in `area`, scaled up if need be,
/// keeping its proportions, centred.
pub fn render_full(frame: &mut Frame, area: Rect, key: &str, image: &DynamicImage) {
    if let Some(picker) = PICKER.get() {
        draw_full(frame, area, picker, key, image);
    }
}

fn draw_full(frame: &mut Frame, area: Rect, picker: &Picker, key: &str, image: &DynamicImage) {
    let resize = Resize::Scale(None);
    let size = resize.size_for(image, picker.font_size(), area.as_size());
    let cached = FULL.with(|cache| {
        let mut cache = cache.borrow_mut();
        let entry = (key.to_owned(), size);
        if let Some(protocol) = cache.get(&entry) {
            return Some(protocol.clone());
        }
        let protocol = picker
            .new_protocol(image.clone(), size, resize)
            .map_err(|err| tracing::warn!(%err, key, "could not encode image"))
            .ok()?;
        let protocol = Rc::new(protocol);
        cache.insert(entry, protocol.clone());
        Some(protocol)
    });
    if let Some(protocol) = cached {
        let drawn = protocol.size();
        let rect = Rect {
            x: area.x + area.width.saturating_sub(drawn.width) / 2,
            y: area.y + area.height.saturating_sub(drawn.height) / 2,
            width: drawn.width.min(area.width),
            height: drawn.height.min(area.height),
        };
        frame.render_widget(Image::new(&protocol), rect);
    }
}

#[cfg(test)]
mod tests {
    use image::{Rgb, RgbImage};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;

    /// Half blocks need no terminal support, so they show which cells any
    /// protocol would cover.
    fn drawn(width: u16, height: u16, draw: impl FnOnce(&mut Frame)) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(draw).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| {
                        let cell = &buffer[(x, y)];
                        let blank = cell.symbol() == " " && cell.bg == ratatui::style::Color::Reset;
                        if blank { '.' } else { '#' }
                    })
                    .collect()
            })
            .collect()
    }

    fn image(width: u32, height: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_pixel(width, height, Rgb([200, 30, 30])))
    }

    #[test]
    fn full_size_scales_up_keeps_the_proportions_and_centres() {
        // A tall image, 1:2, in cells of 10x20 pixels: it fills the height.
        let picker = Picker::halfblocks();
        let rows = drawn(20, 6, |frame| {
            draw_full(frame, frame.area(), &picker, "tall", &image(20, 40));
        });
        assert_eq!(rows, vec![".......######......."; 6]);
    }

    #[test]
    fn inline_images_scrolled_partly_out_only_draw_what_is_visible() {
        let picker = Picker::halfblocks();
        let picture = image(120, 80);
        let size = Resize::Fit(None).size_for(&picture, picker.font_size(), Size::new(6, 3));
        assert_eq!(size, Size::new(6, 2), "fits the width, keeping 3:2");
        let rows = drawn(10, 3, |frame| {
            draw_inline(
                frame,
                frame.area(),
                &picker,
                ("scrolled", &picture, size),
                (2, -1),
            );
        });
        assert_eq!(rows, ["..######..", "..........", ".........."]);
    }
}
