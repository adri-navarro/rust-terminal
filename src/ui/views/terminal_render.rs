//! Terminal VT100 grid and floating Tab completion popup renderer.

use crate::completer::CompletionKind;
use crate::config::{Config, Theme};
use crate::terminal::grid::{
    FLAG_BOLD, FLAG_DIM, FLAG_INVERSE, FLAG_ITALIC, FLAG_STRIKE, FLAG_UNDERLINE, FLAG_WIDE,
    FLAG_WIDE_CONT, PopupState, SearchMatch, TerminalGrid,
};
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{STATUS_BAR_H, TabBarHitZones, top_reserved_shown};
use crate::ui::font::{FontEngine, FontStyle};
use crate::ui::renderer::{HoveredLinkView, SearchBarView};

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_terminal_grid(
    canvas: &mut Canvas<'_>,
    vp_x: usize,
    vp_y: usize,
    vp_w: usize,
    vp_h: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    grid: &TerminalGrid,
    selection: Option<((usize, usize), (usize, usize))>,
    search_matches: &[SearchMatch],
    active_match: Option<usize>,
    hovered_link: Option<HoveredLinkView>,
    cursor_blink_on: bool,
    cursor_focused: bool,
) {
    let cell_w = font.cell_w;
    let cell_h = font.cell_h;
    let baseline = font.baseline;

    let norm_sel = selection.map(|(a, b)| if a <= b { (a, b) } else { (b, a) });

    for r in 0..grid.rows {
        let Some(row_cells) = grid.visible_row(r) else {
            continue;
        };
        let py = (vp_y + r * cell_h) as i32;
        if py >= (vp_y + vp_h) as i32 {
            break;
        }
        let abs_row = grid.abs_row_for_vis_row(r);

        for (c, cell) in row_cells.iter().enumerate().take(grid.cols) {
            let px = (vp_x + c * cell_w) as i32;
            if px >= (vp_x + vp_w) as i32 {
                break;
            }

            let mut fg = cell.fg.resolve(theme, true);
            let mut bg = cell.bg.resolve(theme, false);

            if cell.flags & FLAG_INVERSE != 0 {
                std::mem::swap(&mut fg, &mut bg);
            }
            if cell.flags & FLAG_DIM != 0 {
                fg = fg.dim(bg);
            }

            // Search match highlight (current match gets vivid warning fill; others get soft tint)
            if !search_matches.is_empty() {
                if let Some(m_idx) = search_matches
                    .iter()
                    .position(|m| m.abs_row == abs_row && c >= m.start_col && c < m.end_col)
                {
                    if active_match == Some(m_idx) {
                        bg = theme.warning;
                        fg = theme.bg;
                    } else {
                        bg = theme.accent_soft;
                    }
                }
            }

            let is_selected = norm_sel
                .map(|(s, e)| (r, c) >= s && (r, c) <= e)
                .unwrap_or(false);
            if is_selected {
                bg = theme.selection_bg;
            }

            if bg != theme.bg {
                canvas.fill_rect(px, py, cell_w as i32, cell_h as i32, bg);
            }

            if cell.ch != ' ' && cell.ch != '\0' && cell.flags & FLAG_WIDE_CONT == 0 {
                let style = match (cell.flags & FLAG_BOLD != 0, cell.flags & FLAG_ITALIC != 0) {
                    (true, true) => FontStyle::BoldItalic,
                    (true, false) => FontStyle::Bold,
                    (false, true) => FontStyle::Italic,
                    (false, false) => FontStyle::Regular,
                };
                canvas.draw_cell_glyph(
                    font,
                    cell.ch,
                    style,
                    px,
                    py,
                    baseline,
                    fg,
                    cell.flags & FLAG_WIDE != 0,
                );
            }

            let link_hit = hovered_link
                .filter(|hl| hl.row == r && c >= hl.start_col && c <= hl.end_col);
            if let Some(hl) = link_hit {
                let base_color = if hl.is_command {
                    theme.success
                } else if hl.is_dir {
                    theme.accent
                } else {
                    theme.info
                };
                if hl.armed {
                    canvas.fill_rect(px, py + baseline + 2, cell_w as i32, 2, base_color);
                } else {
                    canvas.fill_rect(px, py + baseline + 2, cell_w as i32, 1, base_color.dim(theme.bg));
                }
            } else if cell.flags & FLAG_UNDERLINE != 0 {
                canvas.fill_rect(px, py + baseline + 2, cell_w as i32, 1, fg);
            }
            if cell.flags & FLAG_STRIKE != 0 {
                canvas.fill_rect(px, py + (cell_h as i32) / 2, cell_w as i32, 1, fg);
            }
        }
    }

    // Cursor (only when viewing live screen)
    if grid.scroll_offset == 0 && grid.cursor_visible {
        let cx = (vp_x + grid.cursor_col * cell_w) as i32;
        let cy = (vp_y + grid.cursor_row * cell_h) as i32;
        match cursor_render_mode(&cfg.cursor_style, cfg.cursor_blink, cursor_blink_on, cursor_focused) {
            CursorRenderMode::Hidden => {}
            CursorRenderMode::HollowBlock => {
                // Unfocused block cursor: steady hollow outline (never blinks)
                let cur_cell = grid
                    .visible_row(grid.cursor_row)
                    .and_then(|row| row.get(grid.cursor_col))
                    .copied();
                let is_wide = cur_cell.is_some_and(|c| c.flags & FLAG_WIDE != 0);
                let bw = if is_wide { cell_w * 2 } else { cell_w } as i32;
                canvas.stroke_rounded_rect(cx, cy, bw, cell_h as i32, 2, theme.cursor, 140);
            }
            CursorRenderMode::Solid => match cfg.cursor_style.as_str() {
                "block" => {
                    let cur_cell = grid
                        .visible_row(grid.cursor_row)
                        .and_then(|row| row.get(grid.cursor_col))
                        .copied();
                    let is_wide = cur_cell.is_some_and(|c| c.flags & FLAG_WIDE != 0);
                    let bw = if is_wide { cell_w * 2 } else { cell_w } as i32;
                    canvas.fill_rounded_rect(cx, cy, bw, cell_h as i32, 2, theme.cursor, 230);
                    if let Some(cell) = cur_cell {
                        if cell.ch != ' ' && cell.ch != '\0' && cell.flags & FLAG_WIDE_CONT == 0 {
                            canvas.draw_cell_glyph(
                                font,
                                cell.ch,
                                FontStyle::Regular,
                                cx,
                                cy,
                                baseline,
                                theme.bg,
                                is_wide,
                            );
                        }
                    }
                }
                "underline" => {
                    canvas.fill_rounded_rect(
                        cx,
                        cy + cell_h as i32 - 3,
                        cell_w as i32,
                        3,
                        1,
                        theme.cursor,
                        255,
                    );
                }
                _ => {
                    // Sleek modern beam cursor
                    canvas.fill_rounded_rect(cx, cy + 1, 2, cell_h as i32 - 2, 1, theme.cursor, 255);
                }
            },
        }
    }

    // Minimal overlay scrollbar when scrolled up
    if !grid.is_alt_screen() && grid.scroll_offset > 0 && !grid.scrollback.is_empty() {
        let total = grid.scrollback.len() + grid.rows;
        let track_h = vp_h as f32;
        let thumb_h = ((grid.rows as f32 / total as f32) * track_h).clamp(24.0, track_h * 0.6);
        let frac = 1.0 - (grid.scroll_offset as f32 / grid.scrollback.len() as f32);
        let thumb_y = vp_y as f32 + frac * (track_h - thumb_h);
        let sx = (vp_x + vp_w + cfg.padding_x.saturating_sub(7)) as i32;
        canvas.fill_rounded_rect(sx, thumb_y as i32, 4, thumb_h as i32, 2, theme.accent, 190);
    }
}


#[allow(clippy::too_many_arguments)]
pub(crate) fn render_completion_popup(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    vp_x: usize,
    vp_y: usize,
    theme: &Theme,
    font: &mut FontEngine,
    grid: &TerminalGrid,
    popup: &PopupState,
) {
    if popup.items.is_empty() {
        return;
    }

    let max_visible = 8usize;
    let visible_count = popup.items.len().min(max_visible);
    let row_h = 26i32;
    let header_h = 26i32;
    let pad = 6i32;
    let pop_w = 340i32.min((width as i32) - 24);
    let pop_h = header_h + (visible_count as i32) * row_h + pad * 2;

    let cursor_px = (vp_x + grid.cursor_col * font.cell_w) as i32;
    let cursor_py = (vp_y + grid.cursor_row * font.cell_h) as i32;

    let mut x = cursor_px.clamp(12, (width as i32 - pop_w - 12).max(12));
    let below_y = cursor_py + font.cell_h as i32 + 4;
    let max_y = (height as i32) - STATUS_BAR_H as i32 - 8;
    let y = if below_y + pop_h <= max_y {
        below_y
    } else {
        (cursor_py - pop_h - 4).max(top_reserved_shown() as i32 + 6)
    };
    if x + pop_w > width as i32 - 10 {
        x = (width as i32 - pop_w - 10).max(10);
    }

    canvas.draw_shadow(x, y, pop_w, pop_h, 10);
    canvas.fill_rounded_rect(x, y, pop_w, pop_h, 10, theme.surface, 250);
    canvas.stroke_rounded_rect(x, y, pop_w, pop_h, 10, theme.border, 255);

    // Header
    let hdr = format!("Completions ({})", popup.items.len());
    canvas.draw_text_clipped(
        font,
        &hdr,
        FontStyle::Bold,
        11.5,
        x + 12,
        y + 17,
        x + pop_w - 100,
        theme.fg_muted,
    );
    canvas.draw_text_clipped(
        font,
        "Tab · Enter",
        FontStyle::Regular,
        11.0,
        x + pop_w - 78,
        y + 17,
        x + pop_w - 10,
        theme.fg_muted,
    );
    canvas.fill_rect(x + 8, y + header_h, pop_w - 16, 1, theme.border);

    // Compute scroll window
    let start_idx = if popup.selected >= max_visible {
        popup.selected + 1 - max_visible
    } else {
        0
    };

    for (vi, item) in popup.items.iter().skip(start_idx).take(visible_count).enumerate() {
        let real_idx = start_idx + vi;
        let ry = y + header_h + pad + (vi as i32) * row_h;
        let is_sel = real_idx == popup.selected;

        if is_sel {
            canvas.fill_rounded_rect(x + 6, ry, pop_w - 12, row_h - 2, 6, theme.accent_soft, 255);
            canvas.fill_rounded_rect(x + 6, ry + 4, 3, row_h - 10, 1, theme.accent, 255);
        }

        let badge_color = match item.kind {
            CompletionKind::Dir => theme.info,
            CompletionKind::Builtin => theme.accent,
            CompletionKind::Command => theme.success,
            CompletionKind::Alias => theme.warning,
            CompletionKind::EnvVar => theme.ansi[6],
            CompletionKind::File => theme.fg_muted,
        };

        // Type badge pill
        canvas.fill_rounded_rect(x + 14, ry + 4, 38, row_h - 10, 4, badge_color, 40);
        canvas.draw_text_clipped(
            font,
            item.kind.badge(),
            FontStyle::Bold,
            10.5,
            x + 19,
            ry + 16,
            x + 50,
            badge_color,
        );

        // Label
        canvas.draw_text_clipped(
            font,
            &item.label,
            if is_sel { FontStyle::Bold } else { FontStyle::Regular },
            13.0,
            x + 60,
            ry + 17,
            x + pop_w - 14,
            if is_sel { theme.fg } else { theme.fg.dim(theme.surface) },
        );
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_search_bar(
    canvas: &mut Canvas<'_>,
    width: usize,
    vp_y: usize,
    theme: &Theme,
    font: &mut FontEngine,
    view: &SearchBarView<'_>,
    zones: &mut TabBarHitZones,
) {
    let bar_w = 380i32.min((width as i32) - 24).max(240);
    let bar_h = 36i32;
    let x = (width as i32) - bar_w - 14;
    let y = (vp_y as i32) + 8;

    let bar_rect = Rect {
        x,
        y,
        w: bar_w,
        h: bar_h,
    };
    zones.search_bar = Some(bar_rect);

    canvas.draw_shadow(x, y, bar_w, bar_h, 8);
    canvas.fill_rounded_rect(x, y, bar_w, bar_h, 8, theme.surface, 250);
    canvas.stroke_rounded_rect(x, y, bar_w, bar_h, 8, theme.accent, 220);

    // Right-aligned buttons: [×] [↓] [↑] [Aa]
    let btn_h = 24i32;
    let btn_y = y + (bar_h - btn_h) / 2;
    let close_r = Rect { x: x + bar_w - 30, y: btn_y, w: 24, h: btn_h };
    let next_r = Rect { x: close_r.x - 26, y: btn_y, w: 24, h: btn_h };
    let prev_r = Rect { x: next_r.x - 26, y: btn_y, w: 24, h: btn_h };
    let case_r = Rect { x: prev_r.x - 32, y: btn_y, w: 28, h: btn_h };

    zones.search_close_btn = Some(close_r);
    zones.search_next_btn = Some(next_r);
    zones.search_prev_btn = Some(prev_r);
    zones.search_case_btn = Some(case_r);

    // Case sensitivity toggle pill
    let case_bg = if view.case_sensitive { theme.accent_soft } else { theme.surface_alt };
    let case_fg = if view.case_sensitive { theme.accent } else { theme.fg_muted };
    canvas.fill_rounded_rect(case_r.x, case_r.y, case_r.w, case_r.h, 5, case_bg, 255);
    canvas.draw_text_clipped(
        font,
        "Aa",
        FontStyle::Bold,
        11.5,
        case_r.x + 5,
        case_r.y + 16,
        case_r.x + case_r.w - 2,
        case_fg,
    );

    // Prev / Next / Close
    for (rect, label, sz) in [(prev_r, "↑", 14.0), (next_r, "↓", 14.0), (close_r, "×", 16.0)] {
        canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 5, theme.surface_alt, 200);
        let tw = font.measure_text(label, sz);
        canvas.draw_text_clipped(
            font,
            label,
            FontStyle::Regular,
            sz,
            rect.x + (rect.w - tw) / 2,
            rect.y + 17,
            rect.x + rect.w,
            theme.fg_muted,
        );
    }

    // Match counter
    let count_str = if view.query.is_empty() {
        String::new()
    } else if view.total_matches == 0 {
        "0/0".to_string()
    } else {
        format!("{}/{}", view.current_match + 1, view.total_matches)
    };
    let count_w = if count_str.is_empty() {
        0
    } else {
        font.measure_text(&count_str, 11.5) + 8
    };
    let count_x = case_r.x - count_w - 4;
    if !count_str.is_empty() {
        let count_color = if view.total_matches == 0 {
            theme.danger
        } else {
            theme.fg_muted
        };
        canvas.draw_text_clipped(
            font,
            &count_str,
            FontStyle::Regular,
            11.5,
            count_x,
            y + 22,
            case_r.x - 4,
            count_color,
        );
    }

    // Input text + cursor
    let tx = x + 12;
    let max_x = count_x - 6;
    if view.query.is_empty() {
        canvas.draw_text_clipped(
            font,
            "Find in scrollback...",
            FontStyle::Regular,
            13.0,
            tx,
            y + 22,
            max_x,
            theme.fg_muted,
        );
    } else {
        canvas.draw_text_clipped(
            font,
            view.query,
            FontStyle::Regular,
            13.0,
            tx,
            y + 22,
            max_x,
            theme.fg,
        );
    }
    if view.cursor_blink_on {
        let prefix = &view.query[..view.cursor.min(view.query.len())];
        let cx = (tx + font.measure_text(prefix, 13.0)).min(max_x - 2);
        canvas.fill_rect(cx, y + 9, 2, 18, theme.cursor);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CursorRenderMode {
    Hidden,
    Solid,
    HollowBlock,
}

pub(crate) fn cursor_render_mode(
    cursor_style: &str,
    cursor_blink: bool,
    cursor_blink_on: bool,
    cursor_focused: bool,
) -> CursorRenderMode {
    if cursor_focused {
        if !cursor_blink || cursor_blink_on {
            CursorRenderMode::Solid
        } else {
            CursorRenderMode::Hidden
        }
    } else if cursor_style == "block" {
        CursorRenderMode::HollowBlock
    } else {
        CursorRenderMode::Hidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unfocused_cursor_never_blinks() {
        for blink in [false, true] {
            for blink_on in [false, true] {
                assert_eq!(
                    cursor_render_mode("beam", blink, blink_on, false),
                    CursorRenderMode::Hidden
                );
                assert_eq!(
                    cursor_render_mode("underline", blink, blink_on, false),
                    CursorRenderMode::Hidden
                );
                assert_eq!(
                    cursor_render_mode("block", blink, blink_on, false),
                    CursorRenderMode::HollowBlock
                );
            }
        }
    }

    #[test]
    fn focused_cursor_blinks_when_enabled_and_stays_solid_when_disabled() {
        for style in ["beam", "underline", "block"] {
            assert_eq!(
                cursor_render_mode(style, true, true, true),
                CursorRenderMode::Solid
            );
            assert_eq!(
                cursor_render_mode(style, true, false, true),
                CursorRenderMode::Hidden
            );
            assert_eq!(
                cursor_render_mode(style, false, false, true),
                CursorRenderMode::Solid
            );
        }
    }
}


