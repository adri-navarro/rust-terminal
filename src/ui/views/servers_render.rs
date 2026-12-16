//! Servers tab renderer: server list, selected-server detail with saved commands, inline forms.

use crate::config::{Config, Rgb, Theme};
use crate::servers::{ContainerState, RemoteStack, Server, remote_file_name};
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{
    EnvVarRowHitZone, STATUS_BAR_H, ServerCommandRowHitZone, ServerRowHitZone,
    ServerStackRowHitZone, TabBarHitZones, top_reserved,
};
use crate::ui::font::{FontEngine, FontStyle};
use crate::ui::renderer::{
    EnvVarField, RemoteEnvView, ServerDeleteTarget, ServerDetailSubtab, ServerFormView,
    ServersViewState,
};
use crate::ui::text_input::visible_slice_for_cursor;
use crate::ui::widgets::text_field::draw_text_field;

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
    let left_w = (content_w * 28 / 100).clamp(210, 340).min(content_w - 280);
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

    let hint = if sv.remote_env.is_some() {
        if cfg!(target_os = "macos") {
            "Tab/Enter navigate  ·  ⌘S save  ·  n add var  ·  m mask/unmask  ·  r reload  ·  Esc back"
        } else {
            "Tab/Enter navigate  ·  Ctrl+S save  ·  n add var  ·  m mask/unmask  ·  r reload  ·  Esc back"
        }
    } else {
        "↑↓ select  ·  Enter connect  ·  r inspect/refresh  ·  a add  ·  e edit  ·  c add command  ·  Esc close"
    };
    draw_key_hints(
        canvas,
        font,
        theme,
        hint,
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

    // Action buttons, right-aligned: Refresh | Connect | Edit | Delete
    let btn_h = sc(36).max(24);
    let btn_y = right.y + 12;
    let base = btn_y + sc(24).max(16);
    let confirm_server = sv.confirm_delete == Some(ServerDeleteTarget::Server(server.id));
    let delete_label = if confirm_server { "Sure?" } else { "Delete" };
    let delete_w = font.measure_text("Delete", fs(16.5)).max(font.measure_text("Sure?", fs(16.5))) + 22;
    let edit_w = font.measure_text("Edit", fs(16.5)) + 22;
    let connect_label = if sv.connected.contains(&server.id) { "Open session" } else { "Connect" };
    let connect_w = font.measure_text(connect_label, fs(16.5)) + 24;
    let refresh_label = if sv.inspecting {
        "Scanning..."
    } else if sv.inspection.is_some() {
        "Refresh"
    } else {
        "Inspect"
    };
    let refresh_w = font.measure_text(refresh_label, fs(16.5)) + 22;

    let delete_btn = Rect { x: right.x + right.w - delete_w - 12, y: btn_y, w: delete_w, h: btn_h };
    let edit_btn = Rect { x: delete_btn.x - edit_w - 6, y: btn_y, w: edit_w, h: btn_h };
    let connect_btn = Rect { x: edit_btn.x - connect_w - 6, y: btn_y, w: connect_w, h: btn_h };
    let refresh_btn = Rect { x: connect_btn.x - refresh_w - 6, y: btn_y, w: refresh_w, h: btn_h };

    draw_button(
        canvas,
        font,
        refresh_btn,
        refresh_label,
        base,
        &ButtonStyle {
            size: fs(16.5),
            color: if sv.inspecting { theme.warning } else { theme.accent },
            fill: theme.accent_soft,
            fill_alpha: 255,
            border: Some((if sv.inspecting { theme.warning } else { theme.accent }, 200)),
        },
    );
    draw_button(
        canvas,
        font,
        connect_btn,
        connect_label,
        base,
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
        base,
        &ButtonStyle {
            size: fs(16.5),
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
        &confirm_style(theme, confirm_server, fs(16.5)),
    );
    hit_zones.srv_refresh_btn = Some(refresh_btn);
    hit_zones.srv_connect_btn = Some(connect_btn);
    hit_zones.srv_edit_btn = Some(edit_btn);
    hit_zones.srv_delete_btn = Some(delete_btn);

    // Name / endpoint / extras
    let text_x = right.x + 16;
    let text_max = (refresh_btn.x - 12).max(text_x + 60);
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
        fs(17.0),
        text_x,
        right.y + sc(55),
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
    let section_y = if !extras.is_empty() {
        canvas.draw_text_clipped(
            font,
            &extras.join("  ·  "),
            FontStyle::Regular,
            fs(15.5),
            text_x,
            right.y + sc(76),
            right.x + right.w - 16,
            theme.fg_muted,
        );
        right.y + sc(88)
    } else {
        right.y + sc(68)
    };
    canvas.fill_rect(right.x + 10, section_y, right.w - 20, 1, theme.border);

    // If the embedded remote `.env` editor is active, render it in the detail body.
    if let Some(ref env) = sv.remote_env {
        draw_remote_env_editor(canvas, font, theme, env, sv.cursor_blink_on, right, section_y + 10, s, hit_zones);
        return;
    }

    // Sub-tab pill bar: Projects (N) | Commands (M)
    let pill_y = section_y + 10;
    let pill_h = sc(32).max(24);
    let pill_base = pill_y + sc(22).max(16);
    let stack_count = sv.inspection.map_or(0, |i| i.stacks.len());
    let proj_label = if sv.inspection.is_some() {
        format!("Projects ({stack_count})")
    } else {
        "Projects".to_string()
    };
    let cmd_label = format!("Commands ({})", server.commands.len());
    let proj_w = font.measure_text(&proj_label, fs(16.0)) + 24;
    let cmd_w = font.measure_text(&cmd_label, fs(16.0)) + 24;
    let proj_rect = Rect { x: right.x + 14, y: pill_y, w: proj_w, h: pill_h };
    let cmd_rect = Rect { x: proj_rect.x + proj_rect.w + 8, y: pill_y, w: cmd_w, h: pill_h };

    let proj_active = sv.subtab == ServerDetailSubtab::Projects;
    draw_button(
        canvas,
        font,
        proj_rect,
        &proj_label,
        pill_base,
        &ButtonStyle {
            size: fs(16.0),
            color: if proj_active { theme.accent } else { theme.fg_muted },
            fill: if proj_active { theme.accent_soft } else { theme.bg },
            fill_alpha: if proj_active { 255 } else { 150 },
            border: Some((if proj_active { theme.accent } else { theme.border }, if proj_active { 220 } else { 140 })),
        },
    );
    draw_button(
        canvas,
        font,
        cmd_rect,
        &cmd_label,
        pill_base,
        &ButtonStyle {
            size: fs(16.0),
            color: if !proj_active { theme.accent } else { theme.fg_muted },
            fill: if !proj_active { theme.accent_soft } else { theme.bg },
            fill_alpha: if !proj_active { 255 } else { 150 },
            border: Some((if !proj_active { theme.accent } else { theme.border }, if !proj_active { 220 } else { 140 })),
        },
    );
    hit_zones.srv_subtab_projects_btn = Some(proj_rect);
    hit_zones.srv_subtab_commands_btn = Some(cmd_rect);

    if proj_active {
        let list_top = pill_y + pill_h + 12;
        draw_stacks_list(canvas, font, theme, sv, right, list_top, s, hit_zones);
        return;
    }

    // Commands sub-tab: "+ Add command (c)" on the right of the pill bar
    let add_label = "+ Add command (c)";
    let add_w = font.measure_text(add_label, fs(16.0)) + 22;
    let add_rect = Rect {
        x: right.x + right.w - add_w - 12,
        y: pill_y,
        w: add_w,
        h: pill_h,
    };
    draw_button(
        canvas,
        font,
        add_rect,
        add_label,
        pill_base,
        &ButtonStyle {
            size: fs(16.0),
            color: theme.accent,
            fill: theme.accent_soft,
            fill_alpha: 255,
            border: Some((theme.accent, 200)),
        },
    );
    hit_zones.srv_cmd_add_btn = Some(add_rect);

    let list_top = pill_y + pill_h + 12;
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

#[allow(clippy::too_many_arguments)]
fn draw_stacks_list(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    sv: &ServersViewState<'_>,
    right: Rect,
    list_top: i32,
    s: f32,
    hit_zones: &mut TabBarHitZones,
) {
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;

    let area = Rect {
        x: right.x,
        y: list_top,
        w: right.w,
        h: (right.y + right.h - list_top - 8).max(1),
    };
    hit_zones.srv_stack_area = Some(area);

    if let Some(err) = sv.inspect_error {
        canvas.draw_text_clipped(
            font,
            &format!("Inspection failed: {err}"),
            FontStyle::Bold,
            fs(16.0),
            right.x + 16,
            list_top + sc(22),
            right.x + right.w - 16,
            theme.danger,
        );
        canvas.draw_text_clipped(
            font,
            "Press r or click Refresh to retry (requires SSH key authentication).",
            FontStyle::Regular,
            fs(15.0),
            right.x + 16,
            list_top + sc(46),
            right.x + right.w - 16,
            theme.fg_muted,
        );
        return;
    }

    if sv.inspecting && sv.inspection.is_none() {
        canvas.draw_text_clipped(
            font,
            "Inspecting server over SSH (Docker Compose stacks & .env files)...",
            FontStyle::Italic,
            fs(17.0),
            right.x + 16,
            list_top + sc(26),
            right.x + right.w - 16,
            theme.fg_muted,
        );
        return;
    }

    let Some(insp) = sv.inspection else {
        canvas.draw_text_clipped(
            font,
            "Click Inspect (r) to list Docker Compose projects and .env files on this server.",
            FontStyle::Italic,
            fs(17.0),
            right.x + 16,
            list_top + sc(26),
            right.x + right.w - 16,
            theme.fg_muted,
        );
        return;
    };

    if insp.stacks.is_empty() {
        canvas.draw_text_clipped(
            font,
            "No Docker Compose projects found on this server.",
            FontStyle::Italic,
            fs(17.0),
            right.x + 16,
            list_top + sc(26),
            right.x + right.w - 16,
            theme.fg_muted,
        );
        return;
    }

    let row_h = sc(68).max(52);
    let max_rows = rows_that_fit(area.h, row_h);
    hit_zones.srv_stack_page_rows = max_rows;
    let start = sv.stack_scroll.min(insp.stacks.len().saturating_sub(1));

    for (vi, stack) in insp.stacks.iter().skip(start).take(max_rows).enumerate() {
        let stack_index = start + vi;
        let row_rect = Rect {
            x: right.x + 12,
            y: list_top + (vi as i32) * row_h,
            w: right.w - 24,
            h: row_h - 6,
        };
        canvas.fill_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 8, theme.bg, 150);
        canvas.stroke_rounded_rect(row_rect.x, row_rect.y, row_rect.w, row_rect.h, 8, theme.border, 120);

        // Right-aligned action buttons: [Env] [Up -d] [Logs] [Shell]
        let btn_h = sc(30).max(22);
        let btn_y = row_rect.y + (row_rect.h - btn_h) / 2;
        let btn_base = btn_y + sc(20).max(15);
        let btn_sz = fs(14.5);

        let shell_w = font.measure_text("Shell", btn_sz) + 18;
        let logs_w = font.measure_text("Logs", btn_sz) + 18;
        let up_w = font.measure_text("Up -d", btn_sz) + 18;

        let mut next_x = row_rect.x + row_rect.w - 8;
        let shell_btn = Rect { x: next_x - shell_w, y: btn_y, w: shell_w, h: btn_h };
        next_x = shell_btn.x - 6;
        let logs_btn = Rect { x: next_x - logs_w, y: btn_y, w: logs_w, h: btn_h };
        next_x = logs_btn.x - 6;
        let up_btn = Rect { x: next_x - up_w, y: btn_y, w: up_w, h: btn_h };
        next_x = up_btn.x - 6;

        let env_btn = if !stack.env_files.is_empty() {
            let env_label = if stack.env_files.len() == 1 {
                remote_file_name(&stack.env_files[0]).to_string()
            } else {
                format!(".env ({})", stack.env_files.len())
            };
            let env_w = font.measure_text(&env_label, btn_sz) + 20;
            let rect = Rect { x: next_x - env_w, y: btn_y, w: env_w, h: btn_h };
            next_x = rect.x - 8;
            draw_button(
                canvas,
                font,
                rect,
                &env_label,
                btn_base,
                &ButtonStyle {
                    size: btn_sz,
                    color: theme.warning,
                    fill: theme.warning,
                    fill_alpha: 28,
                    border: Some((theme.warning, 200)),
                },
            );
            Some(rect)
        } else {
            None
        };

        draw_button(
            canvas,
            font,
            up_btn,
            "Up -d",
            btn_base,
            &ButtonStyle {
                size: btn_sz,
                color: theme.success,
                fill: theme.success,
                fill_alpha: 28,
                border: Some((theme.success, 190)),
            },
        );
        draw_button(
            canvas,
            font,
            logs_btn,
            "Logs",
            btn_base,
            &ButtonStyle {
                size: btn_sz,
                color: theme.info,
                fill: theme.surface_alt,
                fill_alpha: 255,
                border: Some((theme.border, 190)),
            },
        );
        draw_button(
            canvas,
            font,
            shell_btn,
            "Shell",
            btn_base,
            &ButtonStyle {
                size: btn_sz,
                color: theme.fg,
                fill: theme.surface_alt,
                fill_alpha: 255,
                border: Some((theme.border, 190)),
            },
        );

        // Status dot
        let dot_col = if stack.has_error() {
            theme.danger
        } else if stack.running_count() > 0 {
            theme.success
        } else {
            theme.fg_muted
        };
        canvas.fill_rounded_rect(
            row_rect.x + 12,
            row_rect.y + sc(19).max(13),
            8,
            8,
            4,
            dot_col,
            255,
        );

        // Stack name + status pill
        let text_x = row_rect.x + 28;
        let text_max = (next_x - 6).max(text_x + 60);
        let name_w = font.measure_text(&stack.name, fs(18.0));
        canvas.draw_text_clipped(
            font,
            &stack.name,
            FontStyle::Bold,
            fs(18.0),
            text_x,
            row_rect.y + sc(25).max(18),
            text_max,
            theme.fg,
        );

        let badge = stack.status_summary();
        let badge_x = text_x + name_w + 10;
        let badge_w = font.measure_text(&badge, fs(13.0)) + 14;
        if badge_x + badge_w <= text_max {
            let bh = sc(20).max(16);
            let by = row_rect.y + sc(11).max(7);
            canvas.fill_rounded_rect(badge_x, by, badge_w, bh, 5, dot_col, 32);
            canvas.draw_text_clipped(
                font,
                &badge,
                FontStyle::Bold,
                fs(13.0),
                badge_x + 7,
                by + sc(14).max(11),
                badge_x + badge_w - 2,
                dot_col,
            );
        }

        // Second line: compact container list
        let sub = format_containers_summary(stack);
        canvas.draw_text_clipped(
            font,
            &sub,
            FontStyle::Regular,
            fs(14.5),
            text_x,
            row_rect.y + sc(48).max(34),
            text_max,
            theme.fg_muted,
        );

        hit_zones.srv_stack_rows.push(ServerStackRowHitZone {
            stack_index,
            row_rect,
            env_btn,
            up_btn: Some(up_btn),
            logs_btn: Some(logs_btn),
            shell_btn: Some(shell_btn),
        });
    }
}

fn format_containers_summary(stack: &RemoteStack) -> String {
    if stack.containers.is_empty() {
        return stack.working_dir.clone();
    }
    stack
        .containers
        .iter()
        .map(|c| {
            let short = c
                .name
                .strip_prefix(&format!("{}-", stack.name))
                .unwrap_or(&c.name);
            let tag = match c.state() {
                ContainerState::Healthy => "healthy",
                ContainerState::Running => "up",
                ContainerState::ExitedOk => "done",
                ContainerState::ExitedError => "error",
                ContainerState::Other => "other",
            };
            format!("{short} ({tag})")
        })
        .collect::<Vec<_>>()
        .join("  ·  ")
}

#[allow(clippy::too_many_arguments)]
fn draw_remote_env_editor(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    ev: &RemoteEnvView<'_>,
    cursor_blink_on: bool,
    right: Rect,
    top_y: i32,
    s: f32,
    hit_zones: &mut TabBarHitZones,
) {
    let fs = |base: f32| (base * s).clamp(8.0, 48.0);
    let sc = |v: i32| ((v as f32) * s).round() as i32;

    let pad_r = 14;
    let rx = right.x + pad_r;
    let rw = (right.w - pad_r * 2).max(200);
    let mut ry = top_y;

    // Row 1: [← Back]  StackName / .env.production  • Unsaved      [Apply (up -d)] [Save]
    let tb_h = sc(32).max(24);
    let tb_base = ry + sc(22).max(16);

    let back_label = "← Back";
    let back_w = font.measure_text(back_label, fs(15.0)) + 18;
    let back_rect = Rect { x: rx, y: ry, w: back_w, h: tb_h };
    draw_button(
        canvas,
        font,
        back_rect,
        back_label,
        tb_base,
        &ButtonStyle {
            size: fs(15.0),
            color: theme.fg,
            fill: theme.surface_alt,
            fill_alpha: 255,
            border: Some((theme.border, 190)),
        },
    );
    hit_zones.srv_env_back_btn = Some(back_rect);

    let save_label = if ev.saving {
        "Saving..."
    } else if ev.dirty {
        if cfg!(target_os = "macos") { "Save (⌘S)" } else { "Save (Ctrl+S)" }
    } else {
        "Saved"
    };
    let save_w = font.measure_text(save_label, fs(15.0)) + 22;
    let apply_label = "Apply (up -d)";
    let apply_w = font.measure_text(apply_label, fs(15.0)) + 20;

    let apply_rect = Rect { x: rx + rw - apply_w, y: ry, w: apply_w, h: tb_h };
    let save_rect = Rect { x: apply_rect.x - save_w - 8, y: ry, w: save_w, h: tb_h };

    draw_button(
        canvas,
        font,
        apply_rect,
        apply_label,
        tb_base,
        &ButtonStyle {
            size: fs(15.0),
            color: if ev.just_saved { theme.bg } else { theme.success },
            fill: theme.success,
            fill_alpha: if ev.just_saved { 255 } else { 28 },
            border: Some((theme.success, 210)),
        },
    );
    draw_button(
        canvas,
        font,
        save_rect,
        save_label,
        tb_base,
        &ButtonStyle {
            size: fs(15.0),
            color: if ev.dirty && !ev.saving { theme.bg } else { theme.fg_muted },
            fill: if ev.dirty && !ev.saving { theme.accent } else { theme.surface_alt },
            fill_alpha: 255,
            border: if ev.dirty && !ev.saving { None } else { Some((theme.border, 180)) },
        },
    );
    hit_zones.srv_env_apply_btn = Some(apply_rect);
    hit_zones.srv_env_save_btn = Some(save_rect);

    let active_fname = ev
        .env_files
        .get(ev.active_file_idx)
        .map(|p| remote_file_name(p))
        .unwrap_or(".env");
    let status_tag = if ev.dirty { "  • Unsaved" } else { "" };
    let title = format!("{} / {}{}", ev.stack_name, active_fname, status_tag);
    let title_x = back_rect.x + back_rect.w + 12;
    let title_max = (save_rect.x - 10).max(title_x + 40);
    canvas.draw_text_clipped(
        font,
        &title,
        FontStyle::Bold,
        fs(17.5),
        title_x,
        tb_base,
        title_max,
        if ev.dirty { theme.warning } else { theme.fg },
    );

    ry += tb_h + 8;

    // Row 2: Optional file switcher pills (if multiple .env* files) + [+ Add Var] [Show/Hide] [Reload]
    let sub_h = sc(28).max(22);
    let sub_base = ry + sc(19).max(14);
    let mut left_x = rx;
    if ev.env_files.len() > 1 {
        for (idx, path) in ev.env_files.iter().enumerate() {
            let fname = remote_file_name(path);
            let pw = font.measure_text(fname, fs(14.0)) + 16;
            let prect = Rect { x: left_x, y: ry, w: pw, h: sub_h };
            let active = idx == ev.active_file_idx;
            draw_button(
                canvas,
                font,
                prect,
                fname,
                sub_base,
                &ButtonStyle {
                    size: fs(14.0),
                    color: if active { theme.accent } else { theme.fg_muted },
                    fill: if active { theme.accent_soft } else { theme.bg },
                    fill_alpha: 255,
                    border: Some((if active { theme.accent } else { theme.border }, 190)),
                },
            );
            hit_zones.srv_env_file_btns.push((idx, prect));
            left_x += pw + 6;
        }
    } else if let Some(path) = ev.env_files.get(ev.active_file_idx) {
        let info = format!(
            "{path}  ·  {} var{}",
            ev.rows.len(),
            if ev.rows.len() == 1 { "" } else { "s" }
        );
        canvas.draw_text_clipped(
            font,
            &info,
            FontStyle::Regular,
            fs(13.5),
            left_x,
            sub_base,
            rx + rw - 280,
            theme.fg_muted,
        );
    }

    let reload_w = font.measure_text("Reload", fs(14.0)) + 16;
    let mask_label = if ev.mask_values { "Show" } else { "Hide" };
    let mask_w = font.measure_text(mask_label, fs(14.0)) + 16;
    let add_label = "+ Add Var";
    let add_w = font.measure_text(add_label, fs(14.0)) + 18;

    let reload_rect = Rect { x: rx + rw - reload_w, y: ry, w: reload_w, h: sub_h };
    let mask_rect = Rect { x: reload_rect.x - mask_w - 6, y: ry, w: mask_w, h: sub_h };
    let add_rect = Rect { x: mask_rect.x - add_w - 6, y: ry, w: add_w, h: sub_h };

    draw_button(
        canvas,
        font,
        add_rect,
        add_label,
        sub_base,
        &ButtonStyle {
            size: fs(14.0),
            color: theme.accent,
            fill: theme.accent_soft,
            fill_alpha: 255,
            border: Some((theme.accent, 200)),
        },
    );
    draw_button(
        canvas,
        font,
        mask_rect,
        mask_label,
        sub_base,
        &ButtonStyle {
            size: fs(14.0),
            color: if ev.mask_values { theme.warning } else { theme.fg_muted },
            fill: theme.surface_alt,
            fill_alpha: 255,
            border: Some((if ev.mask_values { theme.warning } else { theme.border }, 190)),
        },
    );
    draw_button(
        canvas,
        font,
        reload_rect,
        "Reload",
        sub_base,
        &ButtonStyle {
            size: fs(14.0),
            color: theme.fg_muted,
            fill: theme.surface_alt,
            fill_alpha: 255,
            border: Some((theme.border, 180)),
        },
    );
    hit_zones.srv_env_add_var_btn = Some(add_rect);
    hit_zones.srv_env_mask_btn = Some(mask_rect);
    hit_zones.srv_env_reload_btn = Some(reload_rect);

    ry += sub_h + 8;

    if let Some(err) = ev.io_error {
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

    if ev.loading {
        canvas.draw_text_clipped(
            font,
            "Loading .env over SSH...",
            FontStyle::Italic,
            fs(16.5),
            rx,
            ry + sc(24),
            rx + rw,
            theme.fg_muted,
        );
        return;
    }

    // Column headers: KEY | VALUE | (delete)
    let del_col_w = sc(32).max(26);
    let col_gap = 10;
    let avail_inputs_w = (rw - del_col_w - col_gap * 2).max(160);
    let key_col_w = ((avail_inputs_w * 36) / 100).max(110);
    let val_col_w = (avail_inputs_w - key_col_w).max(110);
    let key_x = rx;
    let val_x = key_x + key_col_w + col_gap;
    let del_x = val_x + val_col_w + col_gap;

    canvas.draw_text_clipped(
        font,
        "KEY",
        FontStyle::Bold,
        fs(13.0),
        key_x + 4,
        ry + sc(14),
        key_x + key_col_w,
        theme.fg_muted,
    );
    canvas.draw_text_clipped(
        font,
        "VALUE",
        FontStyle::Bold,
        fs(13.0),
        val_x + 4,
        ry + sc(14),
        val_x + val_col_w,
        theme.fg_muted,
    );
    ry += sc(22);

    let var_area_h = (right.y + right.h - ry - 10).max(40);
    hit_zones.srv_env_var_area = Some(Rect {
        x: rx,
        y: ry,
        w: rw,
        h: var_area_h,
    });

    let var_row_h = sc(40).max(32);
    let var_page = rows_that_fit(var_area_h, var_row_h);
    hit_zones.srv_env_var_page_rows = var_page;

    if ev.rows.is_empty() {
        canvas.draw_text_clipped(
            font,
            "No variables in this file. Click \"+ Add Var\" (or press n) to add one.",
            FontStyle::Italic,
            fs(16.0),
            rx + 4,
            ry + sc(26),
            rx + rw,
            theme.fg_muted,
        );
        return;
    }

    let start_v = ev.var_scroll.min(ev.rows.len().saturating_sub(1));
    let box_h = var_row_h - 6;
    let input_fs = fs(15.0);

    for (vis_idx, (idx, row)) in ev
        .rows
        .iter()
        .enumerate()
        .skip(start_v)
        .take(var_page)
        .enumerate()
    {
        let y = ry + vis_idx as i32 * var_row_h;
        let text_base = y + box_h / 2 + sc(5).max(4);

        let key_rect = Rect { x: key_x, y, w: key_col_w, h: box_h };
        let value_rect = Rect { x: val_x, y, w: val_col_w, h: box_h };
        let delete_btn = Rect { x: del_x, y, w: del_col_w, h: box_h };

        let key_focused = ev.focused_var == Some((idx, EnvVarField::Key));
        let val_focused = ev.focused_var == Some((idx, EnvVarField::Value));
        let key_trimmed = row.key.trim();
        let warn = if key_trimmed.is_empty() {
            Some(theme.danger)
        } else if ev.duplicate_keys.contains(key_trimmed) {
            Some(theme.warning)
        } else {
            None
        };

        draw_inline_input_box(
            canvas,
            font,
            theme,
            key_rect,
            row.key,
            row.key_cursor,
            "KEY",
            key_focused,
            cursor_blink_on,
            false,
            warn,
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
            cursor_blink_on,
            ev.mask_values,
            None,
            input_fs,
            text_base,
        );
        draw_button(
            canvas,
            font,
            delete_btn,
            "×",
            text_base,
            &ButtonStyle {
                size: fs(16.0),
                color: theme.danger,
                fill: theme.surface_alt,
                fill_alpha: 200,
                border: Some((theme.border, 150)),
            },
        );

        hit_zones.srv_env_var_rows.push(EnvVarRowHitZone {
            index: idx,
            row_rect: Rect { x: rx, y, w: rw, h: box_h },
            key_rect,
            value_rect,
            delete_btn,
        });
    }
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
