//! Software framebuffer canvas and geometric primitives.

use crate::config::{Rgb, Theme};
use crate::ui::font::{FontEngine, FontStyle};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        let x = px as i32;
        let y = py as i32;
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// The five icon-only utility buttons at the top right of the tab bar.
pub struct Canvas<'a> {
    buf: &'a mut [u32],
    w: usize,
    h: usize,
    scale: f32,
}

impl<'a> Canvas<'a> {
    pub fn new(buf: &'a mut [u32], w: usize, h: usize) -> Self {
        Self::new_scaled(buf, w, h, 1.0)
    }

    pub fn new_scaled(buf: &'a mut [u32], phys_w: usize, phys_h: usize, scale: f32) -> Self {
        let safe_h = if phys_w > 0 {
            phys_h.min(buf.len() / phys_w)
        } else {
            0
        };
        Self {
            buf,
            w: phys_w,
            h: safe_h,
            scale: scale.clamp(0.5, 4.0),
        }
    }

    #[inline]
    fn s(&self, v: i32) -> i32 {
        (v as f32 * self.scale).round() as i32
    }

    #[inline]
    fn sf(&self, v: f32) -> f32 {
        v * self.scale
    }

    #[inline]
    fn rect_to_phys(&self, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let px0 = self.s(x);
        let py0 = self.s(y);
        let px1 = self.s(x + w).max(px0 + 1);
        let py1 = self.s(y + h).max(py0 + 1);
        (px0, py0, px1, py1)
    }

    pub fn clear(&mut self, color: Rgb) {
        self.buf.fill(color.to_u32());
    }

    #[inline]
    fn blend_pixel(&mut self, x: i32, y: i32, color: Rgb, alpha: u8) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 || alpha == 0 {
            return;
        }
        let idx = (y as usize) * self.w + (x as usize);
        if alpha == 255 {
            self.buf[idx] = color.to_u32();
            return;
        }
        let dst = self.buf[idx];
        let bg = Rgb::new(
            ((dst >> 16) & 0xFF) as u8,
            ((dst >> 8) & 0xFF) as u8,
            (dst & 0xFF) as u8,
        );
        self.buf[idx] = bg.blend(color, alpha).to_u32();
    }

    fn fill_rect_phys(&mut self, px0: i32, py0: i32, px1: i32, py1: i32, color: Rgb, alpha: u8) {
        if px1 <= px0 || py1 <= py0 || alpha == 0 {
            return;
        }
        let x0 = px0.max(0) as usize;
        let y0 = py0.max(0) as usize;
        let x1 = px1.min(self.w as i32).max(0) as usize;
        let y1 = py1.min(self.h as i32).max(0) as usize;
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        if alpha == 255 {
            let c = color.to_u32();
            for row in y0..y1 {
                let start = row * self.w + x0;
                self.buf[start..start + (x1 - x0)].fill(c);
            }
        } else {
            for row in y0..y1 {
                for col in x0..x1 {
                    let idx = row * self.w + col;
                    let dst = self.buf[idx];
                    let bg = Rgb::new(
                        ((dst >> 16) & 0xFF) as u8,
                        ((dst >> 8) & 0xFF) as u8,
                        (dst & 0xFF) as u8,
                    );
                    self.buf[idx] = bg.blend(color, alpha).to_u32();
                }
            }
        }
    }

    pub fn fill_rect(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb) {
        self.fill_rect_alpha(x, y, w, h, color, 255);
    }

    pub fn fill_rect_alpha(&mut self, x: i32, y: i32, w: i32, h: i32, color: Rgb, alpha: u8) {
        if w <= 0 || h <= 0 || alpha == 0 {
            return;
        }
        let (px0, py0, px1, py1) = self.rect_to_phys(x, y, w, h);
        self.fill_rect_phys(px0, py0, px1, py1, color, alpha);
    }

    pub fn fill_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: Rgb,
        alpha: u8,
    ) {
        if w <= 0 || h <= 0 || alpha == 0 {
            return;
        }
        let (px, py, px1, py1) = self.rect_to_phys(x, y, w, h);
        let pw = px1 - px;
        let ph = py1 - py;
        let r = self.s(radius).min(pw / 2).min(ph / 2).max(0);
        if r == 0 {
            self.fill_rect_phys(px, py, px1, py1, color, alpha);
            return;
        }

        // Fast middle body
        self.fill_rect_phys(px, py + r, px1, py1 - r, color, alpha);
        self.fill_rect_phys(px + r, py, px1 - r, py + r, color, alpha);
        self.fill_rect_phys(px + r, py1 - r, px1 - r, py1, color, alpha);

        // Anti-aliased 4 corners
        let rf = r as f32;
        for dy in 0..r {
            for dx in 0..r {
                let cx = rf - dx as f32 - 0.5;
                let cy = rf - dy as f32 - 0.5;
                let dist = (cx * cx + cy * cy).sqrt();
                let cov = (rf - dist + 0.5).clamp(0.0, 1.0);
                if cov <= 0.0 {
                    continue;
                }
                let a = ((alpha as f32) * cov).round() as u8;
                // Top-left
                self.blend_pixel(px + dx, py + dy, color, a);
                // Top-right
                self.blend_pixel(px + pw - 1 - dx, py + dy, color, a);
                // Bottom-left
                self.blend_pixel(px + dx, py + ph - 1 - dy, color, a);
                // Bottom-right
                self.blend_pixel(px + pw - 1 - dx, py + ph - 1 - dy, color, a);
            }
        }
    }

    pub fn stroke_rounded_rect(
        &mut self,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        radius: i32,
        color: Rgb,
        alpha: u8,
    ) {
        if w <= 2 || h <= 2 || alpha == 0 {
            return;
        }
        let (px, py, px1, py1) = self.rect_to_phys(x, y, w, h);
        let pw = px1 - px;
        let ph = py1 - py;
        let stroke = self.scale.round().max(1.0) as i32;
        let r = self.s(radius).min(pw / 2).min(ph / 2).max(0);
        // Straight edges
        self.fill_rect_phys(px + r, py, px1 - r, py + stroke, color, alpha);
        self.fill_rect_phys(px + r, py1 - stroke, px1 - r, py1, color, alpha);
        self.fill_rect_phys(px, py + r, px + stroke, py1 - r, color, alpha);
        self.fill_rect_phys(px1 - stroke, py + r, px1, py1 - r, color, alpha);

        // Corner arcs
        let rf = r as f32;
        let half_s = stroke as f32 * 0.5;
        let mid_r = rf - half_s;
        for dy in 0..r {
            for dx in 0..r {
                let cx = rf - dx as f32 - 0.5;
                let cy = rf - dy as f32 - 0.5;
                let dist = (cx * cx + cy * cy).sqrt();
                let ring = (half_s + 0.5 - (dist - mid_r).abs()).clamp(0.0, 1.0);
                if ring <= 0.05 {
                    continue;
                }
                let a = ((alpha as f32) * ring).round() as u8;
                self.blend_pixel(px + dx, py + dy, color, a);
                self.blend_pixel(px + pw - 1 - dx, py + dy, color, a);
                self.blend_pixel(px + dx, py + ph - 1 - dy, color, a);
                self.blend_pixel(px + pw - 1 - dx, py + ph - 1 - dy, color, a);
            }
        }
    }

    pub fn draw_shadow(&mut self, x: i32, y: i32, w: i32, h: i32, radius: i32) {
        let shadow = Rgb::new(0, 0, 0);
        for (spread, alpha) in [(10, 18), (6, 26), (3, 38)] {
            self.fill_rounded_rect(
                x - spread,
                y - spread / 2 + 4,
                w + spread * 2,
                h + spread * 2,
                radius + spread / 2,
                shadow,
                alpha,
            );
        }
    }

    /// Draws a grid cell character. Block-element and box-drawing characters are
    /// blitted from procedural cell-filling bitmaps (`py` is the row top);
    /// everything else goes through the font at `py + baseline`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_cell_glyph(
        &mut self,
        font: &mut FontEngine,
        ch: char,
        style: FontStyle,
        px: i32,
        py: i32,
        baseline: i32,
        color: Rgb,
        wide: bool,
    ) {
        let (phys_x0, phys_y0, phys_x1, phys_y1) =
            self.rect_to_phys(px, py, font.cell_w as i32, font.cell_h as i32);
        let phys_w = (phys_x1 - phys_x0).max(1) as usize;
        let phys_h = (phys_y1 - phys_y0).max(1) as usize;
        if let Some(bmp) = font.builtin_glyph_sized(ch, phys_w, phys_h) {
            for row in 0..phys_h {
                let y = phys_y0 + row as i32;
                if y < 0 || y >= self.h as i32 {
                    continue;
                }
                for col in 0..phys_w {
                    let cov = bmp[row * phys_w + col];
                    if cov != 0 {
                        self.blend_pixel(phys_x0 + col as i32, y, color, cov);
                    }
                }
            }
            return;
        }
        let size = font.size;
        self.draw_char_cells(font, ch, style, size, px as f32, (py + baseline) as f32, color, wide);
    }

    pub fn draw_char(
        &mut self,
        font: &mut FontEngine,
        ch: char,
        style: FontStyle,
        px_size: f32,
        x: i32,
        baseline_y: i32,
        color: Rgb,
    ) -> i32 {
        self.draw_char_cells(font, ch, style, px_size, x as f32, baseline_y as f32, color, false)
            .round() as i32
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_char_cells(
        &mut self,
        font: &mut FontEngine,
        ch: char,
        style: FontStyle,
        px_size: f32,
        x: f32,
        baseline_y: f32,
        color: Rgb,
        wide: bool,
    ) -> f32 {
        let phys_size = self.sf(px_size);
        if ch == ' ' || ch == '\0' {
            let g = font.rasterize(' ', style, phys_size);
            return g.metrics.advance_width / self.scale;
        }
        let glyph = font.rasterize_in_cells(ch, style, phys_size, wide);
        let gx = self.sf(x).round() as i32 + glyph.metrics.xmin;
        let gy = self.sf(baseline_y).round() as i32 - glyph.metrics.height as i32 - glyph.metrics.ymin;
        let gw = glyph.metrics.width;
        let gh = glyph.metrics.height;
        let adv = glyph.metrics.advance_width / self.scale;

        // Avoid borrow issue by indexing glyph.bitmap directly
        for row in 0..gh {
            let py = gy + row as i32;
            if py < 0 || py >= self.h as i32 {
                continue;
            }
            let row_off = row * gw;
            for col in 0..gw {
                let cov = glyph.bitmap[row_off + col];
                if cov == 0 {
                    continue;
                }
                let px = gx + col as i32;
                if px < 0 || px >= self.w as i32 {
                    continue;
                }
                self.blend_pixel(px, py, color, cov);
            }
        }
        adv
    }

    /// Draws an icon glyph centred on `(cx, cy)`, using the glyph bitmap's own bounds.
    pub fn draw_icon(&mut self, font: &mut FontEngine, ch: char, px_size: f32, cx: i32, cy: i32, color: Rgb) {
        let glyph = font.rasterize_icon(ch, self.sf(px_size));
        let (gw, gh) = (glyph.metrics.width, glyph.metrics.height);
        let x0 = self.s(cx) - gw as i32 / 2;
        let y0 = self.s(cy) - gh as i32 / 2;
        for row in 0..gh {
            let py = y0 + row as i32;
            if py < 0 || py >= self.h as i32 {
                continue;
            }
            for col in 0..gw {
                let cov = glyph.bitmap[row * gw + col];
                let px = x0 + col as i32;
                if cov == 0 || px < 0 || px >= self.w as i32 {
                    continue;
                }
                self.blend_pixel(px, py, color, cov);
            }
        }
    }

    /// Draws a crisp Lucide-style Git Branch icon centred on `(cx, cy)`.
    pub fn draw_git_branch_icon(&mut self, cx: i32, cy: i32, color: Rgb) {
        let left_x = cx - 4;
        let right_x = cx + 4;
        let top_y = cy - 5;
        let bot_y = cy + 5;

        // Vertical stem connecting top-left and bottom-left nodes
        self.fill_rect(left_x - 1, top_y + 2, 2, (bot_y - top_y) - 4, color);

        // Smooth branch curve from top-right node down to left stem
        let p0x = right_x as f32;
        let p0y = (top_y + 2) as f32;
        let p1x = right_x as f32;
        let p1y = (bot_y - 2) as f32;
        let p2x = (left_x + 1) as f32;
        let p2y = (bot_y - 2) as f32;
        let mut prev_x = p0x;
        let mut prev_y = p0y;
        for i in 1..=12 {
            let t = i as f32 / 12.0;
            let inv = 1.0 - t;
            let bx = inv * inv * p0x + 2.0 * inv * t * p1x + t * t * p2x;
            let by = inv * inv * p0y + 2.0 * inv * t * p1y + t * t * p2y;
            self.draw_aa_segment(prev_x, prev_y, bx, by, 0.72, color);
            prev_x = bx;
            prev_y = by;
        }

        // Three branch nodes
        self.draw_aa_ring(left_x as f32, top_y as f32, 2.3, 0.75, color);
        self.draw_aa_ring(left_x as f32, bot_y as f32, 2.3, 0.75, color);
        self.draw_aa_ring(right_x as f32, top_y as f32, 2.3, 0.75, color);
    }

    /// Draws a crisp Lucide-style Key icon centred on `(cx, cy)` for the `.env` Editor tab.
    pub fn draw_env_icon(&mut self, cx: i32, cy: i32, color: Rgb) {
        // Key bow (ring) on the left
        self.draw_aa_ring((cx - 4) as f32, cy as f32, 3.6, 0.7, color);
        // Horizontal shaft extending right from the ring
        let shaft_x = cx;
        let shaft_w = 8;
        self.fill_rect(shaft_x, cy - 1, shaft_w, 2, color);
        // Two key teeth pointing down
        self.fill_rect(cx + 4, cy + 1, 2, 3, color);
        self.fill_rect(cx + 7, cy + 1, 2, 4, color);
    }

    /// Draws a crisp Lucide-style left sidebar panel icon centred on `(cx, cy)`.
    pub fn draw_sidebar_icon(&mut self, cx: i32, cy: i32, color: Rgb, open: bool) {
        let w = 16;
        let h = 14;
        let x = cx - w / 2;
        let y = cy - h / 2;
        self.stroke_rounded_rect(x, y, w, h, 3, color, 235);
        // Vertical sidebar divider inside the box
        let div_x = x + 5;
        self.fill_rect_alpha(div_x, y + 1, 1, h - 2, color, 220);
        if open {
            // Subtle fill inside the left panel to indicate open state
            self.fill_rect_alpha(x + 2, y + 2, 3, h - 4, color, 110);
        }
    }

    fn draw_aa_disc(&mut self, cx: f32, cy: f32, r: f32, color: Rgb) {
        let cx = self.sf(cx);
        let cy = self.sf(cy);
        let r = self.sf(r);
        let min_x = (cx - r - 1.5).floor() as i32;
        let max_x = (cx + r + 1.5).ceil() as i32;
        let min_y = (cy - r - 1.5).floor() as i32;
        let max_y = (cy + r + 1.5).ceil() as i32;
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = (px as f32 - cx).hypot(py as f32 - cy);
                let cov = (r + 0.5 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, (cov * 255.0).round() as u8);
                }
            }
        }
    }

    fn draw_aa_ring(&mut self, cx: f32, cy: f32, r: f32, half_w: f32, color: Rgb) {
        let cx = self.sf(cx);
        let cy = self.sf(cy);
        let r = self.sf(r);
        let half_w = self.sf(half_w);
        let pad = r + half_w + 1.5;
        let min_x = (cx - pad).floor() as i32;
        let max_x = (cx + pad).ceil() as i32;
        let min_y = (cy - pad).floor() as i32;
        let max_y = (cy + pad).ceil() as i32;
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let d = ((px as f32 - cx).hypot(py as f32 - cy) - r).abs();
                let cov = (half_w + 0.6 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, (cov * 255.0).round() as u8);
                }
            }
        }
    }

    fn draw_aa_segment(
        &mut self,
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        half_w: f32,
        color: Rgb,
    ) {
        let x0 = self.sf(x0);
        let y0 = self.sf(y0);
        let x1 = self.sf(x1);
        let y1 = self.sf(y1);
        let half_w = self.sf(half_w);
        let pad = half_w + 1.5;
        let min_x = (x0.min(x1) - pad).floor() as i32;
        let max_x = (x0.max(x1) + pad).ceil() as i32;
        let min_y = (y0.min(y1) - pad).floor() as i32;
        let max_y = (y0.max(y1) + pad).ceil() as i32;
        let vx = x1 - x0;
        let vy = y1 - y0;
        let len_sq = vx * vx + vy * vy;
        for py in min_y..=max_y {
            for px in min_x..=max_x {
                let wx = px as f32 - x0;
                let wy = py as f32 - y0;
                let t = if len_sq > 1e-6 {
                    ((wx * vx + wy * vy) / len_sq).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let dx = wx - t * vx;
                let dy = wy - t * vy;
                let d = dx.hypot(dy);
                let cov = (half_w + 0.6 - d).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend_pixel(px, py, color, (cov * 255.0).round() as u8);
                }
            }
        }
    }

    /// Draws a crisp ~14x14 procedural icon for an AI agent centred on `(cx, cy)`.
    pub fn draw_agent_icon(&mut self, kind: &str, cx: i32, cy: i32, theme: &Theme) {
        let fcx = cx as f32;
        let fcy = cy as f32;

        match kind {
            "Claude" => {
                // Iconic terracotta 8-ray starburst
                let col = Rgb::from_hex(0xD97757);
                for i in 0..8 {
                    let angle = (i as f32) * std::f32::consts::FRAC_PI_4;
                    let len = if i % 2 == 0 { 6.0 } else { 5.2 };
                    let x1 = fcx + angle.cos() * len;
                    let y1 = fcy + angle.sin() * len;
                    self.draw_aa_segment(fcx, fcy, x1, y1, 0.72, col);
                }
                self.draw_aa_disc(fcx, fcy, 1.7, col);
            }
            "Codex" => {
                // OpenAI-inspired 6-petal hexagonal blossom
                let col = Rgb::from_hex(0x10A37F);
                for i in 0..6 {
                    let angle = (i as f32) * (std::f32::consts::PI / 3.0) - std::f32::consts::FRAC_PI_6;
                    let rx = fcx + angle.cos() * 2.55;
                    let ry = fcy + angle.sin() * 2.55;
                    self.draw_aa_ring(rx, ry, 2.45, 0.55, col);
                }
            }
            "Gemini" => {
                // 4-point concave sparkle with blue-to-violet gradient
                let c_start = Rgb::from_hex(0x4285F4);
                let c_end = Rgb::from_hex(0x9B72CB);
                let pcx = self.s(cx);
                let pcy = self.s(cy);
                let r = self.sf(6.5);
                let span = (r + 1.0).ceil() as i32;
                for dy in -span..=span {
                    for dx in -span..=span {
                        let nx = (dx as f32 / r).abs();
                        let ny = (dy as f32 / r).abs();
                        let v = nx.powf(0.62) + ny.powf(0.62);
                        let cov = ((1.0 - v) * 4.5).clamp(0.0, 1.0);
                        if cov > 0.0 {
                            let t = (((dx + dy) as f32 / (2.0 * r)) + 0.5).clamp(0.0, 1.0);
                            let col = c_start.blend(c_end, (t * 255.0).round() as u8);
                            self.blend_pixel(pcx + dx, pcy + dy, col, (cov * 255.0).round() as u8);
                        }
                    }
                }
            }
            "OpenCode" => {
                // Nested geometric square mark
                self.stroke_rounded_rect(cx - 6, cy - 6, 12, 12, 2, theme.fg, 240);
                self.fill_rounded_rect(cx - 3, cy - 3, 6, 6, 1, theme.fg_muted, 210);
            }
            "Antigravity" => {
                // Ascending delta 'A' mark with subtle crossbar
                let col = Rgb::from_hex(0x5B8DEF);
                let accent = Rgb::from_hex(0xA855F7);
                self.draw_aa_segment(fcx - 4.6, fcy + 5.0, fcx, fcy - 5.2, 0.85, col);
                self.draw_aa_segment(fcx, fcy - 5.2, fcx + 4.6, fcy + 5.0, 0.85, col);
                self.draw_aa_segment(fcx - 2.6, fcy + 1.8, fcx + 2.6, fcy + 1.8, 0.7, accent);
            }
            "Aider" => {
                // Terminal prompt ">_"
                let col = theme.success;
                self.draw_aa_segment(fcx - 5.0, fcy - 3.5, fcx - 1.0, fcy, 0.85, col);
                self.draw_aa_segment(fcx - 1.0, fcy, fcx - 5.0, fcy + 3.5, 0.85, col);
                self.draw_aa_segment(fcx + 0.5, fcy + 3.5, fcx + 5.2, fcy + 3.5, 0.85, col);
            }
            "Amp" => {
                // Lightning bolt
                let col = Rgb::from_hex(0xF59E0B);
                self.draw_aa_segment(fcx + 1.5, fcy - 5.5, fcx - 3.0, fcy + 0.3, 0.9, col);
                self.draw_aa_segment(fcx - 3.0, fcy + 0.3, fcx + 2.5, fcy + 0.3, 0.8, col);
                self.draw_aa_segment(fcx + 2.5, fcy + 0.3, fcx - 1.8, fcy + 5.5, 0.9, col);
            }
            "Goose" => {
                // Stacked double wing chevron
                let col = theme.info;
                self.draw_aa_segment(fcx - 4.8, fcy - 1.5, fcx, fcy - 4.8, 0.8, col);
                self.draw_aa_segment(fcx, fcy - 4.8, fcx + 4.8, fcy - 1.5, 0.8, col);
                self.draw_aa_segment(fcx - 4.8, fcy + 3.0, fcx, fcy - 0.3, 0.8, col);
                self.draw_aa_segment(fcx, fcy - 0.3, fcx + 4.8, fcy + 3.0, 0.8, col);
            }
            other => {
                // Minimal robot/agent head (Cline, Kiro, and generic fallback)
                let col = if other == "Kiro" {
                    Rgb::from_hex(0xA855F7)
                } else {
                    theme.accent
                };
                // Antenna
                self.draw_aa_segment(fcx, fcy - 3.5, fcx, fcy - 5.5, 0.65, col);
                self.draw_aa_disc(fcx, fcy - 5.6, 1.0, col);
                // Head outline
                self.stroke_rounded_rect(cx - 6, cy - 3, 12, 9, 3, col, 240);
                // Eyes
                self.draw_aa_disc(fcx - 2.3, fcy + 1.2, 1.05, col);
                self.draw_aa_disc(fcx + 2.3, fcy + 1.2, 1.05, col);
            }
        }
    }

    pub fn draw_text_clipped(
        &mut self,
        font: &mut FontEngine,
        text: &str,
        style: FontStyle,
        px_size: f32,
        x: i32,
        baseline_y: i32,
        max_x: i32,
        color: Rgb,
    ) -> i32 {
        let mut fx = x as f32;
        let max_xf = max_x as f32;
        let by = baseline_y as f32;
        for ch in text.chars() {
            if fx >= max_xf {
                break;
            }
            let adv = self.draw_char_cells(font, ch, style, px_size, fx, by, color, false);
            fx += adv;
        }
        fx.round() as i32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaled_canvas_fills_2x_physical_region() {
        let mut buf = vec![0u32; 40 * 40];
        let mut canvas = Canvas::new_scaled(&mut buf, 40, 40, 2.0);
        let red = Rgb::new(255, 0, 0);
        canvas.fill_rect(5, 6, 4, 3, red);

        let red_u32 = red.to_u32();
        for y in 0..40 {
            for x in 0..40 {
                let inside = (10..18).contains(&x) && (12..18).contains(&y);
                assert_eq!(buf[y * 40 + x] == red_u32, inside, "mismatch at ({x}, {y})");
            }
        }
    }

    #[test]
    fn adjacent_rects_leave_no_gaps_at_fractional_scale() {
        let mut buf = vec![0u32; 60 * 20];
        let mut canvas = Canvas::new_scaled(&mut buf, 60, 20, 1.5);
        let c1 = Rgb::new(10, 20, 30);
        let c2 = Rgb::new(40, 50, 60);
        canvas.fill_rect(0, 0, 9, 10, c1);
        canvas.fill_rect(9, 0, 9, 10, c2);

        // 0..18 logical * 1.5 = 0..27 physical; every pixel in [0, 27) must be filled
        for x in 0..27 {
            assert_ne!(buf[x], 0, "gap at physical x={x}");
        }
        assert_eq!(buf[27], 0);
    }

    #[test]
    fn scaled_canvas_clamps_short_buffer_safely() {
        let mut buf = vec![0u32; 20];
        let mut canvas = Canvas::new_scaled(&mut buf, 10, 10, 2.0);
        // Should not panic even though phys_w * phys_h (100) > buf.len() (20)
        canvas.fill_rect(0, 0, 10, 10, Rgb::new(1, 2, 3));
        assert_eq!(buf[0], Rgb::new(1, 2, 3).to_u32());
    }

    #[test]
    fn scaled_font_keeps_logical_metrics_and_rasterizes_at_2x() {
        let Ok(mut font) = FontEngine::new(None, 16.0, 1.25) else {
            return;
        };
        let cw_1x = font.cell_w;
        let ch_1x = font.cell_h;
        let w_1x = font.measure_text("Hello world", 14.0);

        font.set_scale(2.0, 1.25);
        assert_eq!(font.cell_w, cw_1x);
        assert_eq!(font.cell_h, ch_1x);
        let w_2x = font.measure_text("Hello world", 14.0);
        assert!(
            (w_2x - w_1x).abs() <= 2,
            "logical width drifted: 1x={w_1x}, 2x={w_2x}"
        );

        // Drawing into a 2x canvas should paint pixels in the 2x physical region
        let mut buf = vec![0u32; 200 * 80];
        let mut canvas = Canvas::new_scaled(&mut buf, 200, 80, 2.0);
        canvas.draw_text_clipped(&mut font, "M", FontStyle::Regular, 16.0, 10, 20, 100, Rgb::new(255, 255, 255));
        let lit_in_2x_region = (20..60).any(|x| (10..50).any(|y| buf[y * 200 + x] != 0));
        assert!(lit_in_2x_region, "expected glyph pixels in 2x physical region");
    }
}
