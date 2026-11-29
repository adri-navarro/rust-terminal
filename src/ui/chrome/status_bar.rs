//! Bottom status bar renderer.

use crate::config::{Config, Theme};
use crate::terminal::grid::TerminalGrid;
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{STATUS_BAR_H, TabBarHitZones};
use crate::ui::font::{FontEngine, FontStyle};
use std::path::{Component, Path, PathBuf};

/// Splits `cwd` into clickable `(label, full_path)` breadcrumb segments.
/// Paths inside `home` start with `~`; paths outside start with `/`.
pub(crate) fn cwd_breadcrumbs(cwd: &str, home: Option<&Path>) -> Vec<(String, PathBuf)> {
    if cwd.is_empty() {
        return match home {
            Some(h) => vec![("~".to_string(), h.to_path_buf())],
            None => Vec::new(),
        };
    }

    let path = Path::new(cwd);
    let mut segments = Vec::new();
    if let Some(h) = home {
        if let Ok(rel) = path.strip_prefix(h) {
            let mut acc = h.to_path_buf();
            segments.push(("~".to_string(), acc.clone()));
            for comp in rel.components() {
                if let Component::Normal(name) = comp {
                    acc.push(name);
                    segments.push((name.to_string_lossy().into_owned(), acc.clone()));
                }
            }
            return segments;
        }
    }

    let mut acc = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => {
                acc.push("/");
                segments.push(("/".to_string(), acc.clone()));
            }
            Component::Normal(name) => {
                acc.push(name);
                segments.push((name.to_string_lossy().into_owned(), acc.clone()));
            }
            _ => {}
        }
    }
    segments
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_status_bar(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    grid: &TerminalGrid,
    hit_zones: &mut TabBarHitZones,
    hovered_cwd_segment: Option<usize>,
    hover_hint: Option<&str>,
) {
    let y = (height - STATUS_BAR_H) as i32;
    let h = STATUS_BAR_H as i32;
    canvas.fill_rect(0, y, width as i32, h, theme.surface);
    canvas.fill_rect(0, y, width as i32, 1, theme.border);

    let sz = 11.5f32;
    let base = y + 17;
    let mut x = 12i32;
    let max_cwd_x = (width as i32) / 2;

    // Clickable CWD breadcrumbs
    let home = dirs::home_dir();
    let segments = cwd_breadcrumbs(&grid.cwd, home.as_deref());
    if segments.is_empty() {
        x = canvas.draw_text_clipped(
            font,
            "~",
            FontStyle::Bold,
            sz,
            x,
            base,
            max_cwd_x,
            theme.info,
        );
    } else {
        let sep_w = font.measure_text("/", sz);
        for (idx, (label, seg_path)) in segments.iter().enumerate() {
            if idx > 0 {
                // Avoid double slash right after root "/"
                let prev_is_root = idx == 1 && segments[0].0 == "/";
                if !prev_is_root {
                    if x + sep_w + 4 >= max_cwd_x {
                        break;
                    }
                    x += 2;
                    x = canvas.draw_text_clipped(
                        font,
                        "/",
                        FontStyle::Regular,
                        sz,
                        x,
                        base,
                        max_cwd_x,
                        theme.fg_muted,
                    );
                    x += 2;
                }
            }

            if x >= max_cwd_x {
                break;
            }
            let is_hovered = hovered_cwd_segment == Some(idx);
            let seg_x = x;
            let color = if is_hovered {
                theme.accent
            } else {
                theme.info
            };
            x = canvas.draw_text_clipped(
                font,
                label,
                FontStyle::Bold,
                sz,
                seg_x,
                base,
                max_cwd_x,
                color,
            );
            let seg_w = (x - seg_x).max(0);
            if seg_w > 0 {
                if is_hovered {
                    canvas.fill_rect(seg_x, base + 2, seg_w, 1, theme.accent);
                }
                hit_zones.status_cwd_segments.push((
                    seg_path.clone(),
                    Rect {
                        x: seg_x - 2,
                        y,
                        w: seg_w + 4,
                        h,
                    },
                ));
            }
        }
    }

    // Git branch pill
    if !grid.git_branch.is_empty() {
        x += 10;
        let br_label = format!("git:{}", grid.git_branch);
        let bw = font.measure_text(&br_label, sz) + 14;
        canvas.fill_rounded_rect(x, y + 4, bw, h - 8, 5, theme.accent_soft, 255);
        canvas.draw_text_clipped(
            font,
            &br_label,
            FontStyle::Bold,
            sz,
            x + 7,
            base,
            x + bw - 3,
            theme.accent,
        );
    }

    // Right side metadata
    let mut rx = width as i32 - 12;
    let theme_info = format!("{}  ·  {}px", theme.name, font.size.round() as i32);
    let tw = font.measure_text(&theme_info, sz);
    rx -= tw;
    canvas.draw_text_clipped(
        font,
        &theme_info,
        FontStyle::Regular,
        sz,
        rx,
        base,
        width as i32 - 8,
        theme.fg_muted,
    );

    if let Some(hint) = hover_hint {
        let hw = font.measure_text(hint, sz);
        rx -= hw + 18;
        if rx > (width as i32) / 2 {
            canvas.draw_text_clipped(
                font,
                hint,
                FontStyle::Regular,
                sz,
                rx,
                base,
                rx + hw + 4,
                theme.accent,
            );
        }
    } else if grid.scroll_offset > 0 {
        let sc = format!("↑ {} lines", grid.scroll_offset);
        let sw = font.measure_text(&sc, sz) + 14;
        rx -= sw + 10;
        canvas.fill_rounded_rect(rx, y + 4, sw, h - 8, 5, theme.warning, 45);
        canvas.draw_text_clipped(
            font,
            &sc,
            FontStyle::Bold,
            sz,
            rx + 7,
            base,
            rx + sw - 3,
            theme.warning,
        );
    } else if cfg.shell.is_none() && rx > 420 {
        let hint = "Tab complete  ·  → accept hint";
        let hw = font.measure_text(hint, sz);
        rx -= hw + 18;
        if rx > (width as i32) / 2 {
            canvas.draw_text_clipped(
                font,
                hint,
                FontStyle::Regular,
                sz,
                rx,
                base,
                rx + hw + 4,
                theme.fg_muted,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cwd_breadcrumbs_inside_home() {
        let home = Path::new("/Users/adri");
        let segs = cwd_breadcrumbs("/Users/adri/StudioProjects/rust-terminal", Some(home));
        assert_eq!(
            segs,
            vec![
                ("~".to_string(), PathBuf::from("/Users/adri")),
                (
                    "StudioProjects".to_string(),
                    PathBuf::from("/Users/adri/StudioProjects")
                ),
                (
                    "rust-terminal".to_string(),
                    PathBuf::from("/Users/adri/StudioProjects/rust-terminal")
                ),
            ]
        );
    }

    #[test]
    fn cwd_breadcrumbs_outside_home_and_root() {
        let home = Path::new("/Users/adri");
        assert_eq!(
            cwd_breadcrumbs("/tmp/foo", Some(home)),
            vec![
                ("/".to_string(), PathBuf::from("/")),
                ("tmp".to_string(), PathBuf::from("/tmp")),
                ("foo".to_string(), PathBuf::from("/tmp/foo")),
            ]
        );
        assert_eq!(
            cwd_breadcrumbs("/", Some(home)),
            vec![("/".to_string(), PathBuf::from("/"))]
        );
        assert_eq!(
            cwd_breadcrumbs("", Some(home)),
            vec![("~".to_string(), PathBuf::from("/Users/adri"))]
        );
    }
}
