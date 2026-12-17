//! QR code matrix & compact Unicode terminal renderer for pairing payloads.

use qrcode::{Color, QrCode};

/// Compact boolean grid of a QR code (includes a 2-module quiet zone on each side).
#[derive(Debug, Clone)]
pub struct QrMatrix {
    pub size: usize,
    /// Row-major `size * size` modules (`true` = dark module, `false` = light).
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn encode(data: &str) -> Result<Self, String> {
        let code = QrCode::new(data.as_bytes()).map_err(|e| format!("QR encode error: {e}"))?;
        let raw_w = code.width();
        let quiet = 2usize;
        let size = raw_w + quiet * 2;
        let mut modules = vec![false; size * size];
        for y in 0..raw_w {
            for x in 0..raw_w {
                if code[(x, y)] == Color::Dark {
                    modules[(y + quiet) * size + (x + quiet)] = true;
                }
            }
        }
        Ok(Self { size, modules })
    }

    #[inline]
    pub fn is_dark(&self, x: usize, y: usize) -> bool {
        self.modules.get(y * self.size + x).copied().unwrap_or(false)
    }

    /// Renders the QR code using Unicode half-blocks (`█`, `▀`, `▄`, ` `) so two rows
    /// fit per terminal line (white background / black modules via inverted polarity works
    /// on dark terminals: light modules use `█` so dark terminals display a crisp scannable QR).
    pub fn render_unicode(&self) -> String {
        let mut out = String::new();
        let mut y = 0;
        while y < self.size {
            for x in 0..self.size {
                // Invert for dark-background terminals: quiet zone / light = bright block, dark = space.
                let top_light = !self.is_dark(x, y);
                let bot_light = if y + 1 < self.size {
                    !self.is_dark(x, y + 1)
                } else {
                    true
                };
                let ch = match (top_light, bot_light) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    (false, false) => ' ',
                };
                out.push(ch);
            }
            out.push('\n');
            y += 2;
        }
        out
    }
}
