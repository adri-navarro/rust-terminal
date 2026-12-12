//! Env Editor tab renderer: saved `.env` files list, inline add/edit file form,
//! and inline Key + Value inputboxes per variable.

use crate::config::{Config, Rgb, Theme};
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{
    EnvFileRowHitZone, EnvVarRowHitZone, STATUS_BAR_H, TabBarHitZones, top_reserved,
};
use crate::ui::font::{FontEngine, FontStyle};
use crate::ui::renderer::{EnvFileFormView, EnvVarField, EnvViewState};
use crate::ui::text_input::visible_slice_for_cursor;
use crate::ui::widgets::text_field::draw_text_field;

fn rows_that_fit(avail_h: i32, row_h: i32) -> usize {
    (avail_h / row_h.max(1)).max(1) as usize
}

struct ButtonStyle {
    size: f32,
    color: Rgb,
    fill: Rgb,
    fill_alpha: u8,
    border: Option<(Rgb, u8)>,
}

fn draw_button(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    rect: Rect,
    label: &str,
    base_y: i32,
    style: &ButtonStyle,
) {
    canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 6, style.fill, style.fill_alpha);
    if let Some((col, alpha)) = style.border {
        canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, 6, col, alpha);
    }
    let lw = font.measure_text(label, style.size);
    canvas.draw_text_clipped(
        font,
        label,
        FontStyle::Bold,
        style.size,
        rect.x + (rect.w - lw) / 2,
        base_y,
        rect.x + rect.w - 2,
        style.color,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_inline_input_box(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    rect: Rect,
    text: &str,
    cursor: usize,
    placeholder: &str,
    focused: bool,
    cursor_blink_on: bool,
    masked: bool,
    warn_border: Option<Rgb>,
    font_size: f32,
    text_base: i32,
) {
    let fill = if focused { theme.bg } else { theme.surface_alt };
    let border = if focused {
        theme.accent
    } else if let Some(w) = warn_border {
        w
    } else {
        theme.border
    };
    let border_alpha = if focused || warn_border.is_some() { 255 } else { 180 };

    canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 6, fill, 255);
    canvas.stroke_rounded_rect(rect.x, rect.y, rect.w, rect.h, 6, border, border_alpha);

    if text.is_empty() && !focused {
        canvas.draw_text_clipped(
            font,
            placeholder,
            FontStyle::Italic,
            font_size,
            rect.x + 10,
            text_base,
            rect.x + rect.w - 10,
            theme.fg_muted,
        );
        return;
    }

    let max_text_w = (rect.w - 22).max(1);
    if masked {
        let char_count = text.chars().count();
        let masked_str: String = "•".repeat(char_count);
        let cur_chars = text[..cursor.min(text.len())].chars().count();
        let masked_cursor = cur_chars * '•'.len_utf8();
        let (shown, cursor_px) =
            visible_slice_for_cursor(&masked_str, masked_cursor, font, font_size, max_text_w);
        canvas.draw_text_clipped(
            font,
            shown,
            FontStyle::Regular,
            font_size,
            rect.x + 10,
            text_base,
            rect.x + rect.w - 10,
            theme.fg,
        );
        if focused && cursor_blink_on {
            canvas.fill_rect(
                (rect.x + 10 + cursor_px).min(rect.x + rect.w - 6),
                rect.y + 6,
                2,
                (rect.h - 12).max(12),
                theme.accent,
            );
        }
    } else {
        let (shown, cursor_px) =
            visible_slice_for_cursor(text, cursor, font, font_size, max_text_w);
        canvas.draw_text_clipped(
            font,
            shown,
            FontStyle::Regular,
            font_size,
            rect.x + 10,
            text_base,
            rect.x + rect.w - 10,
            theme.fg,
        );
        if focused && cursor_blink_on {
            canvas.fill_rect(
                (rect.x + 10 + cursor_px).min(rect.x + rect.w - 6),
                rect.y + 6,
                2,
                (rect.h - 12).max(12),
                theme.accent,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_file_form(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    form: &EnvFileFormView<'_>,
    cursor_blink_on: bool,
    x: i32,
    y: i32,
    w: i32,
    s: f32,
    hit_zones: &mut TabBarHitZones,
) -> i32 {
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;

    let field_h = sc(40).max(28);
    let btn_h = sc(34).max(24);
    let err_h = if form.error.is_some() { sc(24) } else { 0 };
    let card_h = sc(36) + sc(22) + field_h + sc(16) + btn_h + err_h + 14;

    canvas.fill_rounded_rect(x, y, w, card_h, 10, theme.surface, 255);
    canvas.stroke_rounded_rect(x, y, w, card_h, 10, theme.accent, 210);

    let title = if form.is_edit { "EDIT .ENV FILE" } else { "ADD .ENV FILE" };
    canvas.draw_text_clipped(
        font,
        title,
        FontStyle::Bold,
        fs(15.5),
        x + 16,
        y + sc(22),
        x + w - 16,
        theme.accent,
    );

    let inner_x = x + 16;
    let inner_w = (w - 32).max(200);
    let gap = 14;
    let name_w = ((inner_w - gap) * 32 / 100).max(120);
    let path_w = (inner_w - gap - name_w).max(160);
    let field_y = y + sc(36) + sc(20);

    let name_rect = Rect {
        x: inner_x,
        y: field_y,
        w: name_w,
        h: field_h,
    };
    let path_rect = Rect {
        x: inner_x + name_w + gap,
        y: field_y,
        w: path_w,
        h: field_h,
    };

    draw_text_field(
        canvas,
        font,
        theme,
        "Name",
        "optional (e.g. Backend)",
        form.name_text,
        form.name_cursor,
        name_rect,
        form.active == 0,
        cursor_blink_on,
        s,
    );
    draw_text_field(
        canvas,
        font,
        theme,
        "Path",
        "e.g. ~/projects/app/.env",
        form.path_text,
        form.path_cursor,
        path_rect,
        form.active == 1,
        cursor_blink_on,
        s,
    );
    hit_zones.env_file_form_fields.push((0, name_rect));
    hit_zones.env_file_form_fields.push((1, path_rect));

    let mut row_y = field_y + field_h + sc(12);
    if let Some(err) = form.error {
        canvas.draw_text_clipped(
            font,
            err,
            FontStyle::Bold,
            fs(15.5),
            inner_x,
            row_y + sc(14),
            inner_x + inner_w,
            theme.danger,
        );
        row_y += err_h;
    }

    let submit_label = if form.is_edit { "Save" } else { "Add" };
    let submit_w = font.measure_text(submit_label, fs(16.0)) + 28;
    let cancel_w = font.measure_text("Cancel", fs(16.0)) + 24;
    let submit_rect = Rect {
        x: inner_x,
        y: row_y,
        w: submit_w,
        h: btn_h,
    };
    let cancel_rect = Rect {
        x: submit_rect.x + submit_rect.w + 10,
        y: row_y,
        w: cancel_w,
        h: btn_h,
    };
    let btn_base = row_y + sc(23).max(16);
    draw_button(
        canvas,
        font,
        submit_rect,
        submit_label,
        btn_base,
        &ButtonStyle {
            size: fs(16.0),
            color: theme.bg,
            fill: theme.accent,
            fill_alpha: 255,
            border: None,
        },
    );
    draw_button(
        canvas,
        font,
        cancel_rect,
        "Cancel",
        btn_base,
        &ButtonStyle {
            size: fs(16.0),
            color: theme.fg_muted,
            fill: theme.surface_alt,
            fill_alpha: 255,
            border: Some((theme.border, 190)),
        },
    );
    hit_zones.env_file_form_submit_btn = Some(submit_rect);
    hit_zones.env_file_form_cancel_btn = Some(cancel_rect);

    card_h
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_env_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    ev: &EnvViewState<'_>,
    hit_zones: &mut TabBarHitZones,
) {
    let s = (cfg.env_font_size.clamp(9.0, 36.0)) / 18.0;
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;

    let top = top_reserved(cfg) as i32;
    let bottom = if cfg.show_status_bar {
        (height.saturating_sub(STATUS_BAR_H)) as i32
    } else {
        height as i32
    };
    let pad = 20i32;
    let content_x = pad;
    let content_w = (width as i32 - pad * 2).max(400);
    let hint_h = sc(24);
    let content_bottom = bottom - 12 - hint_h;

    // --- Header ---
    let hy = top + 14;
    let hdr_btn_h = sc(36).max(26);
    let hdr_btn_base = hy + 4 + sc(24).max(17);
    let add_label = "+ Add .env File (a)";
    let add_w = font.measure_text(add_label, fs(16.5)) + 24;
    let add_rect = Rect {
        x: content_x + content_w - add_w,
        y: hy + 4,
        w: add_w,
        h: hdr_btn_h,
    };
    draw_button(
        canvas,
        font,
        add_rect,
        add_label,
        hdr_btn_base,
        &ButtonStyle {
            size: fs(16.5),
            color: theme.accent,
            fill: theme.accent_soft,
            fill_alpha: 255,
            border: Some((theme.accent, 220)),
        },
    );
    hit_zones.env_add_file_btn = Some(add_rect);

    let header_max_x = (add_rect.x - 12).max(content_x + 180);
    canvas.draw_text_clipped(
        font,
        "Env Editor",
        FontStyle::Bold,
        fs(25.0),
        content_x,
        hy + sc(24),
        header_max_x,
        theme.fg,
    );
    let sub = format!(
        "{} saved file{}  ·  stored in env_files.toml",
        ev.entries.len(),
        if ev.entries.len() == 1 { "" } else { "s" }
    );
    canvas.draw_text_clipped(
        font,
        &sub,
        FontStyle::Regular,
        fs(16.5),
        content_x,
        hy + sc(46),
        header_max_x,
        theme.fg_muted,
    );

    let mut cur_y = hy + sc(60).max(hdr_btn_h + 14);

    if let Some(err) = ev.load_error {
        let notice = format!(
            "Could not read env_files.toml (backed up before next save): {err}"
        );
        canvas.draw_text_clipped(
            font,
            &notice,
            FontStyle::Bold,
            fs(15.5),
            content_x,
            cur_y + sc(14),
            content_x + content_w,
            theme.danger,
        );
        cur_y += sc(26);
    }

    if let Some(form) = ev.file_form.as_ref() {
        let fh = render_file_form(
            canvas,
            font,
            theme,
            form,
            ev.cursor_blink_on,
            content_x,
            cur_y,
            content_w,
            s,
            hit_zones,
        );
        cur_y += fh + 12;
    }

    let body_h = (content_bottom - cur_y).max(120);

    // Empty state if no .env files are saved yet
    if ev.entries.is_empty() {
        canvas.fill_rounded_rect(content_x, cur_y, content_w, body_h, 10, theme.surface, 255);
        canvas.stroke_rounded_rect(content_x, cur_y, content_w, body_h, 10, theme.border, 190);
        let msg = "No .env files added yet.";
        let sub_msg = "Click \"+ Add .env File\" (or press 'a') to add a project's .env file.";
        let mw = font.measure_text(msg, fs(20.0));
        let sw = font.measure_text(sub_msg, fs(16.5));
        let mid_y = cur_y + body_h / 2;
        canvas.draw_text_clipped(
            font,
            msg,
            FontStyle::Bold,
            fs(20.0),
            content_x + (content_w - mw) / 2,
            mid_y - sc(10),
            content_x + content_w - 16,
            theme.fg,
        );
        canvas.draw_text_clipped(
            font,
            sub_msg,
            FontStyle::Regular,
            fs(16.5),
            content_x + (content_w - sw) / 2,
            mid_y + sc(18),
            content_x + content_w - 16,
            theme.fg_muted,
        );
    } else {
        // Two-pane layout: Left saved files list (~28%), Right inline Key/Value editor (~72%)
        let pane_gap = 14;
        let left_w = ((content_w * 28) / 100).clamp(220, 340).min(content_w / 2);
        let right_x = content_x + left_w + pane_gap;
        let right_w = (content_w - left_w - pane_gap).max(260);

        // --- Left pane: saved .env files ---
        let left_rect = Rect {
            x: content_x,
            y: cur_y,
            w: left_w,
            h: body_h,
        };
        canvas.fill_rounded_rect(left_rect.x, left_rect.y, left_rect.w, left_rect.h, 10, theme.surface, 255);
        canvas.stroke_rounded_rect(left_rect.x, left_rect.y, left_rect.w, left_rect.h, 10, theme.border, 190);

        canvas.draw_text_clipped(
            font,
            "FILES",
            FontStyle::Bold,
            fs(14.0),
            left_rect.x + 14,
            left_rect.y + sc(22),
            left_rect.x + left_rect.w - 14,
            theme.fg_muted,
        );

        let list_top = left_rect.y + sc(32);
        let list_h = (left_rect.h - sc(38)).max(40);
        hit_zones.env_file_list_area = Some(Rect {
            x: left_rect.x,
            y: list_top,
            w: left_rect.w,
            h: list_h,
        });

        let file_row_h = sc(58).max(44);
        let file_page = rows_that_fit(list_h, file_row_h);
        hit_zones.env_file_page_rows = file_page;

        let start_f = ev.file_scroll.min(ev.entries.len().saturating_sub(1));
        for (vis_idx, (idx, entry)) in ev
            .entries
            .iter()
            .enumerate()
            .skip(start_f)
            .take(file_page)
            .enumerate()
        {
            let ry = list_top + vis_idx as i32 * file_row_h;
            let row_rect = Rect {
                x: left_rect.x + 8,
                y: ry + 2,
                w: left_rect.w - 16,
                h: file_row_h - 6,
            };
            let is_sel = idx == ev.selected;
            if is_sel {
                canvas.fill_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 7, theme.accent_soft, 255);
                canvas.stroke_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 7, theme.accent, 210);
            } else {
                canvas.fill_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 7, theme.surface_alt, 140);
            }

            let confirming_del = ev.confirm_delete_file == Some(entry.id);
            let del_label = if confirming_del { "Sure?" } else { "×" };
            let del_w = if confirming_del {
                font.measure_text(del_label, fs(13.5)) + 12
            } else {
                sc(24).max(20)
            };
            let edit_w = font.measure_text("Edit", fs(13.0)) + 12;
            let small_h = sc(22).max(18);
            let btn_y = row_rect.y + 6;
            let del_rect = Rect {
                x: row_rect.x + row_rect.w - del_w - 6,
                y: btn_y,
                w: del_w,
                h: small_h,
            };
            let edit_rect = Rect {
                x: del_rect.x - edit_w - 4,
                y: btn_y,
                w: edit_w,
                h: small_h,
            };
            let small_base = btn_y + sc(15).max(12);
            draw_button(
                canvas,
                font,
                edit_rect,
                "Edit",
                small_base,
                &ButtonStyle {
                    size: fs(13.0),
                    color: theme.fg_muted,
                    fill: theme.bg,
                    fill_alpha: 180,
                    border: Some((theme.border, 150)),
                },
            );
            draw_button(
                canvas,
                font,
                del_rect,
                del_label,
                small_base,
                &ButtonStyle {
                    size: fs(13.5),
                    color: if confirming_del { theme.bg } else { theme.danger },
                    fill: if confirming_del { theme.danger } else { theme.bg },
                    fill_alpha: if confirming_del { 255 } else { 180 },
                    border: Some((theme.danger, 180)),
                },
            );

            let title = entry.display_name();
            let title_max_x = (edit_rect.x - 6).max(row_rect.x + 40);
            canvas.draw_text_clipped(
                font,
                &title,
                FontStyle::Bold,
                fs(16.0),
                row_rect.x + 10,
                row_rect.y + sc(21),
                title_max_x,
                if is_sel { theme.fg } else { theme.fg },
            );
            canvas.draw_text_clipped(
                font,
                &entry.path,
                FontStyle::Regular,
                fs(13.5),
                row_rect.x + 10,
                row_rect.y + sc(41),
                row_rect.x + row_rect.w - 10,
                theme.fg_muted,
            );

            hit_zones.env_file_rows.push(EnvFileRowHitZone {
                index: idx,
                id: entry.id,
                row_rect,
                edit_btn: edit_rect,
                delete_btn: del_rect,
            });
        }

        // --- Right pane: Variables Key/Value Editor ---
        let right_rect = Rect {
            x: right_x,
            y: cur_y,
            w: right_w,
            h: body_h,
        };
        canvas.fill_rounded_rect(right_rect.x, right_rect.y, right_rect.w, right_rect.h, 10, theme.surface, 255);
        canvas.stroke_rounded_rect(right_rect.x, right_rect.y, right_rect.w, right_rect.h, 10, theme.border, 190);

        let selected_entry = ev.entries.get(ev.selected);
        let pad_r = 16;
        let rx = right_rect.x + pad_r;
        let rw = right_rect.w - pad_r * 2;
        let mut ry = right_rect.y + 14;

        // Toolbar row: file name/status on left, buttons on right
        let tb_h = sc(32).max(24);
        let tb_base = ry + sc(22).max(16);

        let save_label = if ev.dirty {
            if cfg!(target_os = "macos") { "Save (⌘S)" } else { "Save (Ctrl+S)" }
        } else {
            "Saved"
        };
        let save_w = font.measure_text(save_label, fs(15.0)) + 22;
        let reload_label = "Reload";
        let reload_w = font.measure_text(reload_label, fs(15.0)) + 18;
        let mask_label = if ev.mask_values { "Show Values" } else { "Hide Values" };
        let mask_w = font.measure_text(mask_label, fs(15.0)) + 18;
        let add_var_label = "+ Add Variable";
        let add_var_w = font.measure_text(add_var_label, fs(15.0)) + 20;

        let save_rect = Rect {
            x: rx + rw - save_w,
            y: ry,
            w: save_w,
            h: tb_h,
        };
        let reload_rect = Rect {
            x: save_rect.x - reload_w - 8,
            y: ry,
            w: reload_w,
            h: tb_h,
        };
        let mask_rect = Rect {
            x: reload_rect.x - mask_w - 8,
            y: ry,
            w: mask_w,
            h: tb_h,
        };
        let add_var_rect = Rect {
            x: mask_rect.x - add_var_w - 8,
            y: ry,
            w: add_var_w,
            h: tb_h,
        };

        draw_button(
            canvas,
            font,
            save_rect,
            save_label,
            tb_base,
            &ButtonStyle {
                size: fs(15.0),
                color: if ev.dirty { theme.bg } else { theme.fg_muted },
                fill: if ev.dirty { theme.success } else { theme.surface_alt },
                fill_alpha: 255,
                border: if ev.dirty { None } else { Some((theme.border, 180)) },
            },
        );
        draw_button(
            canvas,
            font,
            reload_rect,
            reload_label,
            tb_base,
            &ButtonStyle {
                size: fs(15.0),
                color: theme.fg_muted,
                fill: theme.surface_alt,
                fill_alpha: 255,
                border: Some((theme.border, 180)),
            },
        );
        draw_button(
            canvas,
            font,
            mask_rect,
            mask_label,
            tb_base,
            &ButtonStyle {
                size: fs(15.0),
                color: if ev.mask_values { theme.warning } else { theme.fg_muted },
                fill: theme.surface_alt,
                fill_alpha: 255,
                border: Some((if ev.mask_values { theme.warning } else { theme.border }, 190)),
            },
        );
        draw_button(
            canvas,
            font,
            add_var_rect,
            add_var_label,
            tb_base,
            &ButtonStyle {
                size: fs(15.0),
                color: theme.accent,
                fill: theme.accent_soft,
                fill_alpha: 255,
                border: Some((theme.accent, 210)),
            },
        );
        hit_zones.env_save_btn = Some(save_rect);
        hit_zones.env_reload_btn = Some(reload_rect);
        hit_zones.env_mask_btn = Some(mask_rect);
        hit_zones.env_add_var_btn = Some(add_var_rect);

        let title_max_x = (add_var_rect.x - 10).max(rx + 80);
        if let Some(entry) = selected_entry {
            let status_tag = if ev.dirty {
                " • Unsaved"
            } else if !ev.file_existed {
                " • New file"
            } else {
                ""
            };
            let header_text = format!("{}{}", entry.display_name(), status_tag);
            canvas.draw_text_clipped(
                font,
                &header_text,
                FontStyle::Bold,
                fs(18.0),
                rx,
                ry + sc(22),
                title_max_x,
                if ev.dirty { theme.warning } else { theme.fg },
            );
        }

        ry += tb_h + 6;
        if let Some(entry) = selected_entry {
            let info = format!(
                "{}  ·  {} variable{}",
                entry.path,
                ev.rows.len(),
                if ev.rows.len() == 1 { "" } else { "s" }
            );
            canvas.draw_text_clipped(
                font,
                &info,
                FontStyle::Regular,
                fs(14.0),
                rx,
                ry + sc(13),
                rx + rw,
                theme.fg_muted,
            );
            ry += sc(22);
        }

        if let Some(err) = ev.file_io_error {
            canvas.draw_text_clipped(
                font,
                err,
                FontStyle::Bold,
                fs(14.5),
                rx,
                ry + sc(14),
                rx + rw,
                theme.danger,
            );
            ry += sc(22);
        }

        // Column headers: KEY | VALUE | (delete)
        let del_col_w = sc(34).max(28);
        let col_gap = 10;
        let avail_inputs_w = (rw - del_col_w - col_gap * 2).max(160);
        let key_col_w = ((avail_inputs_w * 36) / 100).max(110);
        let val_col_w = (avail_inputs_w - key_col_w).max(110);
        let key_x = rx;
        let val_x = key_x + key_col_w + col_gap;
        let del_x = val_x + val_col_w + col_gap;

        ry += 4;
        canvas.draw_text_clipped(
            font,
            "KEY",
            FontStyle::Bold,
            fs(13.5),
            key_x + 4,
            ry + sc(14),
            key_x + key_col_w,
            theme.fg_muted,
        );
        canvas.draw_text_clipped(
            font,
            "VALUE",
            FontStyle::Bold,
            fs(13.5),
            val_x + 4,
            ry + sc(14),
            val_x + val_col_w,
            theme.fg_muted,
        );
        ry += sc(22);

        // Divider line
        canvas.fill_rect(rx, ry, rw, 1, theme.border);
        ry += 8;

        let vars_area_h = (right_rect.y + right_rect.h - ry - 10).max(40);
        hit_zones.env_var_area = Some(Rect {
            x: right_rect.x,
            y: ry,
            w: right_rect.w,
            h: vars_area_h,
        });

        let var_row_h = sc(44).max(34);
        let input_h = sc(36).max(28);
        let var_page = rows_that_fit(vars_area_h, var_row_h);
        hit_zones.env_var_page_rows = var_page;

        if ev.rows.is_empty() {
            let empty_msg = "No variables in this file yet. Click \"+ Add Variable\" (or press 'n') to add one.";
            canvas.draw_text_clipped(
                font,
                empty_msg,
                FontStyle::Italic,
                fs(16.0),
                rx + 4,
                ry + sc(26),
                rx + rw,
                theme.fg_muted,
            );
        } else {
            let start_v = ev.var_scroll.min(ev.rows.len().saturating_sub(1));
            for (vis_idx, (idx, row)) in ev
                .rows
                .iter()
                .enumerate()
                .skip(start_v)
                .take(var_page)
                .enumerate()
            {
                let y = ry + vis_idx as i32 * var_row_h;
                let row_rect = Rect {
                    x: rx,
                    y,
                    w: rw,
                    h: input_h,
                };
                let key_rect = Rect {
                    x: key_x,
                    y,
                    w: key_col_w,
                    h: input_h,
                };
                let value_rect = Rect {
                    x: val_x,
                    y,
                    w: val_col_w,
                    h: input_h,
                };
                let del_rect = Rect {
                    x: del_x,
                    y,
                    w: del_col_w,
                    h: input_h,
                };

                let key_focused = ev.focused_var == Some((idx, EnvVarField::Key));
                let val_focused = ev.focused_var == Some((idx, EnvVarField::Value));
                let key_trimmed = row.key.trim();
                let key_warn = if key_trimmed.is_empty() {
                    Some(theme.danger)
                } else if ev.duplicate_keys.contains(key_trimmed) {
                    Some(theme.warning)
                } else {
                    None
                };

                let text_base = y + sc(24).max(18);
                let input_fs = fs(16.5);

                draw_inline_input_box(
                    canvas,
                    font,
                    theme,
                    key_rect,
                    row.key,
                    row.key_cursor,
                    "KEY_NAME",
                    key_focused,
                    ev.cursor_blink_on,
                    false,
                    key_warn,
                    input_fs,
                    text_base,
                );
                draw_inline_input_box(
                    canvas,
                    font,
                    theme,
                    value_rect,
                    row.value,
                    row.value_cursor,
                    "value",
                    val_focused,
                    ev.cursor_blink_on,
                    ev.mask_values,
                    None,
                    input_fs,
                    text_base,
                );
                draw_button(
                    canvas,
                    font,
                    del_rect,
                    "×",
                    text_base,
                    &ButtonStyle {
                        size: fs(17.5),
                        color: theme.danger,
                        fill: theme.surface_alt,
                        fill_alpha: 255,
                        border: Some((theme.border, 180)),
                    },
                );

                hit_zones.env_var_rows.push(EnvVarRowHitZone {
                    index: idx,
                    row_rect,
                    key_rect,
                    value_rect,
                    delete_btn: del_rect,
                });
            }

            // Simple scrollbar indicator on right edge if more variables than fit
            if ev.rows.len() > var_page {
                let track_x = right_rect.x + right_rect.w - 6;
                let track_h = vars_area_h.max(20);
                let thumb_h = ((var_page as f32 / ev.rows.len() as f32) * track_h as f32)
                    .max(20.0) as i32;
                let max_s = (ev.rows.len() - var_page).max(1);
                let frac = (start_v as f32 / max_s as f32).clamp(0.0, 1.0);
                let thumb_y = ry + ((track_h - thumb_h) as f32 * frac) as i32;
                canvas.fill_rounded_rect(track_x, thumb_y, 3, thumb_h, 2, theme.border, 220);
            }
        }
    }

    // Bottom key hints
    let save_key = if cfg!(target_os = "macos") { "Cmd+S" } else { "Ctrl+S" };
    let hints = format!(
        "Click any Key/Value box to edit  ·  Tab/Shift+Tab next/prev  ·  Enter on last value adds row  ·  {save_key} save  ·  a add file  ·  n add var  ·  m mask  ·  Esc back"
    );
    canvas.draw_text_clipped(
        font,
        &hints,
        FontStyle::Regular,
        fs(13.5),
        content_x,
        bottom - 10,
        content_x + content_w,
        theme.fg_muted,
    );
}
