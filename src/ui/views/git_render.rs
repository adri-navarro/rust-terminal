//! Git & GitHub Projects tab renderer.

use crate::config::{Config, Rgb, Theme};
use crate::git::{CiStatus, GitFilter, GitSort, RepoInfo, format_relative_time};
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{STATUS_BAR_H, TabBarHitZones, top_reserved};
use crate::ui::font::{FontEngine, FontStyle};
use crate::ui::renderer::GitViewState;

fn shorten_home(path: &std::path::Path) -> String {
    let s = path.to_string_lossy();
    if let Some(home) = dirs::home_dir() {
        let hs = home.to_string_lossy();
        if let Some(rest) = s.strip_prefix(hs.as_ref()) {
            return format!("~{rest}");
        }
    }
    s.to_string()
}

fn ci_color(status: CiStatus, theme: &Theme) -> Rgb {
    match status {
        CiStatus::Success => theme.success,
        CiStatus::Failure => theme.danger,
        CiStatus::Pending => theme.warning,
        CiStatus::Unknown => theme.fg_muted,
    }
}

fn draw_pill(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    x: i32,
    y: i32,
    h: i32,
    text: &str,
    font_size: f32,
    bg: Rgb,
    bg_alpha: u8,
    fg: Rgb,
    border: Option<Rgb>,
) -> i32 {
    let tw = font.measure_text(text, font_size);
    let w = tw + 14;
    canvas.fill_rounded_rect(x, y, w, h, 5, bg, bg_alpha);
    if let Some(b) = border {
        canvas.stroke_rounded_rect(x, y, w, h, 5, b, 180);
    }
    let baseline = y + (h + (font_size * 0.72).round() as i32) / 2 - 1;
    canvas.draw_text_clipped(font, text, FontStyle::Bold, font_size, x + 7, baseline, x + w - 4, fg);
    w
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_git_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    gv: &GitViewState<'_>,
    hit_zones: &mut TabBarHitZones,
) {
    let s = (cfg.git_font_size.clamp(9.0, 36.0)) / 18.0;
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;

    let top = top_reserved(cfg) as i32;
    let bottom = if cfg.show_status_bar { STATUS_BAR_H as i32 } else { 0 };
    let pad = 18i32;
    let content_x = pad;
    let content_w = (width as i32 - pad * 2).max(360);
    let content_bottom = (height as i32 - bottom - 12).max(top + 220);

    // ── Header bar ──────────────────────────────────────────────────────────
    let hy = top + 14;
    let btn_h = sc(34).max(24);
    let btn_base = hy + 4 + sc(22).max(15);

    let mut rx = content_x + content_w;

    // Refresh button
    let ref_label = if gv.scanning { "Scanning..." } else { "Refresh (Alt+R)" };
    let ref_w = font.measure_text(ref_label, fs(16.0)) + 20;
    rx -= ref_w;
    let ref_rect = Rect { x: rx, y: hy + 4, w: ref_w, h: btn_h };
    canvas.fill_rounded_rect(ref_rect.x, ref_rect.y, ref_rect.w, ref_rect.h, 6, theme.surface_alt, 255);
    canvas.stroke_rounded_rect(ref_rect.x, ref_rect.y, ref_rect.w, ref_rect.h, 6, theme.border, 200);
    canvas.draw_text_clipped(
        font,
        ref_label,
        FontStyle::Bold,
        fs(16.0),
        ref_rect.x + 10,
        btn_base,
        ref_rect.x + ref_rect.w - 4,
        if gv.scanning { theme.fg_muted } else { theme.fg },
    );
    hit_zones.git_refresh_btn = Some(ref_rect);

    // Fetch All button
    rx -= 8;
    let fa_label = if gv.action_running { "Working..." } else { "Fetch All" };
    let fa_w = font.measure_text(fa_label, fs(16.0)) + 20;
    rx -= fa_w;
    let fa_rect = Rect { x: rx, y: hy + 4, w: fa_w, h: btn_h };
    canvas.fill_rounded_rect(fa_rect.x, fa_rect.y, fa_rect.w, fa_rect.h, 6, theme.surface_alt, 255);
    canvas.stroke_rounded_rect(fa_rect.x, fa_rect.y, fa_rect.w, fa_rect.h, 6, theme.border, 200);
    canvas.draw_text_clipped(
        font,
        fa_label,
        FontStyle::Bold,
        fs(16.0),
        fa_rect.x + 10,
        btn_base,
        fa_rect.x + fa_rect.w - 4,
        if gv.action_running { theme.fg_muted } else { theme.info },
    );
    hit_zones.git_fetch_all_btn = Some(fa_rect);

    // Directories button
    rx -= 8;
    let dirs_label = if gv.scan_roots.is_empty() {
        "+ Add Dir".to_string()
    } else {
        format!("Dirs ({})", gv.scan_roots.len())
    };
    let dirs_w = font.measure_text(&dirs_label, fs(16.0)) + 20;
    rx -= dirs_w;
    let dirs_rect = Rect { x: rx, y: hy + 4, w: dirs_w, h: btn_h };
    let dirs_highlight = gv.dirs_form.is_some() || gv.scan_roots.is_empty();
    canvas.fill_rounded_rect(
        dirs_rect.x,
        dirs_rect.y,
        dirs_rect.w,
        dirs_rect.h,
        6,
        if dirs_highlight { theme.accent_soft } else { theme.surface_alt },
        255,
    );
    canvas.stroke_rounded_rect(
        dirs_rect.x,
        dirs_rect.y,
        dirs_rect.w,
        dirs_rect.h,
        6,
        if dirs_highlight { theme.accent } else { theme.border },
        210,
    );
    canvas.draw_text_clipped(
        font,
        &dirs_label,
        FontStyle::Bold,
        fs(16.0),
        dirs_rect.x + 10,
        btn_base,
        dirs_rect.x + dirs_rect.w - 4,
        if dirs_highlight { theme.accent } else { theme.fg },
    );
    hit_zones.git_dirs_btn = Some(dirs_rect);

    let header_max_x = (rx - 12).max(content_x + 180);
    canvas.draw_text_clipped(
        font,
        "Git & GitHub Projects",
        FontStyle::Bold,
        fs(24.0),
        content_x,
        hy + sc(23),
        header_max_x,
        theme.fg,
    );

    let sub_y = hy + sc(46);
    if gv.scan_roots.is_empty() {
        canvas.draw_text_clipped(
            font,
            "No search directories configured  ·  click '+ Add Dir' or press Alt+D",
            FontStyle::Regular,
            fs(14.5),
            content_x,
            sub_y,
            content_x + content_w,
            theme.fg_muted,
        );
    } else if let Some(snap) = gv.snapshot {
        let gh_status = if !snap.gh_available {
            "gh CLI not found"
        } else if snap.gh_loading {
            "GitHub syncing..."
        } else if snap.gh_authenticated {
            "GitHub connected"
        } else {
            "gh not logged in"
        };
        let dir_word = if gv.scan_roots.len() == 1 { "dir" } else { "dirs" };
        let sub = format!(
            "{} repos  ·  {} dirty  ·  {} unpushed  ·  {} open PRs  ·  {} {}  ·  {}",
            snap.repos.len(),
            snap.dirty_count(),
            snap.unpushed_count(),
            snap.total_open_prs(),
            gv.scan_roots.len(),
            dir_word,
            gh_status,
        );
        canvas.draw_text_clipped(
            font,
            &sub,
            FontStyle::Regular,
            fs(14.5),
            content_x,
            sub_y,
            content_x + content_w,
            theme.fg_muted,
        );
    } else {
        canvas.draw_text_clipped(
            font,
            "Scanning configured directories...",
            FontStyle::Regular,
            fs(14.5),
            content_x,
            sub_y,
            content_x + content_w,
            theme.fg_muted,
        );
    }

    // ── Optional Scan Directories manager panel ─────────────────────────────
    let mut bar_y = sub_y + sc(14);
    if let Some(ref form) = gv.dirs_form {
        let inner_x = content_x + 14;
        let inner_w = content_w - 28;
        let chip_h = sc(26).max(20);
        let chip_gap = 6i32;

        // Precompute chip wrapping so we know the exact card height.
        let mut chip_layouts: Vec<(usize, String, i32, i32, i32, i32)> = Vec::new();
        let mut cx_off = 0i32;
        let mut cy_row = 0i32;
        let x_btn_w = font.measure_text("×", fs(14.0)) + 12;
        for (idx, raw) in gv.scan_roots.iter().enumerate() {
            let expanded = crate::commands::expand_directory(raw);
            let label = shorten_home(&expanded);
            let label_w = font.measure_text(&label, fs(13.5));
            let chip_w = (label_w + 16 + x_btn_w).min(inner_w);
            if cx_off > 0 && cx_off + chip_w > inner_w {
                cx_off = 0;
                cy_row += 1;
            }
            chip_layouts.push((idx, label, cx_off, cy_row, chip_w, x_btn_w));
            cx_off += chip_w + chip_gap;
        }
        let chip_rows = if gv.scan_roots.is_empty() { 1 } else { (cy_row + 1) as usize };
        let chips_block_h = (chip_rows as i32) * (chip_h + 6) + 8;

        let field_h = sc(36).max(26);
        let form_btn_h = sc(30).max(22);
        let err_h = if form.error.is_some() { sc(22) } else { 0 };
        let form_h = sc(40) + field_h + sc(10) + form_btn_h + err_h + 14 + chips_block_h + 8;

        canvas.fill_rounded_rect(content_x, bar_y, content_w, form_h, 10, theme.surface, 255);
        canvas.stroke_rounded_rect(content_x, bar_y, content_w, form_h, 10, theme.accent, 220);

        // Panel title + hint
        canvas.draw_text_clipped(
            font,
            "SCAN DIRECTORIES",
            FontStyle::Bold,
            fs(16.0),
            inner_x,
            bar_y + sc(24),
            inner_x + 260,
            theme.accent,
        );
        let paste = if cfg!(target_os = "macos") { "Cmd+V" } else { "Ctrl+V" };
        let fhint = format!("Tab complete dir  ·  {paste} paste  ·  Enter add  ·  Esc close");
        let fhw = font.measure_text(&fhint, fs(13.5));
        if content_w > fhw + 260 {
            canvas.draw_text_clipped(
                font,
                &fhint,
                FontStyle::Regular,
                fs(13.5),
                content_x + content_w - fhw - 14,
                bar_y + sc(24),
                content_x + content_w - 10,
                theme.fg_muted,
            );
        }

        // Input field
        let field_y = bar_y + sc(36);
        let field = Rect { x: inner_x, y: field_y, w: inner_w, h: field_h };
        canvas.fill_rounded_rect(field.x, field.y, field.w, field.h, 6, theme.bg, 255);
        canvas.stroke_rounded_rect(field.x, field.y, field.w, field.h, 6, theme.accent, 240);
        let text_base = field.y + (field.h + (fs(16.0) * 0.72).round() as i32) / 2 - 1;
        if form.dir_input.is_empty() {
            canvas.draw_text_clipped(
                font,
                "~/StudioProjects or /path/to/projects",
                FontStyle::Regular,
                fs(15.5),
                field.x + 10,
                text_base,
                field.x + field.w - 10,
                theme.fg_muted,
            );
            if gv.cursor_blink_on {
                canvas.fill_rect(
                    field.x + 10,
                    field.y + 6,
                    2,
                    (field_h - 12).max(12),
                    theme.accent,
                );
            }
        } else {
            let max_text_w = (field.w - 24).max(1);
            let (shown, cursor_px) = crate::ui::text_input::visible_slice_for_cursor(
                form.dir_input,
                form.dir_cursor,
                font,
                fs(16.0),
                max_text_w,
            );
            canvas.draw_text_clipped(
                font,
                shown,
                FontStyle::Regular,
                fs(16.0),
                field.x + 10,
                text_base,
                field.x + field.w - 10,
                theme.fg,
            );
            if gv.cursor_blink_on {
                canvas.fill_rect(
                    (field.x + 10 + cursor_px).min(field.x + field.w - 6),
                    field.y + 6,
                    2,
                    (field_h - 12).max(12),
                    theme.accent,
                );
            }
        }
        hit_zones.git_dir_form_field = Some(field);

        // Validation status + buttons row
        let row_y = field_y + field_h + sc(10);
        let row_base = row_y + (form_btn_h + (fs(14.5) * 0.72).round() as i32) / 2 - 1;

        let mut bx = content_x + content_w - 14;
        let done_w = font.measure_text("Done", fs(15.0)) + 20;
        bx -= done_w;
        let done_r = Rect { x: bx, y: row_y, w: done_w, h: form_btn_h };
        canvas.fill_rounded_rect(done_r.x, done_r.y, done_r.w, done_r.h, 6, theme.surface_alt, 255);
        canvas.stroke_rounded_rect(done_r.x, done_r.y, done_r.w, done_r.h, 6, theme.border, 200);
        canvas.draw_text_clipped(
            font,
            "Done",
            FontStyle::Bold,
            fs(15.0),
            done_r.x + 10,
            row_base,
            done_r.x + done_r.w - 4,
            theme.fg_muted,
        );
        hit_zones.git_dir_form_close_btn = Some(done_r);

        let add_lbl = "+ Add";
        let add_w = font.measure_text(add_lbl, fs(15.0)) + 20;
        bx -= add_w + 8;
        let add_r = Rect { x: bx, y: row_y, w: add_w, h: form_btn_h };
        canvas.fill_rounded_rect(add_r.x, add_r.y, add_r.w, add_r.h, 6, theme.accent_soft, 255);
        canvas.stroke_rounded_rect(add_r.x, add_r.y, add_r.w, add_r.h, 6, theme.success, 210);
        canvas.draw_text_clipped(
            font,
            add_lbl,
            FontStyle::Bold,
            fs(15.0),
            add_r.x + 10,
            row_base,
            add_r.x + add_r.w - 4,
            theme.success,
        );
        hit_zones.git_dir_form_add_btn = Some(add_r);

        let (det, det_col) = if form.dir_input.trim().is_empty() {
            (
                "Type a directory path and press Enter to add it (Tab autocompletes)".to_string(),
                theme.fg_muted,
            )
        } else if form.dir_exists {
            ("✔ Directory exists".to_string(), theme.success)
        } else {
            ("✖ Directory does not exist".to_string(), theme.danger)
        };
        canvas.draw_text_clipped(
            font,
            &det,
            FontStyle::Regular,
            fs(14.5),
            inner_x,
            row_base,
            bx - 12,
            det_col,
        );

        let mut next_y = row_y + form_btn_h;
        if let Some(err) = form.error {
            canvas.draw_text_clipped(
                font,
                err,
                FontStyle::Bold,
                fs(14.0),
                inner_x,
                next_y + sc(18),
                content_x + content_w - 14,
                theme.danger,
            );
            next_y += err_h;
        }

        // Divider + configured directory chips
        let div_y = next_y + 8;
        canvas.fill_rect(inner_x, div_y, inner_w, 1, theme.border);
        let chips_y = div_y + 8;

        if gv.scan_roots.is_empty() {
            canvas.draw_text_clipped(
                font,
                "No directories configured yet. Only directories listed here will be scanned.",
                FontStyle::Italic,
                fs(14.0),
                inner_x,
                chips_y + sc(16),
                inner_x + inner_w,
                theme.fg_muted,
            );
        } else {
            for (idx, label, cx_off, row_idx, chip_w, xw) in chip_layouts {
                let chip_x = inner_x + cx_off;
                let chip_y = chips_y + row_idx * (chip_h + 6);
                let chip_r = Rect { x: chip_x, y: chip_y, w: chip_w, h: chip_h };
                canvas.fill_rounded_rect(chip_r.x, chip_r.y, chip_r.w, chip_r.h, 6, theme.surface_alt, 255);
                canvas.stroke_rounded_rect(chip_r.x, chip_r.y, chip_r.w, chip_r.h, 6, theme.border, 200);

                let chip_base = chip_y + (chip_h + (fs(13.5) * 0.72).round() as i32) / 2 - 1;
                let x_rect = Rect {
                    x: chip_r.x + chip_r.w - xw,
                    y: chip_r.y,
                    w: xw,
                    h: chip_r.h,
                };
                canvas.draw_text_clipped(
                    font,
                    &label,
                    FontStyle::Regular,
                    fs(13.5),
                    chip_r.x + 8,
                    chip_base,
                    x_rect.x - 2,
                    theme.fg,
                );
                canvas.draw_text_clipped(
                    font,
                    "×",
                    FontStyle::Bold,
                    fs(14.5),
                    x_rect.x + 4,
                    chip_base,
                    x_rect.x + x_rect.w,
                    theme.danger,
                );
                hit_zones.git_dir_remove_btns.push((idx, x_rect));
            }
        }

        bar_y += form_h + 12;
    }

    // ── Toolbar row: Search box + Filter pills + Sort pills ────────────────
    let bar_h = sc(32).max(24);
    let bar_base = bar_y + (bar_h + (fs(15.0) * 0.72).round() as i32) / 2 - 1;

    // Right side: Sort pills
    let mut tx = content_x + content_w;
    for &sort_mode in GitSort::ALL.iter().rev() {
        let lbl = sort_mode.label();
        let sw = font.measure_text(lbl, fs(14.5)) + 16;
        tx -= sw + 4;
        let sr = Rect { x: tx, y: bar_y, w: sw, h: bar_h };
        let active = gv.sort == sort_mode;
        canvas.fill_rounded_rect(
            sr.x,
            sr.y,
            sr.w,
            sr.h,
            6,
            if active { theme.accent_soft } else { theme.surface },
            255,
        );
        canvas.stroke_rounded_rect(
            sr.x,
            sr.y,
            sr.w,
            sr.h,
            6,
            if active { theme.accent } else { theme.border },
            200,
        );
        canvas.draw_text_clipped(
            font,
            lbl,
            if active { FontStyle::Bold } else { FontStyle::Regular },
            fs(14.5),
            sr.x + 8,
            bar_base,
            sr.x + sr.w - 4,
            if active { theme.accent } else { theme.fg_muted },
        );
        hit_zones.git_sort_btns.push((sort_mode, sr));
    }

    tx -= 12;

    // Filter pills
    for &fmode in GitFilter::ALL.iter().rev() {
        let lbl = fmode.label();
        let fw = font.measure_text(lbl, fs(14.5)) + 16;
        tx -= fw + 4;
        let fr = Rect { x: tx, y: bar_y, w: fw, h: bar_h };
        let active = gv.filter == fmode;
        canvas.fill_rounded_rect(
            fr.x,
            fr.y,
            fr.w,
            fr.h,
            6,
            if active { theme.accent_soft } else { theme.surface },
            255,
        );
        canvas.stroke_rounded_rect(
            fr.x,
            fr.y,
            fr.w,
            fr.h,
            6,
            if active { theme.accent } else { theme.border },
            200,
        );
        canvas.draw_text_clipped(
            font,
            lbl,
            if active { FontStyle::Bold } else { FontStyle::Regular },
            fs(14.5),
            fr.x + 8,
            bar_base,
            fr.x + fr.w - 4,
            if active { theme.accent } else { theme.fg_muted },
        );
        hit_zones.git_filter_btns.push((fmode, fr));
    }

    // Left side: Filter search box
    let search_w = (tx - content_x - 10).max(140);
    canvas.fill_rounded_rect(content_x, bar_y, search_w, bar_h, 6, theme.surface, 255);
    canvas.stroke_rounded_rect(
        content_x,
        bar_y,
        search_w,
        bar_h,
        6,
        if gv.query.is_empty() { theme.border } else { theme.accent },
        210,
    );
    let qx = content_x + 10;
    if gv.query.is_empty() {
        canvas.draw_text_clipped(
            font,
            "Type to filter repos or branches...",
            FontStyle::Regular,
            fs(14.5),
            qx,
            bar_base,
            content_x + search_w - 8,
            theme.fg_muted,
        );
    } else {
        canvas.draw_text_clipped(
            font,
            gv.query,
            FontStyle::Regular,
            fs(15.0),
            qx,
            bar_base,
            content_x + search_w - 8,
            theme.fg,
        );
        if gv.cursor_blink_on {
            let prefix = &gv.query[..gv.query_cursor.min(gv.query.len())];
            let cx = (qx + font.measure_text(prefix, fs(15.0))).min(content_x + search_w - 6);
            canvas.fill_rect(cx, bar_y + 6, 2, bar_h - 12, theme.accent);
        }
    }

    // ── Main split body ────────────────────────────────────────────────────
    let body_y = bar_y + bar_h + 12;
    let footer_h = sc(24).max(18);
    let body_h = (content_bottom - body_y - footer_h - 6).max(120);

    let split = content_w >= 780;
    let gap = 14i32;
    let list_w = if split { (content_w * 56) / 100 } else { content_w };
    let detail_x = content_x + list_w + gap;
    let detail_w = content_w - list_w - gap;

    // Left pane container
    let list_rect = Rect { x: content_x, y: body_y, w: list_w, h: body_h };
    canvas.fill_rounded_rect(list_rect.x, list_rect.y, list_rect.w, list_rect.h, 8, theme.surface, 255);
    canvas.stroke_rounded_rect(list_rect.x, list_rect.y, list_rect.w, list_rect.h, 8, theme.border, 170);
    hit_zones.git_list_area = Some(list_rect);

    let row_h = sc(60).max(46);
    let inner_pad = 8i32;
    let max_rows = ((list_rect.h - inner_pad * 2) / row_h).max(1) as usize;
    hit_zones.git_page_rows = max_rows;

    let Some(snap) = gv.snapshot else {
        canvas.draw_text_clipped(
            font,
            "Discovering local git repositories...",
            FontStyle::Regular,
            fs(16.0),
            list_rect.x + 18,
            list_rect.y + 38,
            list_rect.x + list_rect.w - 18,
            theme.fg_muted,
        );
        return;
    };

    if gv.visible.is_empty() {
        if gv.scan_roots.is_empty() {
            canvas.draw_text_clipped(
                font,
                "No search directories configured.",
                FontStyle::Bold,
                fs(16.0),
                list_rect.x + 18,
                list_rect.y + 36,
                list_rect.x + list_rect.w - 18,
                theme.fg,
            );
            canvas.draw_text_clipped(
                font,
                "Add the folders you want to scan instead of searching all directories.",
                FontStyle::Regular,
                fs(14.5),
                list_rect.x + 18,
                list_rect.y + 36 + sc(26),
                list_rect.x + list_rect.w - 18,
                theme.fg_muted,
            );
            if gv.dirs_form.is_none() {
                let cta_lbl = "+ Add Directory (Alt+D)";
                let cta_w = font.measure_text(cta_lbl, fs(15.0)) + 24;
                let cta_h = sc(34).max(26);
                let cta_r = Rect {
                    x: list_rect.x + 18,
                    y: list_rect.y + 36 + sc(42),
                    w: cta_w,
                    h: cta_h,
                };
                canvas.fill_rounded_rect(cta_r.x, cta_r.y, cta_r.w, cta_r.h, 6, theme.accent_soft, 255);
                canvas.stroke_rounded_rect(cta_r.x, cta_r.y, cta_r.w, cta_r.h, 6, theme.accent, 220);
                let cta_base = cta_r.y + (cta_r.h + (fs(15.0) * 0.72).round() as i32) / 2 - 1;
                canvas.draw_text_clipped(
                    font,
                    cta_lbl,
                    FontStyle::Bold,
                    fs(15.0),
                    cta_r.x + 12,
                    cta_base,
                    cta_r.x + cta_r.w - 6,
                    theme.accent,
                );
                hit_zones.git_empty_add_dir_btn = Some(cta_r);
            }
        } else {
            let msg = if snap.repos.is_empty() {
                "No git repositories found in the configured directories."
            } else {
                "No repositories match the current filter."
            };
            canvas.draw_text_clipped(
                font,
                msg,
                FontStyle::Regular,
                fs(15.5),
                list_rect.x + 18,
                list_rect.y + 38,
                list_rect.x + list_rect.w - 18,
                theme.fg_muted,
            );
        }
    } else {
        let start = gv.scroll.min(gv.visible.len().saturating_sub(1));
        let end = (start + max_rows).min(gv.visible.len());
        let mut ry = list_rect.y + inner_pad;

        for (vis_idx, &repo_idx) in gv.visible[start..end].iter().enumerate() {
            let abs_vis = start + vis_idx;
            let repo = &snap.repos[repo_idx];
            let selected = abs_vis == gv.selected;

            let rr = Rect {
                x: list_rect.x + inner_pad,
                y: ry,
                w: list_rect.w - inner_pad * 2,
                h: row_h - 4,
            };

            if selected {
                canvas.fill_rounded_rect(rr.x, rr.y, rr.w, rr.h, 7, theme.accent_soft, 210);
                canvas.stroke_rounded_rect(rr.x, rr.y, rr.w, rr.h, 7, theme.accent, 210);
            } else if abs_vis % 2 == 1 {
                canvas.fill_rounded_rect(rr.x, rr.y, rr.w, rr.h, 7, theme.surface_alt, 110);
            }

            // Left accent status bar
            let bar_col = if !repo.has_git {
                theme.fg_muted
            } else if repo.is_dirty() {
                theme.warning
            } else if repo.has_unpushed() {
                theme.info
            } else {
                theme.success
            };
            canvas.fill_rounded_rect(rr.x + 4, rr.y + 8, 3, rr.h - 16, 1, bar_col, 230);

            // Row line 1: Repo name + branch pill + right-side badges
            let line1_base = rr.y + sc(22).max(16);
            let mut right_x = rr.x + rr.w - 10;

            // Relative time on far right
            let rel = format_relative_time(repo.last_commit_epoch, snap.scanned_at_epoch);
            let rel_w = font.measure_text(&rel, fs(13.0));
            right_x -= rel_w;
            canvas.draw_text_clipped(
                font,
                &rel,
                FontStyle::Regular,
                fs(13.0),
                right_x,
                line1_base,
                rr.x + rr.w - 6,
                theme.fg_muted,
            );

            // GitHub CI dot + PR pill if available
            if let Some(ref gh) = repo.github {
                if !gh.open_prs.is_empty() {
                    let pr_lbl = format!("{} PR", gh.open_prs.len());
                    let pw = font.measure_text(&pr_lbl, fs(12.5)) + 14;
                    right_x -= pw + 8;
                    draw_pill(
                        canvas,
                        font,
                        right_x,
                        rr.y + sc(7).max(4),
                        sc(20).max(16),
                        &pr_lbl,
                        fs(12.5),
                        theme.accent_soft,
                        230,
                        theme.accent,
                        Some(theme.accent),
                    );
                }
                if gh.ci_status != CiStatus::Unknown {
                    right_x -= 14;
                    canvas.fill_rounded_rect(
                        right_x,
                        rr.y + sc(13).max(9),
                        8,
                        8,
                        4,
                        ci_color(gh.ci_status, theme),
                        255,
                    );
                }
            }

            // Dirty / ahead-behind summary pill
            let mut status_parts = Vec::new();
            if repo.staged > 0 {
                status_parts.push(format!("+{}", repo.staged));
            }
            if repo.modified > 0 {
                status_parts.push(format!("~{}", repo.modified));
            }
            if repo.untracked > 0 {
                status_parts.push(format!("?{}", repo.untracked));
            }
            if repo.ahead > 0 {
                status_parts.push(format!("↑{}", repo.ahead));
            }
            if repo.behind > 0 {
                status_parts.push(format!("↓{}", repo.behind));
            }
            if !status_parts.is_empty() {
                let st = status_parts.join(" ");
                let sw = font.measure_text(&st, fs(12.5)) + 14;
                if right_x - sw - 8 > rr.x + 140 {
                    right_x -= sw + 8;
                    let pill_fg = if repo.is_dirty() { theme.warning } else { theme.info };
                    draw_pill(
                        canvas,
                        font,
                        right_x,
                        rr.y + sc(7).max(4),
                        sc(20).max(16),
                        &st,
                        fs(12.5),
                        theme.bg,
                        210,
                        pill_fg,
                        Some(theme.border),
                    );
                }
            }

            // Repo name
            let name_x = rr.x + 15;
            let name_max = (right_x - 8).max(name_x + 60);
            let after_name = canvas.draw_text_clipped(
                font,
                &repo.name,
                FontStyle::Bold,
                fs(16.5),
                name_x,
                line1_base,
                name_max,
                theme.fg,
            );

            // Branch pill next to repo name
            let bx = after_name + 10;
            let branch_w = font.measure_text(&repo.branch, fs(12.5)) + 14;
            if bx + branch_w < right_x - 6 {
                draw_pill(
                    canvas,
                    font,
                    bx,
                    rr.y + sc(7).max(4),
                    sc(20).max(16),
                    &repo.branch,
                    fs(12.5),
                    theme.bg,
                    220,
                    if !repo.has_git {
                        theme.fg_muted
                    } else if repo.detached {
                        theme.warning
                    } else {
                        theme.info
                    },
                    None,
                );
            }

            // Row line 2: last commit subject
            let line2_base = rr.y + rr.h - sc(10).max(7);
            let commit_line = if repo.last_commit_subject.is_empty() {
                shorten_home(&repo.path)
            } else if repo.last_commit_hash.is_empty() {
                repo.last_commit_subject.clone()
            } else {
                format!("{}  {}", repo.last_commit_hash, repo.last_commit_subject)
            };
            canvas.draw_text_clipped(
                font,
                &commit_line,
                FontStyle::Regular,
                fs(13.5),
                name_x,
                line2_base,
                rr.x + rr.w - 12,
                theme.fg_muted,
            );

            hit_zones.git_rows.push((abs_vis, rr));
            ry += row_h;
        }
    }

    // ── Right detail inspector pane ────────────────────────────────────────
    if split {
        let detail_rect = Rect { x: detail_x, y: body_y, w: detail_w, h: body_h };
        canvas.fill_rounded_rect(
            detail_rect.x,
            detail_rect.y,
            detail_rect.w,
            detail_rect.h,
            8,
            theme.surface,
            255,
        );
        canvas.stroke_rounded_rect(
            detail_rect.x,
            detail_rect.y,
            detail_rect.w,
            detail_rect.h,
            8,
            theme.border,
            170,
        );

        if let Some(repo) = gv
            .visible
            .get(gv.selected)
            .and_then(|&idx| snap.repos.get(idx))
        {
            render_repo_detail(
                canvas,
                detail_rect,
                theme,
                font,
                repo,
                snap.scanned_at_epoch,
                snap.gh_available,
                snap.gh_authenticated,
                snap.gh_loading,
                gv.action_running,
                fs,
                sc,
                hit_zones,
            );
        } else {
            canvas.draw_text_clipped(
                font,
                "Select a repository to inspect",
                FontStyle::Regular,
                fs(15.5),
                detail_rect.x + 18,
                detail_rect.y + 38,
                detail_rect.x + detail_rect.w - 18,
                theme.fg_muted,
            );
        }
    }

    // ── Footer hint bar ────────────────────────────────────────────────────
    let foot_y = content_bottom - 4;
    let hints = "Enter: Open Tab  ·  Alt+D: Dirs  ·  Alt+F: Fetch  ·  Alt+P: Pull  ·  Alt+O: GitHub  ·  Tab: Filter  ·  Alt+S: Sort  ·  Esc: Close";
    canvas.draw_text_clipped(
        font,
        hints,
        FontStyle::Regular,
        fs(13.0),
        content_x,
        foot_y,
        content_x + content_w,
        theme.fg_muted,
    );
}

#[allow(clippy::too_many_arguments)]
fn render_repo_detail(
    canvas: &mut Canvas<'_>,
    rect: Rect,
    theme: &Theme,
    font: &mut FontEngine,
    repo: &RepoInfo,
    now_epoch: i64,
    gh_available: bool,
    gh_authenticated: bool,
    gh_loading: bool,
    action_running: bool,
    fs: impl Fn(f32) -> f32,
    sc: impl Fn(i32) -> i32,
    hit_zones: &mut TabBarHitZones,
) {
    let pad = 16i32;
    let x = rect.x + pad;
    let w = rect.w - pad * 2;
    let max_x = x + w;
    let mut y = rect.y + pad;

    // Repo name & path
    canvas.draw_text_clipped(
        font,
        &repo.name,
        FontStyle::Bold,
        fs(21.0),
        x,
        y + sc(20),
        max_x,
        theme.fg,
    );
    y += sc(28);

    let path_str = shorten_home(&repo.path);
    canvas.draw_text_clipped(
        font,
        &path_str,
        FontStyle::Regular,
        fs(13.5),
        x,
        y + sc(12),
        max_x,
        theme.fg_muted,
    );
    y += sc(24);

    // Action buttons row: Open Tab, Fetch, Pull, GitHub
    let abtn_h = sc(30).max(24);
    let abtn_base = y + (abtn_h + (fs(14.0) * 0.72).round() as i32) / 2 - 1;
    let mut bx = x;

    let open_lbl = "Open Tab";
    let open_w = font.measure_text(open_lbl, fs(14.0)) + 18;
    let open_r = Rect { x: bx, y, w: open_w, h: abtn_h };
    canvas.fill_rounded_rect(open_r.x, open_r.y, open_r.w, open_r.h, 6, theme.accent, 235);
    canvas.draw_text_clipped(font, open_lbl, FontStyle::Bold, fs(14.0), open_r.x + 9, abtn_base, open_r.x + open_r.w - 4, theme.bg);
    hit_zones.git_open_tab_btn = Some(open_r);
    bx += open_w + 8;

    if !repo.has_git {
        let init_lbl = "Init Git";
        let init_w = font.measure_text(init_lbl, fs(14.0)) + 18;
        let init_r = Rect { x: bx, y, w: init_w, h: abtn_h };
        canvas.fill_rounded_rect(init_r.x, init_r.y, init_r.w, init_r.h, 6, theme.surface_alt, 255);
        canvas.stroke_rounded_rect(init_r.x, init_r.y, init_r.w, init_r.h, 6, theme.border, 200);
        canvas.draw_text_clipped(
            font,
            init_lbl,
            FontStyle::Bold,
            fs(14.0),
            init_r.x + 9,
            abtn_base,
            init_r.x + init_r.w - 4,
            if action_running { theme.fg_muted } else { theme.success },
        );
        hit_zones.git_init_btn = Some(init_r);
    } else {
        let fetch_lbl = "Fetch";
        let fetch_w = font.measure_text(fetch_lbl, fs(14.0)) + 18;
        let fetch_r = Rect { x: bx, y, w: fetch_w, h: abtn_h };
        canvas.fill_rounded_rect(fetch_r.x, fetch_r.y, fetch_r.w, fetch_r.h, 6, theme.surface_alt, 255);
        canvas.stroke_rounded_rect(fetch_r.x, fetch_r.y, fetch_r.w, fetch_r.h, 6, theme.border, 200);
        canvas.draw_text_clipped(
            font,
            fetch_lbl,
            FontStyle::Bold,
            fs(14.0),
            fetch_r.x + 9,
            abtn_base,
            fetch_r.x + fetch_r.w - 4,
            if action_running { theme.fg_muted } else { theme.fg },
        );
        hit_zones.git_fetch_btn = Some(fetch_r);
        bx += fetch_w + 8;

        let pull_lbl = "Pull";
        let pull_w = font.measure_text(pull_lbl, fs(14.0)) + 18;
        let pull_r = Rect { x: bx, y, w: pull_w, h: abtn_h };
        canvas.fill_rounded_rect(pull_r.x, pull_r.y, pull_r.w, pull_r.h, 6, theme.surface_alt, 255);
        canvas.stroke_rounded_rect(pull_r.x, pull_r.y, pull_r.w, pull_r.h, 6, theme.border, 200);
        canvas.draw_text_clipped(
            font,
            pull_lbl,
            FontStyle::Bold,
            fs(14.0),
            pull_r.x + 9,
            abtn_base,
            pull_r.x + pull_r.w - 4,
            if action_running { theme.fg_muted } else { theme.success },
        );
        hit_zones.git_pull_btn = Some(pull_r);
        bx += pull_w + 8;

        if repo.github_web_url().is_some() {
            let gh_lbl = "GitHub ↗";
            let gh_w = font.measure_text(gh_lbl, fs(14.0)) + 18;
            if bx + gh_w <= max_x {
                let gh_r = Rect { x: bx, y, w: gh_w, h: abtn_h };
                canvas.fill_rounded_rect(gh_r.x, gh_r.y, gh_r.w, gh_r.h, 6, theme.surface_alt, 255);
                canvas.stroke_rounded_rect(gh_r.x, gh_r.y, gh_r.w, gh_r.h, 6, theme.border, 200);
                canvas.draw_text_clipped(font, gh_lbl, FontStyle::Bold, fs(14.0), gh_r.x + 9, abtn_base, gh_r.x + gh_r.w - 4, theme.info);
                hit_zones.git_open_gh_btn = Some(gh_r);
            }
        }
    }
    y += abtn_h + 14;

    // ── Local Git Status Card ──────────────────────────────────────────────
    let card1_h = sc(124).max(96);
    canvas.fill_rounded_rect(x, y, w, card1_h, 7, theme.bg, 220);
    canvas.stroke_rounded_rect(x, y, w, card1_h, 7, theme.border, 150);

    let cx = x + 12;
    let cmax = x + w - 12;
    let mut cy = y + sc(22);

    canvas.draw_text_clipped(font, "LOCAL STATUS", FontStyle::Bold, fs(12.0), cx, cy, cmax, theme.fg_muted);
    cy += sc(24);

    if !repo.has_git {
        canvas.draw_text_clipped(
            font,
            &repo.last_commit_subject,
            FontStyle::Bold,
            fs(14.5),
            cx,
            cy,
            cmax,
            theme.fg,
        );
        cy += sc(24);
        canvas.draw_text_clipped(
            font,
            "Click \"Init Git\" above to initialize a repository here.",
            FontStyle::Regular,
            fs(14.0),
            cx,
            cy,
            cmax,
            theme.fg_muted,
        );
        cy += sc(24);
        let mod_line = format!(
            "Last modified: {}",
            format_relative_time(repo.last_commit_epoch, now_epoch)
        );
        canvas.draw_text_clipped(font, &mod_line, FontStyle::Regular, fs(13.5), cx, cy, cmax, theme.fg_muted);
    } else {
        let branch_line = format!(
            "Branch: {}   ·   ↑{} ahead   ↓{} behind   ·   {} stashes",
            repo.branch, repo.ahead, repo.behind, repo.stash_count
        );
        canvas.draw_text_clipped(font, &branch_line, FontStyle::Bold, fs(14.5), cx, cy, cmax, theme.fg);
        cy += sc(24);

        let tree_line = if repo.is_dirty() {
            format!(
                "Working tree: {} staged, {} modified, {} untracked",
                repo.staged, repo.modified, repo.untracked
            )
        } else {
            "Working tree: clean".to_string()
        };
        canvas.draw_text_clipped(
            font,
            &tree_line,
            FontStyle::Regular,
            fs(14.0),
            cx,
            cy,
            cmax,
            if repo.is_dirty() { theme.warning } else { theme.success },
        );
        cy += sc(24);

        let last_line = if repo.last_commit_subject.is_empty() {
            "No commits yet".to_string()
        } else {
            format!(
                "Last: {} ({}) — {}",
                repo.last_commit_hash,
                format_relative_time(repo.last_commit_epoch, now_epoch),
                repo.last_commit_subject
            )
        };
        canvas.draw_text_clipped(font, &last_line, FontStyle::Regular, fs(13.5), cx, cy, cmax, theme.fg_muted);
    }

    y += card1_h + 12;

    // ── GitHub Card ────────────────────────────────────────────────────────
    let card2_h = (rect.y + rect.h - y - pad).max(80);
    canvas.fill_rounded_rect(x, y, w, card2_h, 7, theme.bg, 220);
    canvas.stroke_rounded_rect(x, y, w, card2_h, 7, theme.border, 150);

    let mut gy = y + sc(22);
    let gh_header = match &repo.github_slug {
        Some(slug) => format!("GITHUB  ·  {slug}"),
        None => "GITHUB".to_string(),
    };
    canvas.draw_text_clipped(font, &gh_header, FontStyle::Bold, fs(12.0), cx, gy, cmax, theme.fg_muted);
    gy += sc(24);

    if repo.github_slug.is_none() {
        canvas.draw_text_clipped(
            font,
            "No GitHub origin remote detected.",
            FontStyle::Regular,
            fs(14.0),
            cx,
            gy,
            cmax,
            theme.fg_muted,
        );
        return;
    }

    if !gh_available {
        canvas.draw_text_clipped(
            font,
            "Install GitHub CLI (`gh`) to view PRs & Actions.",
            FontStyle::Regular,
            fs(14.0),
            cx,
            gy,
            cmax,
            theme.fg_muted,
        );
        return;
    }

    if gh_loading && repo.github.is_none() {
        canvas.draw_text_clipped(
            font,
            "Fetching PRs and workflow status from GitHub...",
            FontStyle::Regular,
            fs(14.0),
            cx,
            gy,
            cmax,
            theme.fg_muted,
        );
        return;
    }

    if !gh_authenticated && repo.github.is_none() {
        canvas.draw_text_clipped(
            font,
            "Run `gh auth login` to enable PR & CI status.",
            FontStyle::Regular,
            fs(14.0),
            cx,
            gy,
            cmax,
            theme.warning,
        );
        return;
    }

    let Some(ref gh) = repo.github else {
        canvas.draw_text_clipped(
            font,
            "Press Alt+R to refresh GitHub info.",
            FontStyle::Regular,
            fs(14.0),
            cx,
            gy,
            cmax,
            theme.fg_muted,
        );
        return;
    };

    // CI status row (clickable if URL present)
    let ci_row_h = sc(28).max(22);
    let ci_rect = Rect { x: cx - 4, y: gy - sc(16), w: (cmax - cx) + 8, h: ci_row_h };
    canvas.fill_rounded_rect(ci_rect.x, ci_rect.y, ci_rect.w, ci_rect.h, 5, theme.surface_alt, 140);
    let ci_col = ci_color(gh.ci_status, theme);
    canvas.fill_rounded_rect(ci_rect.x + 8, ci_rect.y + ci_row_h / 2 - 4, 8, 8, 4, ci_col, 255);
    let ci_text = match &gh.ci_workflow {
        Some(wf) => format!("Actions: {}  ·  {}", gh.ci_status.label(), wf),
        None => format!("Actions: {}", gh.ci_status.label()),
    };
    canvas.draw_text_clipped(
        font,
        &ci_text,
        FontStyle::Bold,
        fs(14.0),
        ci_rect.x + 22,
        gy + 2,
        ci_rect.x + ci_rect.w - 8,
        ci_col,
    );
    if gh.ci_url.is_some() {
        hit_zones.git_ci_btn = Some(ci_rect);
    }
    gy += ci_row_h + 10;

    // Open Pull Requests
    let pr_title = format!("Open Pull Requests ({})", gh.open_prs.len());
    canvas.draw_text_clipped(font, &pr_title, FontStyle::Bold, fs(13.5), cx, gy, cmax, theme.fg);
    gy += sc(14);

    if gh.open_prs.is_empty() {
        canvas.draw_text_clipped(
            font,
            "No open pull requests.",
            FontStyle::Regular,
            fs(13.5),
            cx,
            gy + sc(12),
            cmax,
            theme.fg_muted,
        );
    } else {
        let pr_row_h = sc(34).max(26);
        let card_bottom = y + card2_h - 8;
        for pr in &gh.open_prs {
            if gy + pr_row_h > card_bottom {
                break;
            }
            let pr_r = Rect { x: cx - 4, y: gy, w: (cmax - cx) + 8, h: pr_row_h - 4 };
            canvas.fill_rounded_rect(pr_r.x, pr_r.y, pr_r.w, pr_r.h, 5, theme.surface_alt, 150);

            let badge = if pr.is_draft {
                ("Draft", theme.fg_muted)
            } else {
                match pr.review_decision.as_deref() {
                    Some("APPROVED") => ("Approved", theme.success),
                    Some("CHANGES_REQUESTED") => ("Changes", theme.danger),
                    Some("REVIEW_REQUIRED") => ("Review", theme.warning),
                    _ => ("Open", theme.info),
                }
            };
            let bw = font.measure_text(badge.0, fs(12.0)) + 14;
            let bx = pr_r.x + pr_r.w - bw - 6;
            draw_pill(
                canvas,
                font,
                bx,
                pr_r.y + (pr_r.h - sc(18).max(14)) / 2,
                sc(18).max(14),
                badge.0,
                fs(12.0),
                theme.bg,
                220,
                badge.1,
                None,
            );

            let pr_label = format!("#{}  {}", pr.number, pr.title);
            let pr_base = pr_r.y + (pr_r.h + (fs(13.5) * 0.72).round() as i32) / 2 - 1;
            canvas.draw_text_clipped(
                font,
                &pr_label,
                FontStyle::Regular,
                fs(13.5),
                pr_r.x + 8,
                pr_base,
                bx - 8,
                theme.fg,
            );
            hit_zones.git_pr_rows.push((pr.url.clone(), pr_r));
            gy += pr_row_h;
        }
    }
}
