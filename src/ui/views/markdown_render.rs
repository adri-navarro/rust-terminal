//! Software-rendered Markdown document viewer.

use crate::config::{Config, Rgb, Theme};
use crate::markdown::{ListMarker, MdBlock, MdSpan};
use crate::ui::canvas::{Canvas, Rect};
use crate::ui::chrome::tab_bar::{STATUS_BAR_H, TabBarHitZones, top_reserved};
use crate::ui::font::{FontEngine, FontStyle};
use crate::ui::renderer::MarkdownViewState;

const HEADER_H: i32 = 44;
const DOC_TABS_H: i32 = 30;
const SEARCH_BAR_H: i32 = 38;
const CODE_PILL_PAD_X: i32 = 5;

struct RenderRun {
    text: String,
    style: FontStyle,
    code: bool,
    strikethrough: bool,
    link: Option<String>,
    width: i32,
}

struct PaintCtx<'a, 'b> {
    canvas: &'a mut Canvas<'b>,
    theme: &'a Theme,
    font: &'a mut FontEngine,
    hit_zones: &'a mut TabBarHitZones,
    body_top: i32,
    body_bottom: i32,
    scroll: i32,
    base_size: f32,
    search_query_lower: String,
    search_current: usize,
    hovered_link: Option<&'a str>,
    code_block_idx: usize,
    match_counter: usize,
}

impl<'a, 'b> PaintCtx<'a, 'b> {
    fn to_screen_y(&self, content_y: i32) -> i32 {
        self.body_top + content_y - self.scroll
    }

    fn is_band_visible(&self, content_y: i32, height: i32) -> bool {
        let sy = self.to_screen_y(content_y);
        sy + height > self.body_top && sy < self.body_bottom
    }

    fn draw_blocks(&mut self, blocks: &[MdBlock], x: i32, max_w: i32, mut y: i32) -> i32 {
        for block in blocks {
            y = self.draw_block(block, x, max_w, y);
        }
        y
    }

    fn draw_block(&mut self, block: &MdBlock, x: i32, max_w: i32, y: i32) -> i32 {
        match block {
            MdBlock::Heading { level, spans } => self.draw_heading(*level, spans, x, max_w, y),
            MdBlock::Paragraph { spans } => self.draw_paragraph(spans, x, max_w, y),
            MdBlock::CodeBlock { lang, code } => {
                let idx = self.code_block_idx;
                self.code_block_idx += 1;
                self.draw_code_block(idx, lang.as_deref(), code, x, max_w, y)
            }
            MdBlock::ListItem {
                depth,
                marker,
                spans,
            } => self.draw_list_item(*depth, *marker, spans, x, max_w, y),
            MdBlock::BlockQuote { blocks } => self.draw_blockquote(blocks, x, max_w, y),
            MdBlock::Rule => self.draw_rule(x, max_w, y),
            MdBlock::Table { headers, rows } => self.draw_table(headers, rows, x, max_w, y),
        }
    }

    fn draw_heading(&mut self, level: u8, spans: &[MdSpan], x: i32, max_w: i32, y: i32) -> i32 {
        let (scale, top_gap, bottom_gap, divider, color) = match level {
            1 => (1.62, 16, 14, true, self.theme.accent),
            2 => (1.34, 14, 10, true, self.theme.fg),
            3 => (1.16, 12, 8, false, self.theme.info),
            4 => (1.06, 10, 6, false, self.theme.fg),
            _ => (1.0, 8, 6, false, self.theme.fg_muted),
        };
        let px_size = (self.base_size * scale).clamp(13.0, 34.0);
        let line_h = (px_size * 1.38).round() as i32;
        let cur_y = y + top_gap;

        let bold_spans: Vec<MdSpan> = spans
            .iter()
            .map(|s| MdSpan {
                bold: true,
                ..s.clone()
            })
            .collect();
        let lines = wrap_spans(self.font, &bold_spans, px_size, max_w);
        let mut cy = cur_y;
        for line in &lines {
            self.draw_wrapped_line(line, x, cy, line_h, px_size, color);
            cy += line_h;
        }

        if divider {
            let line_y = cy + 4;
            if self.is_band_visible(line_y, 2) {
                let sy = self.to_screen_y(line_y);
                if sy >= self.body_top && sy < self.body_bottom {
                    self.canvas
                        .fill_rect_alpha(x, sy, max_w, 1, self.theme.border, 210);
                }
            }
            cy += 8;
        }
        cy + bottom_gap
    }

    fn draw_paragraph(&mut self, spans: &[MdSpan], x: i32, max_w: i32, y: i32) -> i32 {
        let px_size = self.base_size;
        let line_h = (px_size * 1.56).round() as i32;
        let lines = wrap_spans(self.font, spans, px_size, max_w);
        let mut cy = y;
        for line in &lines {
            self.draw_wrapped_line(line, x, cy, line_h, px_size, self.theme.fg);
            cy += line_h;
        }
        cy + 10
    }

    fn draw_list_item(
        &mut self,
        depth: usize,
        marker: ListMarker,
        spans: &[MdSpan],
        x: i32,
        max_w: i32,
        y: i32,
    ) -> i32 {
        let px_size = self.base_size;
        let line_h = (px_size * 1.52).round() as i32;
        let indent = (depth as i32).min(6) * 22;
        let marker_w = match marker {
            ListMarker::Ordered(n) => {
                let s = format!("{n}. ");
                self.font.measure_text(&s, px_size).max(24)
            }
            ListMarker::Task(_) => 24,
            ListMarker::Bullet => 20,
        };
        let text_x = x + indent + marker_w;
        let text_w = (max_w - indent - marker_w).max(120);

        if self.is_band_visible(y, line_h) {
            let sy = self.to_screen_y(y);
            let baseline = sy + (line_h * 72 / 100);
            if sy >= self.body_top - line_h && sy < self.body_bottom {
                let mx = x + indent;
                match marker {
                    ListMarker::Bullet => {
                        let glyph = match depth % 3 {
                            0 => "•",
                            1 => "◦",
                            _ => "▪",
                        };
                        self.canvas.draw_text_clipped(
                            self.font,
                            glyph,
                            FontStyle::Bold,
                            px_size,
                            mx + 4,
                            baseline,
                            text_x,
                            self.theme.accent,
                        );
                    }
                    ListMarker::Ordered(n) => {
                        let label = format!("{n}.");
                        self.canvas.draw_text_clipped(
                            self.font,
                            &label,
                            FontStyle::Bold,
                            px_size * 0.94,
                            mx,
                            baseline,
                            text_x,
                            self.theme.accent,
                        );
                    }
                    ListMarker::Task(checked) => {
                        let box_s = 13;
                        let bx = mx + 2;
                        let by = sy + (line_h - box_s) / 2;
                        if checked {
                            self.canvas.fill_rounded_rect(
                                bx,
                                by,
                                box_s,
                                box_s,
                                3,
                                self.theme.success,
                                235,
                            );
                            self.canvas.draw_text_clipped(
                                self.font,
                                "✓",
                                FontStyle::Bold,
                                11.0,
                                bx + 2,
                                by + box_s - 2,
                                bx + box_s,
                                self.theme.bg,
                            );
                        } else {
                            self.canvas.stroke_rounded_rect(
                                bx,
                                by,
                                box_s,
                                box_s,
                                3,
                                self.theme.fg_muted,
                                210,
                            );
                        }
                    }
                }
            }
        }

        let lines = wrap_spans(self.font, spans, px_size, text_w);
        let mut cy = y;
        for line in &lines {
            let base_col = if matches!(marker, ListMarker::Task(true)) {
                self.theme.fg_muted
            } else {
                self.theme.fg
            };
            self.draw_wrapped_line(line, text_x, cy, line_h, px_size, base_col);
            cy += line_h;
        }
        cy + 5
    }

    fn draw_code_block(
        &mut self,
        code_idx: usize,
        lang: Option<&str>,
        code: &str,
        x: i32,
        max_w: i32,
        y: i32,
    ) -> i32 {
        let code_size = (self.base_size * 0.92).clamp(11.5, 20.0);
        let line_h = (code_size * 1.46).round() as i32;
        let header_h = 28;
        let pad_x = 14;
        let pad_y = 10;

        let code_lines: Vec<&str> = if code.is_empty() {
            vec![""]
        } else {
            code.split('\n').collect()
        };
        let total_h = header_h + pad_y * 2 + (code_lines.len() as i32) * line_h;

        // Register search matches inside code lines even when scrolled off-screen.
        let mut line_matches: Vec<Vec<(usize, usize, usize)>> = Vec::with_capacity(code_lines.len());
        if !self.search_query_lower.is_empty() {
            for (li, line) in code_lines.iter().enumerate() {
                let mut found = Vec::new();
                let line_y = y + header_h + pad_y + (li as i32) * line_h;
                for (start, end) in find_ci_matches(line, &self.search_query_lower) {
                    let idx = self.match_counter;
                    self.match_counter += 1;
                    self.hit_zones.md_match_ys.push(line_y);
                    found.push((start, end, idx));
                }
                line_matches.push(found);
            }
        }

        if self.is_band_visible(y, total_h) {
            let sy = self.to_screen_y(y);
            // Card container
            self.canvas
                .fill_rounded_rect(x, sy, max_w, total_h, 8, self.theme.surface, 255);
            self.canvas
                .stroke_rounded_rect(x, sy, max_w, total_h, 8, self.theme.border, 210);

            // Header bar
            self.canvas.fill_rounded_rect(
                x + 1,
                sy + 1,
                max_w - 2,
                header_h,
                7,
                self.theme.surface_alt,
                220,
            );
            self.canvas.fill_rect_alpha(
                x + 1,
                sy + header_h,
                max_w - 2,
                1,
                self.theme.border,
                180,
            );

            let label = lang.unwrap_or("code");
            self.canvas.draw_text_clipped(
                self.font,
                label,
                FontStyle::Bold,
                11.5,
                x + pad_x,
                sy + 19,
                x + max_w - 76,
                self.theme.fg_muted,
            );

            // Copy button
            let copy_w = 54;
            let copy_h = 20;
            let copy_x = x + max_w - copy_w - 8;
            let copy_y = sy + (header_h - copy_h) / 2;
            let copy_rect = Rect {
                x: copy_x,
                y: copy_y,
                w: copy_w,
                h: copy_h,
            };
            self.canvas
                .fill_rounded_rect(copy_x, copy_y, copy_w, copy_h, 4, self.theme.surface, 235);
            self.canvas.stroke_rounded_rect(
                copy_x,
                copy_y,
                copy_w,
                copy_h,
                4,
                self.theme.border,
                190,
            );
            let tw = self.font.measure_text("Copy", 11.0);
            self.canvas.draw_text_clipped(
                self.font,
                "Copy",
                FontStyle::Regular,
                11.0,
                copy_x + (copy_w - tw) / 2,
                copy_y + 14,
                copy_x + copy_w - 2,
                self.theme.fg,
            );
            if copy_y + copy_h > self.body_top && copy_y < self.body_bottom {
                self.hit_zones.md_copy_btns.push((code_idx, copy_rect));
            }

            // Code lines
            let text_max_x = x + max_w - pad_x;
            for (li, line) in code_lines.iter().enumerate() {
                let ly = sy + header_h + pad_y + (li as i32) * line_h;
                if ly + line_h <= self.body_top || ly >= self.body_bottom {
                    continue;
                }
                if let Some(matches) = line_matches.get(li) {
                    for &(start, end, m_idx) in matches {
                        let prefix_w = self.font.measure_text(&line[..start], code_size);
                        let match_w = self.font.measure_text(&line[start..end], code_size).max(4);
                        let hx = x + pad_x + prefix_w;
                        if hx < text_max_x {
                            let hw = match_w.min(text_max_x - hx);
                            let col = if m_idx == self.search_current {
                                self.theme.accent
                            } else {
                                self.theme.warning
                            };
                            self.canvas
                                .fill_rounded_rect(hx - 1, ly + 1, hw + 2, line_h - 2, 3, col, 110);
                        }
                    }
                }
                let baseline = ly + (line_h * 72 / 100);
                self.canvas.draw_text_clipped(
                    self.font,
                    line,
                    FontStyle::Regular,
                    code_size,
                    x + pad_x,
                    baseline,
                    text_max_x,
                    self.theme.fg,
                );
            }
        }

        y + total_h + 12
    }

    fn draw_blockquote(&mut self, blocks: &[MdBlock], x: i32, max_w: i32, y: i32) -> i32 {
        let start_y = y + 2;
        let inner_x = x + 16;
        let inner_w = (max_w - 20).max(120);
        let end_y = self.draw_blocks(blocks, inner_x, inner_w, start_y);
        let bar_h = (end_y - start_y - 6).max(16);

        if self.is_band_visible(start_y, bar_h) {
            let sy = self.to_screen_y(start_y);
            let top = sy.max(self.body_top);
            let bot = (sy + bar_h).min(self.body_bottom);
            if bot > top {
                self.canvas
                    .fill_rounded_rect(x + 2, top, 3, bot - top, 2, self.theme.accent, 210);
            }
        }

        end_y + 4
    }

    fn draw_rule(&mut self, x: i32, max_w: i32, y: i32) -> i32 {
        let mid_y = y + 10;
        if self.is_band_visible(mid_y, 2) {
            let sy = self.to_screen_y(mid_y);
            if sy >= self.body_top && sy < self.body_bottom {
                self.canvas
                    .fill_rect_alpha(x, sy, max_w, 1, self.theme.border, 220);
            }
        }
        y + 22
    }

    fn draw_table(
        &mut self,
        headers: &[Vec<MdSpan>],
        rows: &[Vec<Vec<MdSpan>>],
        x: i32,
        max_w: i32,
        y: i32,
    ) -> i32 {
        let num_cols = headers
            .len()
            .max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
        if num_cols == 0 {
            return y;
        }
        let cell_size = (self.base_size * 0.92).clamp(11.5, 19.0);
        let row_h = (cell_size * 1.95).round() as i32;
        let col_w = (max_w / num_cols as i32).max(60);
        let table_w = (col_w * num_cols as i32).min(max_w);
        let has_header = !headers.is_empty();
        let total_rows = (if has_header { 1 } else { 0 }) + rows.len();
        let total_h = (total_rows as i32) * row_h;

        if self.is_band_visible(y, total_h) {
            let sy = self.to_screen_y(y);
            self.canvas
                .fill_rounded_rect(x, sy, table_w, total_h, 6, self.theme.surface, 235);
            self.canvas
                .stroke_rounded_rect(x, sy, table_w, total_h, 6, self.theme.border, 200);

            let mut cur_row_y = sy;
            if has_header {
                self.canvas.fill_rounded_rect(
                    x + 1,
                    cur_row_y + 1,
                    table_w - 2,
                    row_h - 1,
                    5,
                    self.theme.surface_alt,
                    235,
                );
                for (ci, cell) in headers.iter().enumerate() {
                    let cx = x + (ci as i32) * col_w + 10;
                    let text = crate::markdown::plain_text_of_spans(cell);
                    self.canvas.draw_text_clipped(
                        self.font,
                        &text,
                        FontStyle::Bold,
                        cell_size,
                        cx,
                        cur_row_y + (row_h * 66 / 100),
                        x + ((ci + 1) as i32) * col_w - 8,
                        self.theme.fg,
                    );
                }
                cur_row_y += row_h;
            }

            for (ri, row) in rows.iter().enumerate() {
                if ri % 2 == 1 {
                    self.canvas.fill_rect_alpha(
                        x + 1,
                        cur_row_y,
                        table_w - 2,
                        row_h,
                        self.theme.surface_alt,
                        75,
                    );
                }
                self.canvas.fill_rect_alpha(
                    x + 1,
                    cur_row_y,
                    table_w - 2,
                    1,
                    self.theme.border,
                    150,
                );
                for (ci, cell) in row.iter().enumerate().take(num_cols) {
                    let cx = x + (ci as i32) * col_w + 10;
                    let text = crate::markdown::plain_text_of_spans(cell);
                    self.canvas.draw_text_clipped(
                        self.font,
                        &text,
                        FontStyle::Regular,
                        cell_size,
                        cx,
                        cur_row_y + (row_h * 66 / 100),
                        x + ((ci + 1) as i32) * col_w - 8,
                        self.theme.fg,
                    );
                }
                cur_row_y += row_h;
            }
        }

        y + total_h + 14
    }

    fn draw_wrapped_line(
        &mut self,
        runs: &[RenderRun],
        x: i32,
        content_y: i32,
        line_h: i32,
        px_size: f32,
        default_color: Rgb,
    ) {
        // Track search matches across every line (even off-screen) so match count & jump work.
        let mut run_matches: Vec<Vec<(usize, usize, usize)>> = Vec::new();
        if !self.search_query_lower.is_empty() {
            run_matches.reserve(runs.len());
            for run in runs {
                let mut found = Vec::new();
                for (start, end) in find_ci_matches(&run.text, &self.search_query_lower) {
                    let idx = self.match_counter;
                    self.match_counter += 1;
                    self.hit_zones.md_match_ys.push(content_y);
                    found.push((start, end, idx));
                }
                run_matches.push(found);
            }
        }

        if !self.is_band_visible(content_y, line_h) {
            return;
        }
        let sy = self.to_screen_y(content_y);
        let baseline = sy + (line_h * 72 / 100);
        let mut cx = x;

        for (ri, run) in runs.iter().enumerate() {
            let is_hovered_link = run
                .link
                .as_deref()
                .is_some_and(|l| self.hovered_link == Some(l));
            let color = if run.link.is_some() {
                if is_hovered_link {
                    self.theme.accent
                } else {
                    self.theme.info
                }
            } else if run.code {
                self.theme.warning
            } else if run.strikethrough {
                self.theme.fg_muted
            } else {
                default_color
            };

            let draw_size = if run.code {
                (px_size * 0.90).max(11.0)
            } else {
                px_size
            };

            let run_start_x = cx;
            if run.code {
                let pill_h = (line_h - 4).max(14);
                let pill_y = sy + (line_h - pill_h) / 2;
                self.canvas.fill_rounded_rect(
                    cx,
                    pill_y,
                    run.width,
                    pill_h,
                    4,
                    self.theme.surface_alt,
                    220,
                );
                self.canvas.stroke_rounded_rect(
                    cx,
                    pill_y,
                    run.width,
                    pill_h,
                    4,
                    self.theme.border,
                    140,
                );
                cx += CODE_PILL_PAD_X;
            }

            if let Some(matches) = run_matches.get(ri) {
                for &(start, end, m_idx) in matches {
                    let prefix_w =
                        self.font
                            .measure_text_styled(&run.text[..start], run.style, draw_size);
                    let match_w = self
                        .font
                        .measure_text_styled(&run.text[start..end], run.style, draw_size)
                        .max(4);
                    let col = if m_idx == self.search_current {
                        self.theme.accent
                    } else {
                        self.theme.warning
                    };
                    self.canvas.fill_rounded_rect(
                        cx + prefix_w - 1,
                        sy + 2,
                        match_w + 2,
                        line_h - 4,
                        3,
                        col,
                        120,
                    );
                }
            }

            self.canvas.draw_text_clipped(
                self.font,
                &run.text,
                run.style,
                draw_size,
                cx,
                baseline,
                run_start_x + run.width + 4,
                color,
            );

            if run.link.is_some() {
                let ul_y = baseline + 2;
                if ul_y >= self.body_top && ul_y < self.body_bottom {
                    let alpha = if is_hovered_link { 245 } else { 145 };
                    self.canvas
                        .fill_rect_alpha(run_start_x, ul_y, run.width, 1, color, alpha);
                }
                if sy + line_h > self.body_top && sy < self.body_bottom {
                    if let Some(ref dest) = run.link {
                        self.hit_zones.md_links.push((
                            dest.clone(),
                            Rect {
                                x: run_start_x,
                                y: sy.max(self.body_top),
                                w: run.width,
                                h: (sy + line_h).min(self.body_bottom) - sy.max(self.body_top),
                            },
                        ));
                    }
                }
            }

            if run.strikethrough {
                let mid_y = sy + line_h / 2;
                if mid_y >= self.body_top && mid_y < self.body_bottom {
                    self.canvas
                        .fill_rect_alpha(run_start_x, mid_y, run.width, 1, color, 200);
                }
            }

            cx = run_start_x + run.width;
        }
    }
}

fn span_style(s: &MdSpan) -> FontStyle {
    match (s.bold, s.italic) {
        (true, true) => FontStyle::BoldItalic,
        (true, false) => FontStyle::Bold,
        (false, true) => FontStyle::Italic,
        (false, false) => FontStyle::Regular,
    }
}

fn wrap_spans(
    font: &mut FontEngine,
    spans: &[MdSpan],
    px_size: f32,
    max_w: i32,
) -> Vec<Vec<RenderRun>> {
    let mut lines: Vec<Vec<RenderRun>> = vec![Vec::new()];
    let mut line_w = 0i32;

    for span in spans {
        let style = if span.code {
            FontStyle::Regular
        } else {
            span_style(span)
        };
        let draw_size = if span.code {
            (px_size * 0.90).max(11.0)
        } else {
            px_size
        };

        if span.code {
            let text_w = font.measure_text_styled(&span.text, style, draw_size);
            let pill_w = text_w + CODE_PILL_PAD_X * 2;
            if line_w > 0 && line_w + pill_w > max_w {
                lines.push(Vec::new());
                line_w = 0;
            }
            lines.last_mut().unwrap().push(RenderRun {
                text: span.text.clone(),
                style,
                code: true,
                strikethrough: span.strikethrough,
                link: span.link.clone(),
                width: pill_w,
            });
            line_w += pill_w;
            continue;
        }

        // Split on explicit newlines first, then on whitespace-preserving tokens.
        for (part_idx, part) in span.text.split('\n').enumerate() {
            if part_idx > 0 {
                lines.push(Vec::new());
                line_w = 0;
            }
            let mut token = String::new();
            let mut chars = part.chars().peekable();
            while let Some(ch) = chars.next() {
                token.push(ch);
                let boundary = ch.is_whitespace()
                    || chars.peek().is_none_or(|next| next.is_whitespace() != ch.is_whitespace());
                if !boundary {
                    continue;
                }
                let tok = std::mem::take(&mut token);
                let is_ws = tok.chars().all(char::is_whitespace);
                let w = font.measure_text_styled(&tok, style, draw_size);

                if line_w > 0 && line_w + w > max_w && !is_ws {
                    lines.push(Vec::new());
                    line_w = 0;
                }
                if line_w == 0 && is_ws {
                    continue;
                }

                // Merge with previous run on the same line if styles match.
                let cur_line = lines.last_mut().unwrap();
                if let Some(last) = cur_line.last_mut() {
                    if !last.code
                        && last.style == style
                        && last.strikethrough == span.strikethrough
                        && last.link == span.link
                    {
                        last.text.push_str(&tok);
                        last.width += w;
                        line_w += w;
                        continue;
                    }
                }
                cur_line.push(RenderRun {
                    text: tok,
                    style,
                    code: false,
                    strikethrough: span.strikethrough,
                    link: span.link.clone(),
                    width: w,
                });
                line_w += w;
            }
        }
    }

    if lines.len() > 1 && lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    lines
}

fn find_ci_matches(haystack: &str, needle_lower: &str) -> Vec<(usize, usize)> {
    if needle_lower.is_empty() || haystack.is_empty() {
        return Vec::new();
    }
    let hay_lower = haystack.to_lowercase();
    // Only use byte indices directly when lowercasing preserves byte length.
    if hay_lower.len() != haystack.len() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0;
    while let Some(rel) = hay_lower[start..].find(needle_lower) {
        let abs = start + rel;
        let end = abs + needle_lower.len();
        if haystack.is_char_boundary(abs) && haystack.is_char_boundary(end) {
            out.push((abs, end));
        }
        start = end.max(abs + 1);
    }
    out
}

#[allow(clippy::too_many_arguments)]
pub fn render_markdown_view(
    canvas: &mut Canvas<'_>,
    width: usize,
    height: usize,
    cfg: &Config,
    theme: &Theme,
    font: &mut FontEngine,
    state: &MarkdownViewState<'_>,
    hit_zones: &mut TabBarHitZones,
) {
    let top = top_reserved(cfg) as i32;
    let bottom = if cfg.show_status_bar {
        (height as i32 - STATUS_BAR_H as i32).max(top)
    } else {
        height as i32
    };
    let win_w = width as i32;

    let tabs_h = if state.docs.len() > 1 { DOC_TABS_H } else { 0 };
    let search_h = if state.search_open { SEARCH_BAR_H } else { 0 };
    let body_top = top + HEADER_H + tabs_h + search_h;
    let viewport_h = (bottom - body_top).max(1);

    hit_zones.md_viewport_h = viewport_h;
    hit_zones.md_body_area = Some(Rect {
        x: 0,
        y: body_top,
        w: win_w,
        h: viewport_h,
    });

    // Clear full view area
    canvas.fill_rect(0, top, win_w, bottom - top, theme.bg);

    // Centered reading column
    let col_w = (win_w - 64).clamp(320, 860);
    let col_x = (win_w - col_w) / 2;

    let content_h = if let Some(err) = state.error {
        let sy = body_top + 32;
        canvas.draw_text_clipped(
            font,
            err,
            FontStyle::Bold,
            14.0,
            col_x,
            sy,
            col_x + col_w,
            theme.danger,
        );
        80
    } else {
        let mut ctx = PaintCtx {
            canvas,
            theme,
            font,
            hit_zones,
            body_top,
            body_bottom: bottom,
            scroll: state.scroll,
            base_size: cfg.font_size.clamp(13.0, 22.0),
            search_query_lower: if state.search_open {
                state.search_input.to_lowercase()
            } else {
                String::new()
            },
            search_current: state.search_current,
            hovered_link: state.hovered_link,
            code_block_idx: 0,
            match_counter: 0,
        };
        let end_y = ctx.draw_blocks(&state.doc.blocks, col_x, col_w, 20);
        end_y + 40
    };
    hit_zones.md_content_h = content_h;

    // Subtle vertical scrollbar
    if content_h > viewport_h {
        let track_h = viewport_h - 16;
        let thumb_h = ((viewport_h as f32 / content_h as f32) * track_h as f32)
            .round()
            .clamp(28.0, track_h as f32) as i32;
        let max_scroll = (content_h - viewport_h).max(1) as f32;
        let ratio = (state.scroll as f32 / max_scroll).clamp(0.0, 1.0);
        let thumb_y = body_top + 8 + ((track_h - thumb_h) as f32 * ratio).round() as i32;
        canvas.fill_rounded_rect(win_w - 10, thumb_y, 5, thumb_h, 3, theme.fg_muted, 110);
    }

    // Header bar (drawn after body so scrolled content never overlaps chrome)
    canvas.fill_rect(0, top, win_w, HEADER_H, theme.surface);
    canvas.fill_rect_alpha(0, top + HEADER_H - 1, win_w, 1, theme.border, 220);

    let mut left_x = 16;
    if state.can_go_back {
        let btn_w = 28;
        let btn_h = 26;
        let by = top + (HEADER_H - btn_h) / 2;
        let rect = Rect {
            x: left_x,
            y: by,
            w: btn_w,
            h: btn_h,
        };
        canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 5, theme.surface_alt, 220);
        canvas.draw_text_clipped(
            font,
            "←",
            FontStyle::Bold,
            13.0,
            rect.x + 8,
            rect.y + 18,
            rect.x + rect.w,
            theme.fg,
        );
        hit_zones.md_back_btn = Some(rect);
        left_x += btn_w + 10;
    }

    // Action buttons on right side of header
    let mut right_x = win_w - 14;
    let btn_h = 26;
    let btn_y = top + (HEADER_H - btn_h) / 2;

    let close_rect = draw_header_pill(canvas, font, theme, right_x, btn_y, btn_h, "× Close");
    right_x = close_rect.x - 8;
    hit_zones.md_close_btn = Some(close_rect);

    let open_rect = draw_header_pill(canvas, font, theme, right_x, btn_y, btn_h, "Open");
    right_x = open_rect.x - 8;
    hit_zones.md_open_ext_btn = Some(open_rect);

    let reload_rect = draw_header_pill(canvas, font, theme, right_x, btn_y, btn_h, "Reload");
    right_x = reload_rect.x - 8;
    hit_zones.md_reload_btn = Some(reload_rect);

    let find_rect = draw_header_pill(canvas, font, theme, right_x, btn_y, btn_h, "Find");
    right_x = find_rect.x - 14;
    hit_zones.md_search_btn = Some(find_rect);

    // Title + path on the left
    let title_w = font.measure_text_styled(state.title, FontStyle::Bold, 14.0);
    canvas.draw_text_clipped(
        font,
        state.title,
        FontStyle::Bold,
        14.0,
        left_x,
        top + 27,
        right_x,
        theme.fg,
    );
    let path_x = left_x + title_w + 12;
    if path_x + 40 < right_x {
        canvas.draw_text_clipped(
            font,
            state.path_display,
            FontStyle::Regular,
            12.0,
            path_x,
            top + 27,
            right_x,
            theme.fg_muted,
        );
    }

    // Optional mini-tab strip when multiple Markdown files are open
    if state.docs.len() > 1 {
        let strip_y = top + HEADER_H;
        canvas.fill_rect(0, strip_y, win_w, DOC_TABS_H, theme.surface_alt);
        canvas.fill_rect_alpha(0, strip_y + DOC_TABS_H - 1, win_w, 1, theme.border, 190);
        let mut tx = 12;
        for (idx, (title, is_active)) in state.docs.iter().enumerate() {
            let tw = font.measure_text(title, 12.0).clamp(48, 180) + 34;
            if tx + tw > win_w - 12 {
                break;
            }
            let tab_rect = Rect {
                x: tx,
                y: strip_y + 3,
                w: tw,
                h: DOC_TABS_H - 6,
            };
            let bg = if *is_active {
                theme.bg
            } else {
                theme.surface
            };
            canvas.fill_rounded_rect(tab_rect.x, tab_rect.y, tab_rect.w, tab_rect.h, 5, bg, 255);
            if *is_active {
                canvas.stroke_rounded_rect(
                    tab_rect.x,
                    tab_rect.y,
                    tab_rect.w,
                    tab_rect.h,
                    5,
                    theme.accent,
                    180,
                );
            }
            let fg = if *is_active {
                theme.fg
            } else {
                theme.fg_muted
            };
            canvas.draw_text_clipped(
                font,
                title,
                if *is_active {
                    FontStyle::Bold
                } else {
                    FontStyle::Regular
                },
                12.0,
                tab_rect.x + 8,
                tab_rect.y + 17,
                tab_rect.x + tab_rect.w - 22,
                fg,
            );
            let close_r = Rect {
                x: tab_rect.x + tab_rect.w - 20,
                y: tab_rect.y + 3,
                w: 16,
                h: 18,
            };
            canvas.draw_text_clipped(
                font,
                "×",
                FontStyle::Regular,
                12.0,
                close_r.x + 4,
                close_r.y + 14,
                close_r.x + close_r.w,
                theme.fg_muted,
            );
            hit_zones.md_doc_tabs.push((idx, tab_rect, close_r));
            tx += tw + 6;
        }
    }

    // Optional in-viewer search bar
    if state.search_open {
        let sb_y = top + HEADER_H + tabs_h;
        canvas.fill_rect(0, sb_y, win_w, SEARCH_BAR_H, theme.surface);
        canvas.fill_rect_alpha(0, sb_y + SEARCH_BAR_H - 1, win_w, 1, theme.border, 210);

        let field_x = col_x;
        let field_w = (col_w - 190).max(160);
        let field_y = sb_y + 6;
        let field_h = SEARCH_BAR_H - 12;
        canvas.fill_rounded_rect(field_x, field_y, field_w, field_h, 5, theme.bg, 255);
        canvas.stroke_rounded_rect(field_x, field_y, field_w, field_h, 5, theme.accent, 210);

        let text_x = field_x + 10;
        let baseline = field_y + 18;
        if state.search_input.is_empty() {
            canvas.draw_text_clipped(
                font,
                "Search in document…",
                FontStyle::Regular,
                12.5,
                text_x,
                baseline,
                field_x + field_w - 8,
                theme.fg_muted,
            );
        } else {
            canvas.draw_text_clipped(
                font,
                state.search_input,
                FontStyle::Regular,
                12.5,
                text_x,
                baseline,
                field_x + field_w - 8,
                theme.fg,
            );
        }
        if state.cursor_blink_on {
            let prefix: String = state.search_input.chars().take(state.search_cursor).collect();
            let cx = text_x + font.measure_text(&prefix, 12.5);
            if cx < field_x + field_w - 6 {
                canvas.fill_rect(cx, field_y + 5, 2, field_h - 10, theme.cursor);
            }
        }

        let total = hit_zones.md_match_ys.len();
        let count_str = if state.search_input.is_empty() {
            String::new()
        } else if total == 0 {
            "0 matches".to_string()
        } else {
            format!("{} / {}", (state.search_current + 1).min(total), total)
        };
        let count_x = field_x + field_w + 12;
        canvas.draw_text_clipped(
            font,
            &count_str,
            FontStyle::Regular,
            12.0,
            count_x,
            baseline,
            count_x + 80,
            if total == 0 && !state.search_input.is_empty() {
                theme.danger
            } else {
                theme.fg_muted
            },
        );

        let btn_x = count_x + 84;
        let prev_r = Rect {
            x: btn_x,
            y: field_y,
            w: 26,
            h: field_h,
        };
        let next_r = Rect {
            x: btn_x + 30,
            y: field_y,
            w: 26,
            h: field_h,
        };
        let close_r = Rect {
            x: btn_x + 62,
            y: field_y,
            w: 26,
            h: field_h,
        };
        for (rect, label) in [(prev_r, "↑"), (next_r, "↓"), (close_r, "×")] {
            canvas.fill_rounded_rect(rect.x, rect.y, rect.w, rect.h, 4, theme.surface_alt, 220);
            canvas.draw_text_clipped(
                font,
                label,
                FontStyle::Bold,
                12.0,
                rect.x + 8,
                baseline,
                rect.x + rect.w,
                theme.fg,
            );
        }
        hit_zones.md_search_prev_btn = Some(prev_r);
        hit_zones.md_search_next_btn = Some(next_r);
        hit_zones.md_search_close_btn = Some(close_r);
    }
}

fn draw_header_pill(
    canvas: &mut Canvas<'_>,
    font: &mut FontEngine,
    theme: &Theme,
    right_edge: i32,
    y: i32,
    h: i32,
    label: &str,
) -> Rect {
    let tw = font.measure_text(label, 12.0);
    let w = tw + 18;
    let x = right_edge - w;
    let rect = Rect { x, y, w, h };
    canvas.fill_rounded_rect(x, y, w, h, 5, theme.surface_alt, 220);
    canvas.stroke_rounded_rect(x, y, w, h, 5, theme.border, 170);
    canvas.draw_text_clipped(
        font,
        label,
        FontStyle::Regular,
        12.0,
        x + 9,
        y + 18,
        x + w - 4,
        theme.fg,
    );
    rect
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::parse_markdown;

    #[test]
    fn renders_markdown_and_populates_hit_zones_and_search_matches() {
        let md = "# Spec\n\nSee [Guide](https://example.com) and `inline`.\n\n```rust\nlet spec = 42;\n```\n\n- [x] Done\n- [ ] Todo\n\n> Quoted spec\n\n| A | B |\n|---|---|\n| 1 | 2 |\n";
        let doc = parse_markdown(md);
        let cfg = Config::default();
        let theme = Theme::catppuccin_mocha();
        let mut font = FontEngine::new(None, cfg.font_size, cfg.line_height).expect("font");
        let w = 960usize;
        let h = 640usize;
        let mut buf = vec![0u32; w * h];
        let mut canvas = Canvas::new(&mut buf, w, h);
        let mut zones = TabBarHitZones::empty();

        let state = MarkdownViewState {
            title: "spec.md",
            path_display: "~/docs/spec.md",
            docs: vec![("spec.md", true)],
            doc: &doc,
            error: None,
            scroll: 0,
            can_go_back: false,
            search_open: true,
            search_input: "spec",
            search_cursor: 4,
            search_current: 0,
            hovered_link: None,
            cursor_blink_on: true,
        };

        render_markdown_view(&mut canvas, w, h, &cfg, &theme, &mut font, &state, &mut zones);

        assert!(zones.md_content_h > 100);
        assert_eq!(zones.md_copy_btns.len(), 1);
        assert_eq!(zones.md_links.len(), 1);
        assert_eq!(zones.md_links[0].0, "https://example.com");
        assert_eq!(zones.md_match_ys.len(), 3); // Heading "Spec", code "spec", quote "spec"
        assert!(zones.md_close_btn.is_some());
        assert!(zones.md_reload_btn.is_some());
        assert!(zones.md_open_ext_btn.is_some());
    }
}
