//! Labelled single-line text field shared by the inline forms (Commands, Servers).

use crate::config::Theme;
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::font::{FontEngine, FontStyle};

/// Draws a field with its label above `rect`. `s` is the view's font scale (font size / 18).
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_text_field(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    label: &str,
    placeholder: &str,
    text: &str,
    cursor: usize,
    rect: Rect,
    focused: bool,
    cursor_blink_on: bool,
    s: f32,
) {
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;
    canvas.draw_text_clipped(
        font,
        label,
        FontStyle::Bold,
        fs(17.0),
        rect.x,
        rect.y - 8,
        rect.x + rect.w,
        if focused { theme.accent } else { theme.fg_muted },
    );
    canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 6, theme.bg, 255);
    canvas.stroke_rounded_rect(
        rect.x,
        rect.y,
        rect.w,
        rect.h,
        6,
        if focused { theme.accent } else { theme.border },
        255,
    );
    let text_base = rect.y + sc(28).max(18);
    if text.is_empty() && !focused {
        canvas.draw_text_clipped(
            font,
            placeholder,
            FontStyle::Italic,
            fs(18.5),
            rect.x + 10,
            text_base,
            rect.x + rect.w - 10,
            theme.fg_muted,
        );
    } else {
        let max_text_w = (rect.w - 24).max(1);
        let (shown, cursor_px) =
            crate::ui::text_input::visible_slice_for_cursor(text, cursor, font, fs(18.5), max_text_w);
        canvas.draw_text_clipped(
            font,
            shown,
            FontStyle::Regular,
            fs(18.5),
            rect.x + 10,
            text_base,
            rect.x + rect.w - 10,
            theme.fg,
        );
        if focused && cursor_blink_on {
            canvas.fill_rect(
                (rect.x + 10 + cursor_px).min(rect.x + rect.w - 6),
                rect.y + 7,
                2,
                (rect.h - 14).max(12),
                theme.accent,
            );
        }
    }
}
