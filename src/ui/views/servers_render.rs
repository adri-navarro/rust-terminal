//! Servers tab renderer: server list, selected-server detail with saved commands, inline forms.

use crate::config::{Config, Rgb, Theme};
use crate::servers::Server;
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{
    STATUS_BAR_H, ServerCommandRowHitZone, ServerRowHitZone, TabBarHitZones, top_reserved,
};
use crate::ui::font::{FontEngine, FontStyle};
use crate::ui::widgets::text_field::draw_text_field;
use crate::ui::renderer::{ServerDeleteTarget, ServerFormView, ServersViewState};

/// `target` or `target:port`, the one-line summary of how a server is reached.
pub(crate) fn server_endpoint(server: &Server) -> String {
    match server.port {
        Some(port) => format!("{}:{}", server.target, port),
        None => server.target.clone(),
    }
}

/// Number of whole rows of `row_h` that fit in `avail_h` (at least one).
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

/// Draws a small centred-label button into `rect`.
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
pub(crate) fn render_servers_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    sv: &ServersViewState<'_>,
    hit_zones: &mut TabBarHitZones,
) {
    let s = (cfg.servers_font_size.clamp(9.0, 36.0)) / 18.0;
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
    // Keep one line free at the bottom for the key hints.
    let hint_h = sc(24);
    let content_bottom = bottom - 12 - hint_h;

    // --- Header ---
    let hy = top + 14;
    let hdr_btn_h = sc(38).max(26);
    let hdr_btn_base = hy + 4 + sc(25).max(17);
    let add_label = "+ Add Server (a)";
    let add_w = font.measure_text(add_label, fs(17.5)) + 24;
    let add_rect = Rect {
        x: content_x + content_w - add_w,
        y: hy + 4,
        w: add_w,
        h: hdr_btn_h,
    };
    canvas.fill_rounded_rect(add_rect.x, add_rect.y, add_rect.w, add_rect.h, 6, theme.accent_soft, 255);
    canvas.stroke_rounded_rect(add_rect.x, add_rect.y, add_rect.w, add_rect.h, 6, theme.accent, 220);
    canvas.draw_text_clipped(
        font,
        add_label,
        FontStyle::Bold,
        fs(17.5),
        add_rect.x + 12,
        hdr_btn_base,
        add_rect.x + add_rect.w - 4,
        theme.accent,
    );
    hit_zones.srv_add_btn = Some(add_rect);

    let header_max_x = (add_rect.x - 12).max(content_x + 180);
    canvas.draw_text_clipped(
        font,
        "Servers",
        FontStyle::Bold,
        fs(25.0),
        content_x,
        hy + sc(24),
        header_max_x,
        theme.fg,
    );
    let sub = format!(
        "{} saved  ·  {} connected  ·  stored in servers.toml",
        sv.entries.len(),
        sv.connected.len()
    );
    canvas.draw_text_clipped(
        font,
        &sub,
        FontStyle::Regular,
        fs(17.5),
        content_x,
        hy + sc(47),
        header_max_x,
        theme.fg_muted,
    );

    let mut cur_y = hy + sc(62).max(hdr_btn_h + 14);

    // A broken servers.toml must not look like "no servers": say so in the tab.
    if let Some(err) = sv.load_error {
        let notice = format!(
            "Could not read servers.toml, so the list is empty (the file is backed up before the next save): {err}"
        );
        canvas.draw_text_clipped(
            font,
            &notice,
            FontStyle::Bold,
            fs(16.5),
            content_x,
            cur_y + sc(14),
            content_x + content_w,
            theme.danger,
        );
        cur_y += sc(28);
    }

    // --- Inline Add / Edit form card ---
    if let Some(ref form) = sv.form {
        cur_y += draw_form(canvas, font, theme, form, sv.cursor_blink_on, content_x, cur_y, content_w, s, hit_zones) + 12;
    }

    // --- Empty state: only a saved-list fact (the manager loads before the first frame) ---
    let body_h = (content_bottom - cur_y).max(120);
    if sv.entries.is_empty() {
        canvas.fill_rounded_rect(content_x, cur_y, content_w, body_h, 10, theme.surface, 255);
        canvas.stroke_rounded_rect(content_x, cur_y, content_w, body_h, 10, theme.border, 220);
        canvas.draw_text_clipped(
            font,
            "No servers yet \u{2014} press a to add one",
            FontStyle::Italic,
            fs(19.0),
            content_x + 18,
            cur_y + sc(40),
            content_x + content_w - 18,
            theme.fg_muted,
        );
        draw_key_hints(canvas, font, theme, "a add  ·  Esc close", content_x, content_w, bottom - hint_h, s);
        return;
    }

    // --- Left: server list card ---
    let left_w = (content_w * 34 / 100).clamp(240, 420).min(content_w - 200);
    let left = Rect { x: content_x, y: cur_y, w: left_w, h: body_h };
    canvas.fill_rounded_rect(left.x, left.y, left.w, left.h, 10, theme.surface, 255);
    canvas.stroke_rounded_rect(left.x, left.y, left.w, left.h, 10, theme.border, 220);
    canvas.draw_text_clipped(
        font,
        "SERVERS",
        FontStyle::Bold,
        fs(18.0),
        left.x + 14,
        cur_y + sc(28),
        left.x + left.w - 10,
        theme.fg_muted,
    );
    let list_hdr_h = sc(42).max(28);
    canvas.fill_rect(left.x + 10, cur_y + list_hdr_h, left.w - 20, 1, theme.border);

    let row_h = sc(62).max(44);
    let list_y = cur_y + list_hdr_h + 8;
    let max_rows = rows_that_fit(left.h - list_hdr_h - 16, row_h);
    hit_zones.srv_page_rows = max_rows;
    hit_zones.srv_list_area = Some(left);
    let start = sv.scroll.min(sv.entries.len().saturating_sub(1));
    for (vi, server) in sv.entries.iter().skip(start).take(max_rows).enumerate() {
        let idx = start + vi;
        let ry = list_y + (vi as i32) * row_h;
        let row_rect = Rect {
            x: left.x + 10,
            y: ry,
            w: left.w - 20,
            h: row_h - 6,
        };
        if idx == sv.selected {
            canvas.fill_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 8, theme.accent_soft, 255);
            canvas.stroke_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 8, theme.accent, 140);
            canvas.fill_rounded_rect(row_rect.x, row_rect.y + 8, 3, (row_rect.h - 16).max(6), 1, theme.accent, 255);
        } else {
            canvas.fill_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 8, theme.bg, 140);
        }
        let connected = sv.connected.contains(&server.id);
        let dot_col = if connected { theme.success } else { theme.fg_muted };
        canvas.fill_rounded_rect(
            row_rect.x + 12,
            row_rect.y + row_rect.h / 2 - 4,
            8,
            8,
            4,
            dot_col,
            if connected { 255 } else { 90 },
        );
        let text_x = row_rect.x + 30;
        let text_max = row_rect.x + row_rect.w - 8;
        canvas.draw_text_clipped(
            font,
            server.display_name(),
            FontStyle::Bold,
            fs(19.0),
            text_x,
            row_rect.y + sc(24).max(16),
            text_max,
            theme.fg,
        );
        canvas.draw_text_clipped(
            font,
            &server_endpoint(server),
            FontStyle::Regular,
            fs(16.5),
            text_x,
            row_rect.y + sc(46).max(31),
            text_max,
            theme.fg_muted,
        );
        hit_zones.srv_rows.push(ServerRowHitZone {
            index: idx,
            id: server.id,
            row_rect,
        });
    }

    // --- Right: selected server detail ---
    let right = Rect {
        x: content_x + left_w + 12,
        y: cur_y,
        w: content_w - left_w - 12,
        h: body_h,
    };
    canvas.fill_rounded_rect(right.x, right.y, right.w, right.h, 10, theme.surface, 255);
    canvas.stroke_rounded_rect(right.x, right.y, right.w, right.h, 10, theme.border, 220);
    let Some(server) = sv.entries.get(sv.selected) else {
        return;
    };
    draw_detail(canvas, font, theme, sv, server, right, s, hit_zones);

    draw_key_hints(
        canvas,
        font,
        theme,
        "↑↓ select  ·  Enter connect  ·  a add  ·  e edit  ·  c add command  ·  Del remove (press twice)  ·  Esc close",
        content_x,
        content_w,
        bottom - hint_h,
        s,
    );
}

fn draw_key_hints(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    hint: &str,
    x: i32,
    w: i32,
    y: i32,
    s: f32,
) {
    let size = (16.0 * s).clamp(8.0, 48.0);
    canvas.draw_text_clipped(font, hint, FontStyle::Regular, size, x, y + (20.0 * s).round() as i32, x + w, theme.fg_muted);
}

#[allow(clippy::too_many_arguments)]
fn draw_detail(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    sv: &ServersViewState<'_>,
    server: &Server,
    right: Rect,
    s: f32,
    hit_zones: &mut TabBarHitZones,
) {
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;

    // Action buttons, right-aligned: Connect | Edit | Delete
    let btn_h = sc(36).max(24);
    let btn_y = right.y + 12;
    let base = btn_y + sc(24).max(16);
    let confirm_server = sv.confirm_delete == Some(ServerDeleteTarget::Server(server.id));
    let delete_label = if confirm_server { "Sure?" } else { "Delete" };
    let delete_w = font.measure_text("Delete", fs(17.0)).max(font.measure_text("Sure?", fs(17.0))) + 26;
    let edit_w = font.measure_text("Edit", fs(17.0)) + 26;
    let connect_label = if sv.connected.contains(&server.id) { "Open session" } else { "Connect" };
    let connect_w = font.measure_text(connect_label, fs(17.0)) + 28;
    let delete_btn = Rect { x: right.x + right.w - delete_w - 12, y: btn_y, w: delete_w, h: btn_h };
    let edit_btn = Rect { x: delete_btn.x - edit_w - 6, y: btn_y, w: edit_w, h: btn_h };
    let connect_btn = Rect { x: edit_btn.x - connect_w - 6, y: btn_y, w: connect_w, h: btn_h };
    draw_button(
        canvas,
        font,
        connect_btn,
        connect_label,
        base,
        &ButtonStyle {
            size: fs(17.0),
            color: theme.success,
            fill: theme.success,
            fill_alpha: 32,
            border: Some((theme.success, 200)),
        },
    );
    draw_button(
        canvas,
        font,
        edit_btn,
        "Edit",
        base,
        &ButtonStyle {
            size: fs(17.0),
            color: theme.fg,
            fill: theme.surface_alt,
            fill_alpha: 255,
            border: Some((theme.border, 210)),
        },
    );
    draw_button(
        canvas,
        font,
        delete_btn,
        delete_label,
        base,
        &confirm_style(theme, confirm_server, fs(17.0)),
    );
    hit_zones.srv_connect_btn = Some(connect_btn);
    hit_zones.srv_edit_btn = Some(edit_btn);
    hit_zones.srv_delete_btn = Some(delete_btn);

    // Name / endpoint / extras
    let text_x = right.x + 16;
    let text_max = (connect_btn.x - 12).max(text_x + 60);
    canvas.draw_text_clipped(
        font,
        server.display_name(),
        FontStyle::Bold,
        fs(22.0),
        text_x,
        right.y + sc(32),
        text_max,
        theme.fg,
    );
    canvas.draw_text_clipped(
        font,
        &server_endpoint(server),
        FontStyle::Regular,
        fs(17.5),
        text_x,
        right.y + sc(56),
        text_max,
        theme.fg_muted,
    );
    let mut extras: Vec<String> = Vec::new();
    if !server.identity_file.trim().is_empty() {
        extras.push(format!("key {}", server.identity_file.trim()));
    }
    if !server.startup_command.trim().is_empty() {
        extras.push(format!("startup: {}", server.startup_command.trim()));
    }
    if !extras.is_empty() {
        canvas.draw_text_clipped(
            font,
            &extras.join("  ·  "),
            FontStyle::Regular,
            fs(16.5),
            text_x,
            right.y + sc(78),
            right.x + right.w - 16,
            theme.fg_muted,
        );
    }

    // Saved commands section
    let section_y = right.y + sc(92);
    canvas.fill_rect(right.x + 10, section_y, right.w - 20, 1, theme.border);
    canvas.draw_text_clipped(
        font,
        "SAVED COMMANDS",
        FontStyle::Bold,
        fs(17.0),
        right.x + 16,
        section_y + sc(28),
        right.x + right.w / 2,
        theme.fg_muted,
    );
    let add_label = "+ Add command (c)";
    let add_w = font.measure_text(add_label, fs(16.5)) + 22;
    let add_h = sc(32).max(22);
    let add_rect = Rect {
        x: right.x + right.w - add_w - 12,
        y: section_y + 6,
        w: add_w,
        h: add_h,
    };
    draw_button(
        canvas,
        font,
        add_rect,
        add_label,
        add_rect.y + sc(22).max(15),
        &ButtonStyle {
            size: fs(16.5),
            color: theme.accent,
            fill: theme.accent_soft,
            fill_alpha: 255,
            border: Some((theme.accent, 200)),
        },
    );
    hit_zones.srv_cmd_add_btn = Some(add_rect);

    let list_top = section_y + sc(46);
    let area = Rect {
        x: right.x,
        y: list_top,
        w: right.w,
        h: (right.y + right.h - list_top - 8).max(1),
    };
    hit_zones.srv_cmd_area = Some(area);
    if server.commands.is_empty() {
        canvas.draw_text_clipped(
            font,
            "No saved commands. Press c to add one.",
            FontStyle::Italic,
            fs(18.0),
            right.x + 16,
            list_top + sc(26),
            right.x + right.w - 16,
            theme.fg_muted,
        );
        return;
    }
    let row_h = sc(56).max(40);
    let max_rows = rows_that_fit(area.h, row_h);
    hit_zones.srv_cmd_page_rows = max_rows;
    let start = sv.cmd_scroll.min(server.commands.len().saturating_sub(1));
    for (vi, cmd) in server.commands.iter().skip(start).take(max_rows).enumerate() {
        let row_rect = Rect {
            x: right.x + 10,
            y: list_top + (vi as i32) * row_h,
            w: right.w - 20,
            h: row_h - 6,
        };
        canvas.fill_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 8, theme.bg, 140);
        let cb_h = sc(32).max(22);
        let cb_y = row_rect.y + (row_rect.h - cb_h) / 2;
        let cb_base = cb_y + sc(22).max(15);
        let confirm = sv.confirm_delete == Some(ServerDeleteTarget::Command(cmd.id));
        let del_label = if confirm { "Sure?" } else { "×" };
        let del_w = if confirm { font.measure_text("Sure?", fs(16.5)) + 22 } else { sc(36).max(26) };
        let edit_w = font.measure_text("Edit", fs(16.5)) + 22;
        let run_w = font.measure_text("Run", fs(16.5)) + 26;
        let delete_btn = Rect { x: row_rect.x + row_rect.w - del_w - 8, y: cb_y, w: del_w, h: cb_h };
        let edit_btn = Rect { x: delete_btn.x - edit_w - 6, y: cb_y, w: edit_w, h: cb_h };
        let run_btn = Rect { x: edit_btn.x - run_w - 6, y: cb_y, w: run_w, h: cb_h };
        draw_button(
            canvas,
            font,
            run_btn,
            "Run",
            cb_base,
            &ButtonStyle {
                size: fs(16.5),
                color: theme.success,
                fill: theme.success,
                fill_alpha: 32,
                border: Some((theme.success, 200)),
            },
        );
        draw_button(
            canvas,
            font,
            edit_btn,
            "Edit",
            cb_base,
            &ButtonStyle {
                size: fs(16.5),
                color: theme.fg,
                fill: theme.surface_alt,
                fill_alpha: 255,
                border: Some((theme.border, 210)),
            },
        );
        draw_button(canvas, font, delete_btn, del_label, cb_base, &confirm_style(theme, confirm, fs(16.5)));

        let text_x = row_rect.x + 12;
        let text_max = run_btn.x - 10;
        let named = cmd.name.trim() != "" && cmd.display_name() != cmd.command;
        canvas.draw_text_clipped(
            font,
            cmd.display_name(),
            FontStyle::Bold,
            fs(18.0),
            text_x,
            row_rect.y + if named { sc(23).max(16) } else { sc(30).max(20) },
            text_max,
            theme.fg,
        );
        if named {
            canvas.draw_text_clipped(
                font,
                &cmd.command,
                FontStyle::Regular,
                fs(16.0),
                text_x,
                row_rect.y + sc(43).max(30),
                text_max,
                theme.fg_muted,
            );
        }
        hit_zones.srv_cmd_rows.push(ServerCommandRowHitZone {
            id: cmd.id,
            row_rect,
            run_btn,
            edit_btn,
            delete_btn,
        });
    }
}

fn confirm_style(theme: &Theme, armed: bool, size: f32) -> ButtonStyle {
    if armed {
        ButtonStyle {
            size,
            color: theme.bg,
            fill: theme.danger,
            fill_alpha: 255,
            border: None,
        }
    } else {
        ButtonStyle {
            size,
            color: theme.fg_muted,
            fill: theme.surface_alt,
            fill_alpha: 200,
            border: None,
        }
    }
}

/// Draws the inline form card and registers its hit zones; returns the card height.
#[allow(clippy::too_many_arguments)]
fn draw_form(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    form: &ServerFormView<'_>,
    cursor_blink_on: bool,
    content_x: i32,
    cur_y: i32,
    content_w: i32,
    s: f32,
    hit_zones: &mut TabBarHitZones,
) -> i32 {
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;

    let field_h = sc(42).max(28);
    let row_pitch = field_h + sc(30);
    let rows = form.fields.iter().map(|f| f.row).max().map_or(0, |r| r + 1) as i32;
    let fbtn_h = sc(38).max(26);
    let err_h = if form.error.is_some() { sc(26) } else { 0 };
    let form_h = sc(46) + rows * row_pitch + err_h + fbtn_h + sc(18);

    canvas.fill_rounded_rect(content_x, cur_y, content_w, form_h, 10, theme.surface, 255);
    canvas.stroke_rounded_rect(content_x, cur_y, content_w, form_h, 10, theme.accent, 220);
    canvas.draw_text_clipped(
        font,
        form.title,
        FontStyle::Bold,
        fs(18.0),
        content_x + 14,
        cur_y + sc(28),
        content_x + 360,
        theme.accent,
    );
    let fhint = if cfg!(target_os = "macos") {
        "Tab switch field  ·  Cmd+V paste  ·  Enter submit  ·  Esc cancel"
    } else {
        "Tab switch field  ·  Ctrl+V paste  ·  Enter submit  ·  Esc cancel"
    };
    let fhw = font.measure_text(fhint, fs(16.5));
    if content_w > fhw + 340 {
        canvas.draw_text_clipped(
            font,
            fhint,
            FontStyle::Regular,
            fs(16.5),
            content_x + content_w - fhw - 14,
            cur_y + sc(28),
            content_x + content_w - 10,
            theme.fg_muted,
        );
    }

    let inner_x = content_x + 14;
    let inner_w = content_w - 28;
    let gap = 12i32;
    hit_zones.srv_form_fields.clear();
    for row in 0..rows as usize {
        let in_row: Vec<(usize, &crate::ui::renderer::ServerFormFieldView<'_>)> =
            form.fields.iter().enumerate().filter(|(_, f)| f.row == row).collect();
        let total_weight: i32 = in_row.iter().map(|(_, f)| f.weight).sum::<i32>().max(1);
        let avail = inner_w - gap * (in_row.len() as i32 - 1).max(0);
        let fy = cur_y + sc(60) + (row as i32) * row_pitch;
        let mut fx = inner_x;
        for (n, (idx, f)) in in_row.iter().enumerate() {
            let w = if n + 1 == in_row.len() {
                inner_x + inner_w - fx
            } else {
                avail * f.weight / total_weight
            };
            let rect = Rect { x: fx, y: fy, w, h: field_h };
            let focused = *idx == form.active;
            draw_text_field(canvas, font, theme, f.label, f.placeholder, f.text, f.cursor, rect, focused, cursor_blink_on, s);
            hit_zones.srv_form_fields.push((*idx, rect));
            fx += w + gap;
        }
    }

    let mut btn_y = cur_y + sc(60) + rows * row_pitch - sc(8);
    if let Some(err) = form.error {
        canvas.draw_text_clipped(
            font,
            err,
            FontStyle::Bold,
            fs(17.0),
            inner_x,
            btn_y + sc(8),
            inner_x + inner_w,
            theme.danger,
        );
        btn_y += err_h;
    }
    let base = btn_y + sc(25).max(17);
    let pw = font.measure_text(form.submit_label, fs(17.5)) + 26;
    let primary = Rect { x: inner_x, y: btn_y, w: pw, h: fbtn_h };
    draw_button(
        canvas,
        font,
        primary,
        form.submit_label,
        base,
        &ButtonStyle {
            size: fs(17.5),
            color: theme.success,
            fill: theme.success,
            fill_alpha: 40,
            border: Some((theme.success, 230)),
        },
    );
    hit_zones.srv_form_submit_btn = Some(primary);
    let cw = font.measure_text("Cancel", fs(17.5)) + 22;
    let cancel = Rect { x: primary.x + primary.w + 8, y: btn_y, w: cw, h: fbtn_h };
    draw_button(
        canvas,
        font,
        cancel,
        "Cancel",
        base,
        &ButtonStyle {
            size: fs(17.5),
            color: theme.fg_muted,
            fill: theme.surface_alt,
            fill_alpha: 180,
            border: None,
        },
    );
    hit_zones.srv_form_cancel_btn = Some(cancel);
    form_h
}
