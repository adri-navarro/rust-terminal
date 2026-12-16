use crate::completer::CompletionKind;
use crate::config::{Rgb, Theme};
use std::collections::VecDeque;
use std::path::{Component, Path, PathBuf};
use vte::{Params, Perform};

pub const FLAG_BOLD: u8 = 1 << 0;
pub const FLAG_DIM: u8 = 1 << 1;
pub const FLAG_ITALIC: u8 = 1 << 2;
pub const FLAG_UNDERLINE: u8 = 1 << 3;
pub const FLAG_INVERSE: u8 = 1 << 4;
pub const FLAG_STRIKE: u8 = 1 << 5;
/// Leading cell of a 2-column wide character (CJK, fullwidth, wide emoji).
pub const FLAG_WIDE: u8 = 1 << 6;
/// Trailing continuation cell of a 2-column wide character (`ch == '\0'`).
pub const FLAG_WIDE_CONT: u8 = 1 << 7;

/// Terminal display width of a Unicode scalar value: 0 (combining/format/variation),
/// 2 (East Asian Wide/Fullwidth and Emoji_Presentation), or 1 (standard).
pub fn char_display_width(c: char) -> usize {
    let cp = c as u32;
    if cp < 0x20 || (0x7F..=0x9F).contains(&cp) {
        return 0;
    }
    if cp < 0x0300 {
        return 1;
    }
    // Zero-width combining marks, variation selectors, joiners, and format controls
    if matches!(
        cp,
        0x0300..=0x036F   // Combining Diacritical Marks
        | 0x0483..=0x0489 // Cyrillic combining
        | 0x0591..=0x05BD | 0x05BF | 0x05C1..=0x05C2 | 0x05C4..=0x05C5 | 0x05C7 // Hebrew combining
        | 0x0610..=0x061A | 0x064B..=0x065F | 0x0670 | 0x06D6..=0x06DC | 0x06DF..=0x06E4 | 0x06E7..=0x06E8 | 0x06EA..=0x06ED // Arabic combining
        | 0x1160..=0x11FF // Hangul Jamo medial/final
        | 0x1AB0..=0x1AFF // Combining Diacritical Marks Extended
        | 0x1DC0..=0x1DFF // Combining Diacritical Marks Supplement
        | 0x200B..=0x200F // ZWSP, ZWNJ, ZWJ, LRM, RLM
        | 0x202A..=0x202E // Bidi embeddings/overrides
        | 0x2060..=0x206F // Word Joiner, invisible math/bidi controls
        | 0x20D0..=0x20FF // Combining Diacritical Marks for Symbols
        | 0xD7B0..=0xD7FF // Hangul Jamo Extended-B
        | 0xFE00..=0xFE0F // Variation Selectors
        | 0xFE20..=0xFE2F // Combining Half Marks
        | 0xFEFF          // BOM / ZWNBSP
        | 0xE0100..=0xE01EF // Variation Selectors Supplement
    ) {
        return 0;
    }
    // East Asian Wide / Fullwidth and Emoji_Presentation=Yes characters
    if matches!(
        cp,
        0x1100..=0x115F     // Hangul Jamo initial
        | 0x231A..=0x231B   // Watch, Hourglass
        | 0x2329..=0x232A   // Angle brackets
        | 0x23E9..=0x23EC   // Fast-forward/rewind/up/down
        | 0x23F0 | 0x23F3   // Alarm clock, Hourglass flowing
        | 0x25FD..=0x25FE   // Medium small squares
        | 0x2614..=0x2615   // Umbrella, Hot beverage
        | 0x2648..=0x2653   // Zodiac
        | 0x267F | 0x2693 | 0x26A1
        | 0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5
        | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD
        | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E
        | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF
        | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55
        | 0x2E80..=0x303E   // CJK Radicals, Kangxi, Symbols & Punctuation
        | 0x3041..=0x33FF   // Hiragana, Katakana, Bopomofo, CJK Compat
        | 0x3400..=0x4DBF   // CJK Unified Ideographs Extension A
        | 0x4E00..=0xA4CF   // CJK Unified Ideographs, Yi
        | 0xA960..=0xA97F   // Hangul Jamo Extended-A
        | 0xAC00..=0xD7A3   // Hangul Syllables
        | 0xF900..=0xFAFF   // CJK Compatibility Ideographs
        | 0xFE10..=0xFE19   // Vertical Forms
        | 0xFE30..=0xFE6F   // CJK Compatibility Forms, Small Form Variants
        | 0xFF01..=0xFF60   // Fullwidth ASCII / Punctuation
        | 0xFFE0..=0xFFE6   // Fullwidth Symbols
        | 0x1F004 | 0x1F0CF
        | 0x1F18E | 0x1F191..=0x1F19A | 0x1F1E6..=0x1F1FF
        | 0x1F201..=0x1F202 | 0x1F21A | 0x1F22F | 0x1F232..=0x1F23A | 0x1F250..=0x1F251
        | 0x1F300..=0x1F64F // Misc Symbols & Pictographs, Emoticons
        | 0x1F680..=0x1F6FF // Transport & Map Symbols
        | 0x1F7E0..=0x1F7EB // Colored geometric circles/squares
        | 0x1F900..=0x1F9FF // Supplemental Symbols & Pictographs
        | 0x1FA00..=0x1FAFF // Symbols & Pictographs Extended-A
        | 0x20000..=0x2FFFD // CJK Unified Ideographs Extensions B-F
        | 0x30000..=0x3FFFD // CJK Unified Ideographs Extension G+
    ) {
        return 2;
    }
    1
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorSpec {
    DefaultFg,
    DefaultBg,
    Indexed(u8),
    TrueColor(Rgb),
}

impl ColorSpec {
    pub fn resolve(self, theme: &Theme, is_fg: bool) -> Rgb {
        match self {
            ColorSpec::DefaultFg => theme.fg,
            ColorSpec::DefaultBg => theme.bg,
            ColorSpec::Indexed(idx) => theme.color_256(idx),
            ColorSpec::TrueColor(rgb) => rgb,
        }
        .pipe_default(theme, is_fg)
    }
}

trait PipeDefault {
    fn pipe_default(self, _theme: &Theme, _is_fg: bool) -> Self;
}
impl PipeDefault for Rgb {
    #[inline]
    fn pipe_default(self, _theme: &Theme, _is_fg: bool) -> Self {
        self
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Cell {
    pub ch: char,
    pub fg: ColorSpec,
    pub bg: ColorSpec,
    pub flags: u8,
    /// 1-based index into `TerminalGrid::hyperlinks`, or `0` for no OSC 8 hyperlink.
    pub hyperlink_id: u16,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            ch: ' ',
            fg: ColorSpec::DefaultFg,
            bg: ColorSpec::DefaultBg,
            flags: 0,
            hyperlink_id: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClickTarget {
    Url(String),
    Directory(PathBuf),
    File(PathBuf),
    Command(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchMatch {
    /// Absolute row index: `0..scrollback.len()` are scrollback lines,
    /// `scrollback.len()..scrollback.len()+rows` are live screen lines (or `0..rows` on alt screen).
    pub abs_row: usize,
    pub start_col: usize,
    /// Exclusive end column.
    pub end_col: usize,
}

#[derive(Debug, Clone)]
pub struct PopupEntry {
    pub kind: CompletionKind,
    pub label: String,
}

#[derive(Debug, Clone)]
pub struct PopupState {
    pub items: Vec<PopupEntry>,
    pub selected: usize,
}

#[derive(Debug, Clone, Copy)]
struct SavedCursor {
    row: usize,
    col: usize,
    wrap_next: bool,
    fg: ColorSpec,
    bg: ColorSpec,
    flags: u8,
}

impl Default for SavedCursor {
    fn default() -> Self {
        Self {
            row: 0,
            col: 0,
            wrap_next: false,
            fg: ColorSpec::DefaultFg,
            bg: ColorSpec::DefaultBg,
            flags: 0,
        }
    }
}

pub struct TerminalGrid {
    pub cols: usize,
    pub rows: usize,
    pub cells: Vec<Vec<Cell>>,
    pub scrollback: VecDeque<Vec<Cell>>,
    pub max_scrollback: usize,
    pub scroll_offset: usize, // 0 = live bottom, >0 = scrolled up N lines

    alt_cells: Option<Vec<Vec<Cell>>>,
    alt_saved_cursor: SavedCursor,

    pub cursor_row: usize,
    pub cursor_col: usize,
    pub cursor_visible: bool,
    saved_cursor: SavedCursor,
    wrap_next: bool,
    auto_wrap: bool,
    insert_mode: bool,
    last_printed: Option<char>,

    scroll_top: usize,
    scroll_bottom: usize,

    cur_fg: ColorSpec,
    cur_bg: ColorSpec,
    cur_flags: u8,
    cur_hyperlink: u16,
    hyperlinks: Vec<String>,

    pub bracketed_paste: bool,
    pub app_cursor_keys: bool,
    pub mouse_sgr: bool,
    /// Bitmask of enabled tracking modes: 1 = 1000, 2 = 1002, 4 = 1003.
    mouse_modes: u8,
    pub bell_rung: bool,
    /// Most recent desktop notification payload received via OSC 9 / 777;notify / 99.
    pub last_notification: Option<String>,
    pub title: String,
    pub cwd: String,
    pub git_branch: String,
    pub completion_popup: Option<PopupState>,
    pub history_dirty: bool,
    pub pending_responses: Vec<Vec<u8>>,
}

impl TerminalGrid {
    pub fn new(cols: usize, rows: usize, max_scrollback: usize) -> Self {
        let cols = cols.max(2);
        let rows = rows.max(2);
        Self {
            cols,
            rows,
            cells: vec![vec![Cell::default(); cols]; rows],
            scrollback: VecDeque::with_capacity(max_scrollback.min(1024)),
            max_scrollback,
            scroll_offset: 0,
            alt_cells: None,
            alt_saved_cursor: SavedCursor::default(),
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            saved_cursor: SavedCursor::default(),
            wrap_next: false,
            auto_wrap: true,
            insert_mode: false,
            last_printed: None,
            scroll_top: 0,
            scroll_bottom: rows - 1,
            cur_fg: ColorSpec::DefaultFg,
            cur_bg: ColorSpec::DefaultBg,
            cur_flags: 0,
            cur_hyperlink: 0,
            hyperlinks: Vec::new(),
            bracketed_paste: false,
            app_cursor_keys: false,
            mouse_sgr: false,
            mouse_modes: 0,
            bell_rung: false,
            last_notification: None,
            title: "itsadri".to_string(),
            cwd: String::new(),
            git_branch: String::new(),
            completion_popup: None,
            history_dirty: false,
            pending_responses: Vec::new(),
        }
    }

    pub fn is_alt_screen(&self) -> bool {
        self.alt_cells.is_some()
    }

    pub fn resize(&mut self, new_cols: usize, new_rows: usize) {
        let new_cols = new_cols.max(2);
        let new_rows = new_rows.max(2);
        if new_cols == self.cols && new_rows == self.rows {
            return;
        }

        // Resize existing rows horizontally
        for row in &mut self.cells {
            row.resize(new_cols, Cell::default());
            if let Some(last) = row.last_mut() {
                if last.flags & FLAG_WIDE != 0 {
                    *last = Cell::default();
                }
            }
        }

        if new_rows > self.rows {
            // Pull from scrollback if available (only on primary screen)
            let mut added = new_rows - self.rows;
            if self.alt_cells.is_none() {
                while added > 0 && !self.scrollback.is_empty() {
                    if let Some(mut line) = self.scrollback.pop_back() {
                        line.resize(new_cols, Cell::default());
                        self.cells.insert(0, line);
                        self.cursor_row += 1;
                        added -= 1;
                    }
                }
            }
            while self.cells.len() < new_rows {
                self.cells.push(vec![Cell::default(); new_cols]);
            }
        } else if new_rows < self.rows {
            let mut to_remove = self.rows - new_rows;
            // First trim empty rows below cursor
            while to_remove > 0 && self.cells.len() > new_rows && self.cursor_row + 1 < self.cells.len() {
                self.cells.pop();
                to_remove -= 1;
            }
            // Otherwise push top lines into scrollback
            while to_remove > 0 && self.cells.len() > new_rows {
                let top = self.cells.remove(0);
                if self.alt_cells.is_none() {
                    self.push_scrollback(top);
                }
                self.cursor_row = self.cursor_row.saturating_sub(1);
                to_remove -= 1;
            }
        }

        if let Some(ref mut alt) = self.alt_cells {
            for row in alt.iter_mut() {
                row.resize(new_cols, Cell::default());
            }
            alt.resize(new_rows, vec![Cell::default(); new_cols]);
        }

        self.cols = new_cols;
        self.rows = new_rows;
        self.scroll_top = 0;
        self.scroll_bottom = new_rows - 1;
        self.cursor_row = self.cursor_row.min(new_rows - 1);
        self.cursor_col = self.cursor_col.min(new_cols - 1);
        self.wrap_next = false;
        self.scroll_offset = self.scroll_offset.min(self.scrollback.len());
    }

    /// Returns the row at visual row `vis_row` (0..rows) taking `scroll_offset` into account.
    pub fn visible_row(&self, vis_row: usize) -> Option<&[Cell]> {
        if self.is_alt_screen() || self.scroll_offset == 0 {
            return self.cells.get(vis_row).map(|v| v.as_slice());
        }
        let sb_len = self.scrollback.len();
        let offset = self.scroll_offset.min(sb_len);
        let virtual_idx = sb_len - offset + vis_row;
        if virtual_idx < sb_len {
            self.scrollback.get(virtual_idx).map(|v| v.as_slice())
        } else {
            self.cells.get(virtual_idx - sb_len).map(|v| v.as_slice())
        }
    }

    /// Collects the last `max_lines` non-empty rows from the live screen buffer.
    pub fn screen_tail_text(&self, max_lines: usize) -> String {
        let mut lines: Vec<String> = Vec::with_capacity(max_lines);
        for row in self.cells.iter().rev() {
            let line: String = row
                .iter()
                .filter(|c| c.flags & FLAG_WIDE_CONT == 0)
                .map(|c| c.ch)
                .collect();
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
                if lines.len() >= max_lines {
                    break;
                }
            }
        }
        lines.reverse();
        lines.join("\n")
    }

    /// True while any of mouse modes 1000, 1002 or 1003 is enabled.
    pub fn mouse_tracking(&self) -> bool {
        self.mouse_modes != 0
    }

    pub fn scroll_view(&mut self, delta: isize) {
        if self.is_alt_screen() {
            return;
        }
        let max = self.scrollback.len();
        if delta > 0 {
            self.scroll_offset = (self.scroll_offset + delta as usize).min(max);
        } else {
            self.scroll_offset = self.scroll_offset.saturating_sub((-delta) as usize);
        }
    }

    pub fn reset_scroll(&mut self) {
        self.scroll_offset = 0;
    }

    fn blank_cell(&self) -> Cell {
        Cell {
            ch: ' ',
            fg: self.cur_fg,
            bg: self.cur_bg,
            flags: 0,
            hyperlink_id: 0,
        }
    }

    fn intern_hyperlink(&mut self, url: &str) -> u16 {
        if url.is_empty() {
            return 0;
        }
        if let Some(last) = self.hyperlinks.last() {
            if last == url {
                return self.hyperlinks.len() as u16;
            }
        }
        if let Some(pos) = self.hyperlinks.iter().rposition(|u| u == url) {
            return (pos + 1) as u16;
        }
        if self.hyperlinks.len() >= u16::MAX as usize {
            return 0;
        }
        self.hyperlinks.push(url.to_string());
        self.hyperlinks.len() as u16
    }

    /// Absolute row index corresponding to visual row `vis_row` (0..rows).
    pub fn abs_row_for_vis_row(&self, vis_row: usize) -> usize {
        if self.is_alt_screen() {
            return vis_row;
        }
        let sb_len = self.scrollback.len();
        let offset = self.scroll_offset.min(sb_len);
        sb_len - offset + vis_row
    }

    /// Scroll the viewport so `abs_row` is visible (centered if currently off-screen).
    pub fn scroll_to_abs_row(&mut self, abs_row: usize) {
        if self.is_alt_screen() {
            return;
        }
        let sb_len = self.scrollback.len();
        let cur_top = sb_len.saturating_sub(self.scroll_offset.min(sb_len));
        let cur_bot = cur_top + self.rows;
        if abs_row >= cur_top && abs_row < cur_bot {
            return;
        }
        let desired_top = abs_row.saturating_sub(self.rows / 2);
        self.scroll_offset = sb_len.saturating_sub(desired_top).min(sb_len);
    }

    /// Search scrollback + live screen for all non-overlapping occurrences of `query`.
    pub fn search(&self, query: &str, case_sensitive: bool) -> Vec<SearchMatch> {
        if query.is_empty() {
            return Vec::new();
        }
        let needle_chars: Vec<char> = if case_sensitive {
            query.chars().collect()
        } else {
            query.to_lowercase().chars().collect()
        };
        let nlen = needle_chars.len();
        if nlen == 0 {
            return Vec::new();
        }

        let mut matches = Vec::new();
        let scan_row = |abs_row: usize, row: &[Cell], out: &mut Vec<SearchMatch>| {
            if row.len() < nlen {
                return;
            }
            if case_sensitive {
                let mut col = 0;
                while col + nlen <= row.len() {
                    if (0..nlen).all(|k| row[col + k].ch == needle_chars[k]) {
                        out.push(SearchMatch {
                            abs_row,
                            start_col: col,
                            end_col: col + nlen,
                        });
                        col += nlen;
                    } else {
                        col += 1;
                    }
                }
            } else {
                // Map each lowercased char back to its source column index.
                let mut lowered: Vec<char> = Vec::with_capacity(row.len());
                let mut col_map: Vec<usize> = Vec::with_capacity(row.len());
                for (c_idx, cell) in row.iter().enumerate() {
                    for lc in cell.ch.to_lowercase() {
                        lowered.push(lc);
                        col_map.push(c_idx);
                    }
                }
                if lowered.len() < nlen {
                    return;
                }
                let mut i = 0;
                while i + nlen <= lowered.len() {
                    if lowered[i..i + nlen] == needle_chars[..] {
                        let start_col = col_map[i];
                        let end_col = col_map[i + nlen - 1] + 1;
                        out.push(SearchMatch {
                            abs_row,
                            start_col,
                            end_col,
                        });
                        i += nlen;
                    } else {
                        i += 1;
                    }
                }
            }
        };

        if self.is_alt_screen() {
            for (r, row) in self.cells.iter().enumerate() {
                scan_row(r, row, &mut matches);
            }
        } else {
            let sb_len = self.scrollback.len();
            for (r, row) in self.scrollback.iter().enumerate() {
                scan_row(r, row, &mut matches);
            }
            for (r, row) in self.cells.iter().enumerate() {
                scan_row(sb_len + r, row, &mut matches);
            }
        }
        matches
    }

    /// Detect an OSC 8 hyperlink or plain-text `http(s)://` URL at `(vis_row, col)`.
    /// Returns `(start_col, end_col_inclusive, url)`.
    pub fn url_at(&self, vis_row: usize, col: usize) -> Option<(usize, usize, String)> {
        let row = self.visible_row(vis_row)?;
        let cell = row.get(col)?;
        if cell.hyperlink_id != 0 {
            let id = cell.hyperlink_id;
            let url = self.hyperlinks.get((id - 1) as usize)?.clone();
            let mut start = col;
            while start > 0 && row[start - 1].hyperlink_id == id {
                start -= 1;
            }
            let mut end = col;
            while end + 1 < row.len() && row[end + 1].hyperlink_id == id {
                end += 1;
            }
            return Some((start, end, url));
        }

        // Plain-text http:// or https:// detection on the visible row.
        let line: String = row.iter().map(|c| c.ch).collect();
        let chars: Vec<char> = row.iter().map(|c| c.ch).collect();
        if col >= chars.len() || chars[col].is_whitespace() {
            return None;
        }
        // Scan for "http://" or "https://" spans overlapping `col`.
        let mut byte_pos = 0;
        let mut char_idx = 0;
        let bytes = line.as_bytes();
        while byte_pos < bytes.len() {
            let rest = &line[byte_pos..];
            let scheme_len = if rest.starts_with("https://") {
                8
            } else if rest.starts_with("http://") {
                7
            } else if rest.starts_with("file://") {
                7
            } else {
                let ch = rest.chars().next()?;
                byte_pos += ch.len_utf8();
                char_idx += 1;
                continue;
            };

            let start_col = char_idx;
            let mut end_col = start_col + scheme_len;
            while end_col < chars.len() {
                let c = chars[end_col];
                if c.is_whitespace() || matches!(c, '<' | '>' | '"' | '\'' | '`') {
                    break;
                }
                end_col += 1;
            }
            // Trim trailing sentence punctuation while keeping balanced parens/brackets.
            while end_col > start_col + scheme_len {
                let last = chars[end_col - 1];
                let should_trim = match last {
                    '.' | ',' | ';' | ':' | '!' | '?' => true,
                    ')' => {
                        let span = &chars[start_col..end_col];
                        span.iter().filter(|&&c| c == ')').count()
                            > span.iter().filter(|&&c| c == '(').count()
                    }
                    ']' => {
                        let span = &chars[start_col..end_col];
                        span.iter().filter(|&&c| c == ']').count()
                            > span.iter().filter(|&&c| c == '[').count()
                    }
                    _ => false,
                };
                if should_trim {
                    end_col -= 1;
                } else {
                    break;
                }
            }

            if end_col > start_col + scheme_len && col >= start_col && col < end_col {
                let url: String = chars[start_col..end_col].iter().collect();
                return Some((start_col, end_col - 1, url));
            }

            // Advance past this candidate
            let advance_chars = (end_col - start_col).max(1);
            for _ in 0..advance_chars {
                if byte_pos < bytes.len() {
                    if let Some(ch) = line[byte_pos..].chars().next() {
                        byte_pos += ch.len_utf8();
                        char_idx += 1;
                    }
                }
            }
        }
        None
    }

    /// Detect a clickable link (OSC 8, `http(s)://`, `file://`), existing filesystem
    /// directory/file path (absolute, `~/`, relative, or bare name in `cwd`), or shell
    /// command (backticked, prompt-prefixed, or standalone CLI line) at `(vis_row, col)`.
    /// Returns `(start_col, end_col_inclusive, ClickTarget)`.
    pub fn link_or_path_at(
        &self,
        vis_row: usize,
        col: usize,
        cwd: Option<&Path>,
    ) -> Option<(usize, usize, ClickTarget)> {
        if let Some((start, end, url)) = self.url_at(vis_row, col) {
            if let Some(path) = decode_file_url(&url) {
                if let Ok(meta) = std::fs::metadata(&path) {
                    let clean = normalize_path(&path);
                    let target = if meta.is_dir() {
                        ClickTarget::Directory(clean)
                    } else {
                        ClickTarget::File(clean)
                    };
                    return Some((start, end, target));
                }
            }
            return Some((start, end, ClickTarget::Url(url)));
        }

        let row = self.visible_row(vis_row)?;
        let chars: Vec<char> = row.iter().map(|c| c.ch).collect();
        if col >= chars.len() {
            return None;
        }

        // Inline backticked command (e.g. `cargo test --locked`).
        if let Some((s, e, cmd)) = detect_backtick_command_at(&chars, col) {
            return Some((s, e, ClickTarget::Command(cmd)));
        }

        if !is_path_delimiter(chars[col]) {
            let mut start = col;
            while start > 0 && !is_path_delimiter(chars[start - 1]) {
                start -= 1;
            }
            let mut end = col + 1;
            while end < chars.len() && !is_path_delimiter(chars[end]) {
                end += 1;
            }

            // Trim leading punctuation that commonly prefixes paths in logs/prompts.
            while start < end && matches!(chars[start], ',' | ':' | ';') {
                start += 1;
            }
            // Trim trailing punctuation that commonly follows paths in output.
            while end > start && matches!(chars[end - 1], ',' | ';' | ':' | '!') {
                end -= 1;
            }
            if start < end && col >= start && col < end {
                let raw: String = chars[start..end].iter().collect();

                // Try the raw token (with optional :line[:col] stripped), and if it ends in '.'
                // (e.g. end-of-sentence "README.md.") also try without the trailing period.
                let mut candidates: Vec<(usize, usize, &str)> = Vec::with_capacity(2);
                let stripped = strip_line_col_suffix(&raw);
                candidates.push((start, end - 1, stripped));
                if raw.ends_with('.') && raw != "." && raw != ".." {
                    let trimmed = raw.trim_end_matches('.');
                    if !trimmed.is_empty() {
                        let trim_len = trimmed.chars().count();
                        if col < start + trim_len {
                            candidates.push((
                                start,
                                start + trim_len - 1,
                                strip_line_col_suffix(trimmed),
                            ));
                        }
                    }
                }

                for (c_start, c_end, cand) in candidates {
                    if let Some(target) = resolve_existing_path(cand, cwd) {
                        return Some((c_start, c_end, target));
                    }
                }
            }
        }

        // Prompt-prefixed or standalone CLI command line.
        if let Some((s, e, cmd)) = detect_line_command_at(&chars, col) {
            return Some((s, e, ClickTarget::Command(cmd)));
        }

        None
    }

    fn push_scrollback(&mut self, line: Vec<Cell>) {
        if self.max_scrollback == 0 {
            return;
        }
        if self.scrollback.len() >= self.max_scrollback {
            self.scrollback.pop_front();
        }
        self.scrollback.push_back(line);
        if self.scroll_offset > 0 && self.scroll_offset < self.scrollback.len() {
            self.scroll_offset += 1;
        }
    }

    fn scroll_up_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let blank = self.blank_cell();
        for _ in 0..count {
            let removed = self.cells.remove(top);
            if top == 0 && bottom == self.rows - 1 && self.alt_cells.is_none() {
                self.push_scrollback(removed);
            }
            self.cells.insert(bottom, vec![blank; self.cols]);
        }
    }

    fn scroll_down_region(&mut self, count: usize) {
        let top = self.scroll_top.min(self.rows - 1);
        let bottom = self.scroll_bottom.min(self.rows - 1);
        if top > bottom {
            return;
        }
        let blank = self.blank_cell();
        for _ in 0..count {
            self.cells.remove(bottom);
            self.cells.insert(top, vec![blank; self.cols]);
        }
    }

    fn line_feed(&mut self) {
        self.wrap_next = false;
        if self.cursor_row == self.scroll_bottom {
            self.scroll_up_region(1);
        } else if self.cursor_row + 1 < self.rows {
            self.cursor_row += 1;
        }
    }

    fn reverse_index(&mut self) {
        self.wrap_next = false;
        if self.cursor_row == self.scroll_top {
            self.scroll_down_region(1);
        } else {
            self.cursor_row = self.cursor_row.saturating_sub(1);
        }
    }

    fn snapshot_cursor(&self) -> SavedCursor {
        SavedCursor {
            row: self.cursor_row,
            col: self.cursor_col,
            wrap_next: self.wrap_next,
            fg: self.cur_fg,
            bg: self.cur_bg,
            flags: self.cur_flags,
        }
    }

    fn apply_saved_cursor(&mut self, saved: SavedCursor) {
        self.cursor_row = saved.row.min(self.rows - 1);
        self.cursor_col = saved.col.min(self.cols - 1);
        self.wrap_next = saved.wrap_next && self.cursor_col + 1 >= self.cols;
        self.cur_fg = saved.fg;
        self.cur_bg = saved.bg;
        self.cur_flags = saved.flags;
    }

    /// If writing or erasing at `(row, col)` splits an existing 2-cell wide character,
    /// clear the orphaned other half to a blank cell.
    fn clear_wide_overlap(&mut self, row: usize, col: usize) {
        if row >= self.rows || col >= self.cols {
            return;
        }
        let blank = self.blank_cell();
        let flags = self.cells[row][col].flags;
        if flags & FLAG_WIDE_CONT != 0 && col > 0 && self.cells[row][col - 1].flags & FLAG_WIDE != 0
        {
            self.cells[row][col - 1] = blank;
        }
        if flags & FLAG_WIDE != 0
            && col + 1 < self.cols
            && self.cells[row][col + 1].flags & FLAG_WIDE_CONT != 0
        {
            self.cells[row][col + 1] = blank;
        }
    }

    fn enter_alt_screen(&mut self) {
        if self.alt_cells.is_some() {
            return;
        }
        let primary = std::mem::replace(
            &mut self.cells,
            vec![vec![Cell::default(); self.cols]; self.rows],
        );
        self.alt_cells = Some(primary);
        self.alt_saved_cursor = self.snapshot_cursor();
        self.cursor_row = 0;
        self.cursor_col = 0;
        self.wrap_next = false;
        self.scroll_top = 0;
        self.scroll_bottom = self.rows - 1;
        self.scroll_offset = 0;
        self.completion_popup = None;
    }

    fn leave_alt_screen(&mut self) {
        if let Some(primary) = self.alt_cells.take() {
            self.cells = primary;
            let saved = self.alt_saved_cursor;
            self.apply_saved_cursor(saved);
            self.scroll_top = 0;
            self.scroll_bottom = self.rows - 1;
        }
    }

    fn apply_sgr(&mut self, params: &Params) {
        let groups: Vec<&[u16]> = params.iter().collect();
        if groups.is_empty() {
            self.cur_fg = ColorSpec::DefaultFg;
            self.cur_bg = ColorSpec::DefaultBg;
            self.cur_flags = 0;
            return;
        }

        let parse_colon_color = |sub: &[u16]| -> Option<ColorSpec> {
            match sub.get(1).copied() {
                Some(5) => sub.get(2).map(|&idx| ColorSpec::Indexed(idx as u8)),
                Some(2) => {
                    // ITU T.416: 38:2:colorspace:r:g:b (len >= 6) or 38:2:r:g:b (len == 5)
                    let (r, g, b) = if sub.len() >= 6 {
                        (sub[3] as u8, sub[4] as u8, sub[5] as u8)
                    } else if sub.len() == 5 {
                        (sub[2] as u8, sub[3] as u8, sub[4] as u8)
                    } else {
                        return None;
                    };
                    Some(ColorSpec::TrueColor(Rgb::new(r, g, b)))
                }
                _ => None,
            }
        };

        let mut i = 0;
        while i < groups.len() {
            let sub = groups[i];
            let code = sub.first().copied().unwrap_or(0);
            match code {
                0 => {
                    self.cur_fg = ColorSpec::DefaultFg;
                    self.cur_bg = ColorSpec::DefaultBg;
                    self.cur_flags = 0;
                }
                1 => self.cur_flags |= FLAG_BOLD,
                2 => self.cur_flags |= FLAG_DIM,
                3 => self.cur_flags |= FLAG_ITALIC,
                4 => {
                    // Handle `4:0` (no underline) and `4:1`..`4:5` (underline styles)
                    if sub.len() > 1 && sub[1] == 0 {
                        self.cur_flags &= !FLAG_UNDERLINE;
                    } else {
                        self.cur_flags |= FLAG_UNDERLINE;
                    }
                }
                7 => self.cur_flags |= FLAG_INVERSE,
                9 => self.cur_flags |= FLAG_STRIKE,
                22 => self.cur_flags &= !(FLAG_BOLD | FLAG_DIM),
                23 => self.cur_flags &= !FLAG_ITALIC,
                24 => self.cur_flags &= !FLAG_UNDERLINE,
                27 => self.cur_flags &= !FLAG_INVERSE,
                29 => self.cur_flags &= !FLAG_STRIKE,
                30..=37 => self.cur_fg = ColorSpec::Indexed((code - 30) as u8),
                38 => {
                    if sub.len() > 1 {
                        if let Some(c) = parse_colon_color(sub) {
                            self.cur_fg = c;
                        }
                    } else if i + 2 < groups.len() && groups[i + 1].first().copied() == Some(5) {
                        let idx = groups[i + 2].first().copied().unwrap_or(0) as u8;
                        self.cur_fg = ColorSpec::Indexed(idx);
                        i += 2;
                    } else if i + 4 < groups.len() && groups[i + 1].first().copied() == Some(2) {
                        let r = groups[i + 2].first().copied().unwrap_or(0) as u8;
                        let g = groups[i + 3].first().copied().unwrap_or(0) as u8;
                        let b = groups[i + 4].first().copied().unwrap_or(0) as u8;
                        self.cur_fg = ColorSpec::TrueColor(Rgb::new(r, g, b));
                        i += 4;
                    }
                }
                39 => self.cur_fg = ColorSpec::DefaultFg,
                40..=47 => self.cur_bg = ColorSpec::Indexed((code - 40) as u8),
                48 => {
                    if sub.len() > 1 {
                        if let Some(c) = parse_colon_color(sub) {
                            self.cur_bg = c;
                        }
                    } else if i + 2 < groups.len() && groups[i + 1].first().copied() == Some(5) {
                        let idx = groups[i + 2].first().copied().unwrap_or(0) as u8;
                        self.cur_bg = ColorSpec::Indexed(idx);
                        i += 2;
                    } else if i + 4 < groups.len() && groups[i + 1].first().copied() == Some(2) {
                        let r = groups[i + 2].first().copied().unwrap_or(0) as u8;
                        let g = groups[i + 3].first().copied().unwrap_or(0) as u8;
                        let b = groups[i + 4].first().copied().unwrap_or(0) as u8;
                        self.cur_bg = ColorSpec::TrueColor(Rgb::new(r, g, b));
                        i += 4;
                    }
                }
                49 => self.cur_bg = ColorSpec::DefaultBg,
                58 => {
                    // Underline color (not rendered separately, but consume semicolon args if any)
                    if sub.len() == 1 {
                        if i + 2 < groups.len() && groups[i + 1].first().copied() == Some(5) {
                            i += 2;
                        } else if i + 4 < groups.len() && groups[i + 1].first().copied() == Some(2)
                        {
                            i += 4;
                        }
                    }
                }
                59 => {}
                90..=97 => self.cur_fg = ColorSpec::Indexed((code - 90 + 8) as u8),
                100..=107 => self.cur_bg = ColorSpec::Indexed((code - 100 + 8) as u8),
                _ => {}
            }
            i += 1;
        }
    }

    pub fn extract_text(
        &self,
        start: (usize, usize),
        end: (usize, usize),
    ) -> String {
        let (a, b) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let mut out = String::new();
        for row in a.0..=b.0 {
            let Some(cells) = self.visible_row(row) else {
                continue;
            };
            let c_start = if row == a.0 { a.1 } else { 0 };
            let c_end = if row == b.0 {
                b.1.min(cells.len().saturating_sub(1))
            } else {
                cells.len().saturating_sub(1)
            };
            if c_start <= c_end && c_start < cells.len() {
                let line: String = cells[c_start..=c_end]
                    .iter()
                    .filter(|c| c.flags & FLAG_WIDE_CONT == 0)
                    .map(|c| c.ch)
                    .collect();
                out.push_str(line.trim_end());
            }
            if row < b.0 {
                out.push('\n');
            }
        }
        out
    }
}

fn param_or(params: &Params, idx: usize, default: usize) -> usize {
    params
        .iter()
        .nth(idx)
        .and_then(|s| s.first().copied())
        .map(|v| if v == 0 { default } else { v as usize })
        .unwrap_or(default)
}

fn param_raw(params: &Params, idx: usize, default: usize) -> usize {
    params
        .iter()
        .nth(idx)
        .and_then(|s| s.first().copied())
        .map(|v| v as usize)
        .unwrap_or(default)
}

fn decode_osc_field(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            match &bytes[i + 1..i + 3] {
                b"7C" | b"7c" => {
                    out.push('|');
                    i += 3;
                    continue;
                }
                b"3B" | b"3b" => {
                    out.push(';');
                    i += 3;
                    continue;
                }
                b"25" => {
                    out.push('%');
                    i += 3;
                    continue;
                }
                _ => {}
            }
        }
        if let Some(ch) = s[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

fn is_path_delimiter(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\'' | '`' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | ';' | '&'
                | '*' | '?' | '='
        )
        || ('\u{2500}'..='\u{259F}').contains(&c)
}

/// Strips trailing `:line` or `:line:col` suffixes (e.g. `src/main.rs:42:10` -> `src/main.rs`).
fn strip_line_col_suffix(s: &str) -> &str {
    let mut cur = s;
    for _ in 0..2 {
        if let Some((head, tail)) = cur.rsplit_once(':') {
            if !head.is_empty() && !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()) {
                cur = head;
                continue;
            }
        }
        break;
    }
    cur
}

fn decode_file_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.split(['#', '?']).next().unwrap_or(rest);
    let path_part = if rest.starts_with('/') {
        rest
    } else if let Some(idx) = rest.find('/') {
        &rest[idx..]
    } else {
        return None;
    };
    let mut out = Vec::with_capacity(path_part.len());
    let bytes = path_part.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok().map(PathBuf::from)
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(comp);
                }
            }
            _ => out.push(comp),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

fn resolve_existing_path(cand: &str, cwd: Option<&Path>) -> Option<ClickTarget> {
    if cand.is_empty() || cand == "." || cand == "/" {
        return None;
    }

    let check = |p: PathBuf| -> Option<ClickTarget> {
        let meta = std::fs::metadata(&p).ok()?;
        let clean = normalize_path(&p);
        if meta.is_dir() {
            Some(ClickTarget::Directory(clean))
        } else if meta.is_file() {
            Some(ClickTarget::File(clean))
        } else {
            None
        }
    };

    if cand == "~" {
        return dirs::home_dir().and_then(check);
    }
    if let Some(rest) = cand.strip_prefix("~/") {
        return dirs::home_dir().map(|h| h.join(rest)).and_then(check);
    }
    if cand.starts_with('/') {
        return check(PathBuf::from(cand));
    }

    let cwd = cwd?;
    if let Some(hit) = check(cwd.join(cand)) {
        return Some(hit);
    }
    // Support git diff prefixes like `a/src/main.rs` or `b/src/main.rs`.
    if let Some(stripped) = cand.strip_prefix("a/").or_else(|| cand.strip_prefix("b/")) {
        if !stripped.is_empty() {
            if let Some(hit) = check(cwd.join(stripped)) {
                return Some(hit);
            }
        }
    }
    None
}

fn is_box_border(c: char) -> bool {
    matches!(c, '│' | '┃' | '║' | '├' | '┣' | '╠' | '┤' | '┫' | '╣' | '└' | '┘' | '╰' | '╯')
}

fn is_env_assignment(tok: &str) -> bool {
    let Some((key, _val)) = tok.split_once('=') else {
        return false;
    };
    !key.is_empty()
        && key
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_command_wrapper(tok: &str) -> bool {
    matches!(tok, "sudo" | "doas" | "env" | "nohup" | "time" | "command" | "exec")
}

fn is_standalone_single_command(tok: &str) -> bool {
    matches!(
        tok,
        "ls" | "ll"
            | "la"
            | "pwd"
            | "whoami"
            | "clear"
            | "htop"
            | "btop"
            | "top"
            | "lazygit"
            | "lazydocker"
            | "tmux"
            | "k9s"
            | "nvim"
            | "vim"
            | "tig"
            | "neofetch"
            | "fastfetch"
            | "claude"
            | "codex"
            | "opencode"
            | "irb"
            | "iex"
            | "ghci"
    )
}

fn is_known_cli_command(tok: &str) -> bool {
    matches!(
        tok,
        // Rust / build
        "cargo" | "rustc" | "rustup" | "clippy" | "cmake" | "ninja" | "meson" | "bazel" | "just"
        // VCS
        | "git" | "gh" | "glab" | "hg" | "svn" | "jj" | "lazygit" | "tig"
        // JS / TS
        | "npm" | "npx" | "pnpm" | "pnpx" | "yarn" | "bun" | "bunx" | "deno" | "node" | "nvm"
        | "fnm" | "tsc" | "vite" | "next" | "nuxt" | "eslint" | "prettier" | "vitest" | "jest"
        | "playwright"
        // Python
        | "python" | "python3" | "pip" | "pip3" | "pipx" | "uv" | "poetry" | "pytest" | "ruff"
        | "mypy" | "uvicorn" | "gunicorn" | "flask" | "django-admin" | "conda" | "mamba"
        // Containers / Cloud / Infra
        | "docker" | "docker-compose" | "podman" | "kubectl" | "helm" | "k9s" | "terraform"
        | "tofu" | "ansible" | "vagrant" | "aws" | "gcloud" | "az" | "flyctl" | "fly" | "vercel"
        | "netlify" | "wrangler" | "supabase" | "railway" | "pulumi" | "minikube" | "kind"
        // Mobile / JVM / other languages
        | "gradle" | "gradlew" | "mvn" | "adb" | "fastboot" | "flutter" | "dart" | "xcodebuild"
        | "xcrun" | "pod" | "swift" | "ruby" | "bundle" | "gem" | "rails" | "php" | "composer"
        | "artisan" | "elixir" | "mix" | "iex" | "zig" | "dotnet"
        // Package managers
        | "brew" | "apt" | "apt-get" | "dpkg" | "dnf" | "yum" | "pacman" | "yay" | "paru"
        | "apk" | "nix" | "nix-shell" | "nix-env" | "zypper" | "flatpak" | "snap" | "winget"
        | "choco" | "scoop" | "mise" | "asdf"
        // Unix / Network / System
        | "ssh" | "scp" | "sftp" | "rsync" | "curl" | "wget" | "xh" | "dig" | "nslookup" | "nc"
        | "ncat" | "nmap" | "ping" | "traceroute" | "netstat" | "ss" | "lsof" | "iptables"
        | "ufw" | "systemctl" | "journalctl" | "launchctl" | "service" | "tmux" | "screen"
        | "chmod" | "chown" | "mkdir" | "rmdir" | "rm" | "cp" | "mv" | "ln" | "touch" | "ls"
        | "ll" | "la" | "cd" | "pwd" | "echo" | "printf" | "grep" | "rg" | "ag" | "fd" | "fzf"
        | "sed" | "awk" | "jq" | "yq" | "xargs" | "tar" | "unzip" | "zip" | "gzip" | "gunzip"
        | "zstd" | "psql" | "mysql" | "sqlite3" | "redis-cli" | "mongosh" | "htop" | "btop"
        | "ps" | "pgrep" | "pkill" | "df" | "du" | "free" | "uname" | "whoami" | "export"
        | "unset" | "source" | "alias" | "vim" | "nvim" | "nano" | "emacs" | "code" | "cursor"
        | "zed" | "bat" | "eza" | "exa" | "tree" | "diff" | "patch" | "wc" | "tee" | "pbcopy"
        | "pbpaste" | "xclip" | "xsel" | "wl-copy" | "wl-paste" | "ffmpeg" | "ffprobe"
        | "magick" | "openssl" | "gpg" | "base64" | "shasum" | "sha256sum" | "md5sum"
        | "claude" | "codex" | "opencode" | "aider" | "ollama" | "sh" | "bash" | "zsh" | "fish"
    )
}

fn is_contextual_cli_command(cmd: &str, rest: &[&str]) -> bool {
    let Some(&first_arg) = rest.first() else {
        return false;
    };
    match cmd {
        "go" => matches!(
            first_arg,
            "run" | "build" | "test" | "mod" | "get" | "install" | "fmt" | "vet" | "doc" | "env"
                | "version" | "generate" | "work" | "tool" | "clean" | "list"
        ),
        "make" => {
            first_arg.starts_with('-')
                || (rest.len() == 1
                    && !first_arg.is_empty()
                    && !is_english_prose_second_word(first_arg)
                    && first_arg
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/')))
        }
        "find" => {
            first_arg == "."
                || first_arg == ".."
                || first_arg.starts_with('/')
                || first_arg.starts_with("./")
                || first_arg.starts_with("~/")
                || first_arg.starts_with('-')
        }
        "cat" | "head" | "tail" | "less" | "more" => {
            first_arg.starts_with('-')
                || first_arg.contains('/')
                || first_arg.contains('.')
                || first_arg.starts_with('~')
        }
        "kill" => {
            first_arg.starts_with('-') || first_arg.chars().all(|c| c.is_ascii_digit())
        }
        "open" => {
            first_arg == "."
                || first_arg == ".."
                || first_arg.starts_with('-')
                || first_arg.starts_with('/')
                || first_arg.starts_with("./")
                || first_arg.starts_with("~/")
                || first_arg.starts_with("http://")
                || first_arg.starts_with("https://")
        }
        _ => false,
    }
}

fn is_english_prose_second_word(tok: &str) -> bool {
    matches!(
        tok.to_ascii_lowercase().as_str(),
        "is" | "was"
            | "are"
            | "were"
            | "will"
            | "can"
            | "should"
            | "would"
            | "could"
            | "has"
            | "have"
            | "had"
            | "does"
            | "did"
            | "to"
            | "the"
            | "a"
            | "an"
            | "for"
            | "with"
            | "that"
            | "this"
            | "and"
            | "or"
            | "but"
            | "not"
            | "in"
            | "on"
            | "of"
            | "sure"
            | "it"
    )
}

fn is_plain_doc_or_source_ext(tok: &str) -> bool {
    let lower = tok.to_ascii_lowercase();
    [
        ".md", ".txt", ".rs", ".toml", ".json", ".yaml", ".yml", ".ts", ".tsx", ".js", ".jsx",
        ".css", ".html", ".xml", ".png", ".jpg", ".jpeg", ".gif", ".svg", ".pdf", ".lock",
    ]
    .iter()
    .any(|ext| lower.ends_with(ext))
}

fn looks_like_prose_ending(s: &str, last_tok: &str) -> bool {
    let Some(last_ch) = s.chars().last() else {
        return true;
    };
    if matches!(last_ch, '?' | '!' | ',') {
        return true;
    }
    if last_ch == '.' {
        // Allow paths like `code .`, `git add .`, `cd ..`, `go test ./...`, `./foo.sh`.
        let is_dot_path = last_tok == "."
            || last_tok == ".."
            || last_tok.ends_with("/.")
            || last_tok.ends_with("/..")
            || last_tok.ends_with("/...");
        if !is_dot_path {
            return true;
        }
    }
    false
}

/// Returns `true` if `raw` looks like a shell command invocation.
/// When `after_explicit_prompt` is `true` (e.g. `$ ...` or `❯ ...`), unknown lowercase
/// command names with arguments or flags are also accepted.
fn looks_like_command(raw: &str, after_explicit_prompt: bool) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return false;
    }

    let tokens: Vec<&str> = trimmed.split_whitespace().collect();
    if tokens.is_empty() {
        return false;
    }

    let mut idx = 0;
    let mut saw_env_or_wrapper = false;
    while idx < tokens.len() && (is_env_assignment(tokens[idx]) || is_command_wrapper(tokens[idx]))
    {
        saw_env_or_wrapper = true;
        idx += 1;
    }
    if idx >= tokens.len() {
        return false;
    }

    let cmd = tokens[idx];
    let rest = &tokens[idx + 1..];

    // Reject obvious prose endings on standalone lines.
    if !after_explicit_prompt && looks_like_prose_ending(trimmed, tokens[tokens.len() - 1]) {
        return false;
    }

    // Relative or absolute executable invocation (e.g. `./gradlew test`, `./run.sh`).
    if cmd.starts_with("./") || cmd.starts_with("../") {
        let name = cmd.trim_start_matches("./").trim_start_matches("../");
        if name.is_empty() {
            return false;
        }
        return !rest.is_empty() || !is_plain_doc_or_source_ext(cmd);
    }

    if is_known_cli_command(cmd) {
        if rest.is_empty() {
            return saw_env_or_wrapper || is_standalone_single_command(cmd);
        }
        if !after_explicit_prompt && is_english_prose_second_word(rest[0]) {
            return false;
        }
        return true;
    }

    if is_contextual_cli_command(cmd, rest) {
        return true;
    }

    // After an explicit shell prompt (`$ `, `❯ `, `% `), accept plausible command names
    // (lowercase identifier/path, not a bare number like `$ 50.00`).
    if after_explicit_prompt {
        let valid_cmd = cmd
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c == '/' || c == '~')
            && cmd.chars().all(|c| {
                c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '/' | '~')
            });
        return valid_cmd && (!rest.is_empty() || saw_env_or_wrapper || cmd.contains('/'));
    }

    false
}

/// Strip an optional leading `$ `, `❯ `, `% `, or `# ` inside backticks, returning
/// `(offset_in_chars, remaining_slice)`.
fn strip_inline_prompt_prefix(chars: &[char]) -> usize {
    if chars.len() >= 2 && matches!(chars[0], '$' | '❯' | '%' | '#') && chars[1] == ' ' {
        let mut off = 2;
        while off < chars.len() && chars[off] == ' ' {
            off += 1;
        }
        off
    } else {
        0
    }
}

/// Detect an inline backticked command (e.g. `` `cargo test --locked` ``) covering `col`.
fn detect_backtick_command_at(chars: &[char], col: usize) -> Option<(usize, usize, String)> {
    let mut i = 0;
    let mut open_pos: Option<usize> = None;

    while i < chars.len() {
        if chars[i] == '`' {
            // Skip multi-backtick fences (e.g. ```).
            let run_start = i;
            while i < chars.len() && chars[i] == '`' {
                i += 1;
            }
            if i - run_start > 1 {
                open_pos = None;
                continue;
            }

            if let Some(open) = open_pos.take() {
                let close = run_start;
                if col > open && col < close {
                    let mut s = open + 1;
                    let mut e = close;
                    while s < e && chars[s].is_whitespace() {
                        s += 1;
                    }
                    while e > s && chars[e - 1].is_whitespace() {
                        e -= 1;
                    }
                    let prompt_off = strip_inline_prompt_prefix(&chars[s..e]);
                    let had_prompt = prompt_off > 0;
                    s += prompt_off;
                    if s < e && col >= s && col < e {
                        let cmd: String = chars[s..e].iter().collect();
                        if looks_like_command(&cmd, had_prompt) {
                            return Some((s, e - 1, cmd));
                        }
                    }
                    return None;
                }
            } else {
                open_pos = Some(run_start);
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Detect a prompt-prefixed command line (`$ cmd`, `❯ cmd`, `% cmd`, `user@host$ cmd`, `> cmd`)
/// or a standalone line starting with a known CLI command covering `col`.
fn detect_line_command_at(chars: &[char], col: usize) -> Option<(usize, usize, String)> {
    // Strip optional leading whitespace and a single TUI left box border.
    let mut left = 0;
    while left < chars.len() && chars[left].is_whitespace() {
        left += 1;
    }
    if left < chars.len() && is_box_border(chars[left]) {
        left += 1;
        while left < chars.len() && chars[left].is_whitespace() {
            left += 1;
        }
    }

    // Stop before a trailing TUI right box border and trim trailing whitespace.
    let mut right = chars.len();
    while right > left && chars[right - 1].is_whitespace() {
        right -= 1;
    }
    if right > left && is_box_border(chars[right - 1]) {
        right -= 1;
        while right > left && chars[right - 1].is_whitespace() {
            right -= 1;
        }
    }

    if left >= right || col < left || col >= right {
        return None;
    }

    // 1. Direct prompt prefix at start of content: `$ `, `❯ `, `% `, or `> `.
    if right - left >= 2
        && matches!(chars[left], '$' | '❯' | '%' | '>')
        && chars[left + 1] == ' '
    {
        let explicit_prompt = chars[left] != '>';
        let mut cmd_start = left + 2;
        while cmd_start < right && chars[cmd_start].is_whitespace() {
            cmd_start += 1;
        }
        if cmd_start < right && col >= cmd_start && col < right {
            let cmd: String = chars[cmd_start..right].iter().collect();
            if looks_like_command(&cmd, explicit_prompt) {
                return Some((cmd_start, right - 1, cmd));
            }
        }
        return None;
    }

    // 2. Shell prompt with path/host prefix before `❯ ` (e.g. `~/proj ❯ cargo test`)
    //    or non-whitespace prefix ending in `$ ` / `% ` (e.g. `user@host:~/proj$ git status`).
    let scan_limit = right.min(left + 48);
    for idx in (left + 1)..scan_limit {
        if chars[idx] == '❯' && idx + 1 < right && chars[idx + 1] == ' ' {
            let mut cmd_start = idx + 2;
            while cmd_start < right && chars[cmd_start].is_whitespace() {
                cmd_start += 1;
            }
            if cmd_start < right && col >= cmd_start && col < right {
                let cmd: String = chars[cmd_start..right].iter().collect();
                if looks_like_command(&cmd, true) {
                    return Some((cmd_start, right - 1, cmd));
                }
            }
            return None;
        }
    }
    // Check `prefix$ cmd` or `prefix% cmd` where `prefix` has no spaces (like `user@host:~/dir$`).
    let mut tok_end = left;
    while tok_end < scan_limit && !chars[tok_end].is_whitespace() {
        tok_end += 1;
    }
    if tok_end > left + 1
        && tok_end < right
        && matches!(chars[tok_end - 1], '$' | '%')
        && chars[tok_end] == ' '
    {
        let mut cmd_start = tok_end + 1;
        while cmd_start < right && chars[cmd_start].is_whitespace() {
            cmd_start += 1;
        }
        if cmd_start < right && col >= cmd_start && col < right {
            let cmd: String = chars[cmd_start..right].iter().collect();
            if looks_like_command(&cmd, true) {
                return Some((cmd_start, right - 1, cmd));
            }
        }
        return None;
    }

    // 3. Standalone CLI command line (e.g. `cargo test --locked`, `git status`, `./run.sh`).
    let cmd: String = chars[left..right].iter().collect();
    if looks_like_command(&cmd, false) {
        return Some((left, right - 1, cmd));
    }

    None
}

impl Perform for TerminalGrid {
    fn print(&mut self, c: char) {
        let width = char_display_width(c);
        if width == 0 {
            return;
        }
        self.last_printed = Some(c);

        if self.wrap_next {
            if self.auto_wrap {
                self.cursor_col = 0;
                self.line_feed();
            }
            self.wrap_next = false;
        }

        if width == 2 {
            if self.cursor_col + 2 > self.cols {
                if self.auto_wrap {
                    let row = self.cursor_row;
                    let col = self.cursor_col;
                    self.clear_wide_overlap(row, col);
                    if row < self.rows && col < self.cols {
                        self.cells[row][col] = self.blank_cell();
                    }
                    self.cursor_col = 0;
                    self.line_feed();
                } else {
                    self.cursor_col = self.cols.saturating_sub(2);
                }
            }

            let row = self.cursor_row;
            let col = self.cursor_col;
            if row < self.rows && col + 1 < self.cols {
                if self.insert_mode {
                    let blank = self.blank_cell();
                    let r = &mut self.cells[row];
                    for _ in 0..2 {
                        r.pop();
                        r.insert(col, blank);
                    }
                    if let Some(last) = r.last_mut() {
                        if last.flags & FLAG_WIDE != 0 {
                            *last = blank;
                        }
                    }
                }
                self.clear_wide_overlap(row, col);
                self.clear_wide_overlap(row, col + 1);
                let base_flags = self.cur_flags & !(FLAG_WIDE | FLAG_WIDE_CONT);
                self.cells[row][col] = Cell {
                    ch: c,
                    fg: self.cur_fg,
                    bg: self.cur_bg,
                    flags: base_flags | FLAG_WIDE,
                    hyperlink_id: self.cur_hyperlink,
                };
                self.cells[row][col + 1] = Cell {
                    ch: '\0',
                    fg: self.cur_fg,
                    bg: self.cur_bg,
                    flags: base_flags | FLAG_WIDE_CONT,
                    hyperlink_id: self.cur_hyperlink,
                };
            }

            if self.cursor_col + 2 >= self.cols {
                self.cursor_col = self.cols - 1;
                if self.auto_wrap {
                    self.wrap_next = true;
                }
            } else {
                self.cursor_col += 2;
            }
            return;
        }

        let row = self.cursor_row;
        let col = self.cursor_col;
        if row < self.rows && col < self.cols {
            if self.insert_mode {
                let blank = self.blank_cell();
                let r = &mut self.cells[row];
                r.pop();
                r.insert(col, blank);
                if let Some(last) = r.last_mut() {
                    if last.flags & FLAG_WIDE != 0 {
                        *last = blank;
                    }
                }
            }
            self.clear_wide_overlap(row, col);
            self.cells[row][col] = Cell {
                ch: c,
                fg: self.cur_fg,
                bg: self.cur_bg,
                flags: self.cur_flags & !(FLAG_WIDE | FLAG_WIDE_CONT),
                hyperlink_id: self.cur_hyperlink,
            };
        }

        if self.cursor_col + 1 >= self.cols {
            if self.auto_wrap {
                self.wrap_next = true;
            }
        } else {
            self.cursor_col += 1;
        }
    }

    fn execute(&mut self, byte: u8) {
        match byte {
            0x07 => {
                self.bell_rung = true;
            }
            b'\r' => {
                self.cursor_col = 0;
                self.wrap_next = false;
            }
            b'\n' | 0x0b | 0x0c => {
                self.line_feed();
            }
            0x08 => {
                self.wrap_next = false;
                self.cursor_col = self.cursor_col.saturating_sub(1);
            }
            b'\t' => {
                self.wrap_next = false;
                let next = ((self.cursor_col / 8) + 1) * 8;
                self.cursor_col = next.min(self.cols - 1);
            }
            _ => {}
        }
    }

    fn csi_dispatch(&mut self, params: &Params, intermediates: &[u8], _ignore: bool, action: char) {
        let private = intermediates.first() == Some(&b'?');

        if private {
            match action {
                'h' | 'l' => {
                    let enable = action == 'h';
                    for p in params.iter() {
                        match p.first().copied().unwrap_or(0) {
                            1 => self.app_cursor_keys = enable,
                            7 => {
                                self.auto_wrap = enable;
                                if !enable {
                                    self.wrap_next = false;
                                }
                            }
                            25 => self.cursor_visible = enable,
                            47 | 1047 | 1049 => {
                                if enable {
                                    self.enter_alt_screen();
                                } else {
                                    self.leave_alt_screen();
                                }
                            }
                            1000 | 1002 | 1003 => {
                                let bit = match p[0] {
                                    1000 => 1,
                                    1002 => 2,
                                    _ => 4,
                                };
                                if enable {
                                    self.mouse_modes |= bit;
                                } else {
                                    self.mouse_modes &= !bit;
                                }
                            }
                            1006 => self.mouse_sgr = enable,
                            2004 => self.bracketed_paste = enable,
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        // Prefixed CSI (`>`, `<`, `=`, ...) is not a standard sequence; ignore it
        // rather than misreading e.g. `CSI > 4 m` as SGR or `CSI < u` as restore-cursor.
        if !intermediates.is_empty() {
            return;
        }

        match action {
            'h' | 'l' => {
                let enable = action == 'h';
                for p in params.iter() {
                    if p.first().copied().unwrap_or(0) == 4 {
                        self.insert_mode = enable;
                    }
                }
            }
            'A' => {
                let n = param_or(params, 0, 1);
                self.cursor_row = self.cursor_row.saturating_sub(n);
                self.wrap_next = false;
            }
            'B' | 'e' => {
                let n = param_or(params, 0, 1);
                self.cursor_row = (self.cursor_row + n).min(self.rows - 1);
                self.wrap_next = false;
            }
            'C' | 'a' => {
                let n = param_or(params, 0, 1);
                self.cursor_col = (self.cursor_col + n).min(self.cols - 1);
                self.wrap_next = false;
            }
            'D' => {
                let n = param_or(params, 0, 1);
                self.cursor_col = self.cursor_col.saturating_sub(n);
                self.wrap_next = false;
            }
            'E' => {
                let n = param_or(params, 0, 1);
                self.cursor_row = (self.cursor_row + n).min(self.rows - 1);
                self.cursor_col = 0;
                self.wrap_next = false;
            }
            'F' => {
                let n = param_or(params, 0, 1);
                self.cursor_row = self.cursor_row.saturating_sub(n);
                self.cursor_col = 0;
                self.wrap_next = false;
            }
            'G' | '`' => {
                let col = param_or(params, 0, 1).saturating_sub(1);
                self.cursor_col = col.min(self.cols - 1);
                self.wrap_next = false;
            }
            'I' => {
                let n = param_or(params, 0, 1);
                self.wrap_next = false;
                let next = ((self.cursor_col / 8) + n) * 8;
                self.cursor_col = next.min(self.cols - 1);
            }
            'Z' => {
                let n = param_or(params, 0, 1);
                self.wrap_next = false;
                let cur_stop = self.cursor_col / 8;
                let target_stop = if self.cursor_col % 8 == 0 {
                    cur_stop.saturating_sub(n)
                } else {
                    cur_stop.saturating_sub(n.saturating_sub(1))
                };
                self.cursor_col = target_stop * 8;
            }
            'b' => {
                if let Some(ch) = self.last_printed {
                    let n = param_or(params, 0, 1).min(self.cols.saturating_mul(self.rows));
                    for _ in 0..n {
                        self.print(ch);
                    }
                }
            }
            'd' => {
                let row = param_or(params, 0, 1).saturating_sub(1);
                self.cursor_row = row.min(self.rows - 1);
                self.wrap_next = false;
            }
            'H' | 'f' => {
                let row = param_or(params, 0, 1).saturating_sub(1);
                let col = param_or(params, 1, 1).saturating_sub(1);
                self.cursor_row = row.min(self.rows - 1);
                self.cursor_col = col.min(self.cols - 1);
                self.wrap_next = false;
            }
            'J' => {
                let mode = param_raw(params, 0, 0);
                let blank = self.blank_cell();
                match mode {
                    0 => {
                        self.clear_wide_overlap(self.cursor_row, self.cursor_col);
                        for c in self.cursor_col..self.cols {
                            self.cells[self.cursor_row][c] = blank;
                        }
                        for r in (self.cursor_row + 1)..self.rows {
                            self.cells[r].fill(blank);
                        }
                    }
                    1 => {
                        for r in 0..self.cursor_row {
                            self.cells[r].fill(blank);
                        }
                        let end = self.cursor_col.min(self.cols - 1);
                        self.clear_wide_overlap(self.cursor_row, end);
                        for c in 0..=end {
                            self.cells[self.cursor_row][c] = blank;
                        }
                    }
                    2 => {
                        for r in 0..self.rows {
                            self.cells[r].fill(blank);
                        }
                    }
                    3 => {
                        self.scrollback.clear();
                        self.scroll_offset = 0;
                    }
                    _ => {}
                }
            }
            'K' => {
                let mode = param_raw(params, 0, 0);
                let blank = self.blank_cell();
                let r = self.cursor_row;
                match mode {
                    0 => {
                        self.clear_wide_overlap(r, self.cursor_col);
                        for c in self.cursor_col..self.cols {
                            self.cells[r][c] = blank;
                        }
                    }
                    1 => {
                        let end = self.cursor_col.min(self.cols - 1);
                        self.clear_wide_overlap(r, end);
                        for c in 0..=end {
                            self.cells[r][c] = blank;
                        }
                    }
                    2 => {
                        self.cells[r].fill(blank);
                    }
                    _ => {}
                }
            }
            'L' => {
                let n = param_or(params, 0, 1);
                self.wrap_next = false;
                if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
                    self.cursor_col = 0;
                    let blank = self.blank_cell();
                    let count = n.min(self.scroll_bottom - self.cursor_row + 1);
                    for _ in 0..count {
                        self.cells.remove(self.scroll_bottom);
                        self.cells.insert(self.cursor_row, vec![blank; self.cols]);
                    }
                }
            }
            'M' => {
                let n = param_or(params, 0, 1);
                self.wrap_next = false;
                if self.cursor_row >= self.scroll_top && self.cursor_row <= self.scroll_bottom {
                    self.cursor_col = 0;
                    let blank = self.blank_cell();
                    let count = n.min(self.scroll_bottom - self.cursor_row + 1);
                    for _ in 0..count {
                        self.cells.remove(self.cursor_row);
                        self.cells.insert(self.scroll_bottom, vec![blank; self.cols]);
                    }
                }
            }
            '@' => {
                self.wrap_next = false;
                let n = param_or(params, 0, 1).min(self.cols - self.cursor_col);
                self.clear_wide_overlap(self.cursor_row, self.cursor_col);
                let blank = self.blank_cell();
                let row = &mut self.cells[self.cursor_row];
                for _ in 0..n {
                    row.pop();
                    row.insert(self.cursor_col, blank);
                }
                if let Some(last) = row.last_mut() {
                    if last.flags & FLAG_WIDE != 0 {
                        *last = blank;
                    }
                }
            }
            'P' => {
                self.wrap_next = false;
                let n = param_or(params, 0, 1).min(self.cols - self.cursor_col);
                self.clear_wide_overlap(self.cursor_row, self.cursor_col);
                if self.cursor_col + n < self.cols {
                    self.clear_wide_overlap(self.cursor_row, self.cursor_col + n);
                }
                let blank = self.blank_cell();
                let row = &mut self.cells[self.cursor_row];
                for _ in 0..n {
                    row.remove(self.cursor_col);
                    row.push(blank);
                }
            }
            'X' => {
                self.wrap_next = false;
                let n = param_or(params, 0, 1);
                let blank = self.blank_cell();
                let end = (self.cursor_col + n).min(self.cols);
                self.clear_wide_overlap(self.cursor_row, self.cursor_col);
                if end > 0 && end < self.cols {
                    self.clear_wide_overlap(self.cursor_row, end - 1);
                }
                for c in self.cursor_col..end {
                    self.cells[self.cursor_row][c] = blank;
                }
            }
            'S' => {
                let n = param_or(params, 0, 1);
                self.scroll_up_region(n);
            }
            'T' => {
                let n = param_or(params, 0, 1);
                self.scroll_down_region(n);
            }
            'r' => {
                let top = param_or(params, 0, 1).saturating_sub(1);
                let bottom = param_or(params, 1, self.rows).saturating_sub(1);
                if top < bottom && bottom < self.rows {
                    self.scroll_top = top;
                    self.scroll_bottom = bottom;
                } else {
                    self.scroll_top = 0;
                    self.scroll_bottom = self.rows - 1;
                }
                self.cursor_row = 0;
                self.cursor_col = 0;
                self.wrap_next = false;
            }
            's' => {
                self.saved_cursor = self.snapshot_cursor();
            }
            'u' => {
                let saved = self.saved_cursor;
                self.apply_saved_cursor(saved);
            }
            'm' => self.apply_sgr(params),
            'n' => match param_raw(params, 0, 0) {
                5 => self.pending_responses.push(b"\x1b[0n".to_vec()),
                6 => {
                    let resp = format!("\x1b[{};{}R", self.cursor_row + 1, self.cursor_col + 1);
                    self.pending_responses.push(resp.into_bytes());
                }
                _ => {}
            },
            'c' => {
                if intermediates.is_empty() {
                    self.pending_responses.push(b"\x1b[?62;c".to_vec());
                }
            }
            _ => {}
        }
    }

    fn esc_dispatch(&mut self, _intermediates: &[u8], _ignore: bool, byte: u8) {
        match byte {
            b'M' => self.reverse_index(),
            b'D' => self.line_feed(),
            b'E' => {
                self.cursor_col = 0;
                self.line_feed();
            }
            b'7' => self.saved_cursor = self.snapshot_cursor(),
            b'8' => {
                let saved = self.saved_cursor;
                self.apply_saved_cursor(saved);
            }
            b'c' => {
                let cols = self.cols;
                let rows = self.rows;
                self.alt_cells = None;
                self.cells = vec![vec![Cell::default(); cols]; rows];
                self.cursor_row = 0;
                self.cursor_col = 0;
                self.cursor_visible = true;
                self.saved_cursor = SavedCursor::default();
                self.alt_saved_cursor = SavedCursor::default();
                self.wrap_next = false;
                self.auto_wrap = true;
                self.insert_mode = false;
                self.last_printed = None;
                self.cur_fg = ColorSpec::DefaultFg;
                self.cur_bg = ColorSpec::DefaultBg;
                self.cur_flags = 0;
                self.cur_hyperlink = 0;
                self.scroll_top = 0;
                self.scroll_bottom = rows - 1;
                self.bracketed_paste = false;
                self.app_cursor_keys = false;
                self.mouse_sgr = false;
                self.mouse_modes = 0;
            }
            _ => {}
        }
    }

    fn osc_dispatch(&mut self, params: &[&[u8]], _bell_terminated: bool) {
        let Some(first) = params.first() else {
            return;
        };
        let code = std::str::from_utf8(first).unwrap_or("");
        match code {
            "0" | "2" => {
                if let Some(title_bytes) = params.get(1) {
                    if let Ok(t) = std::str::from_utf8(title_bytes) {
                        if !t.is_empty() {
                            self.title = t.to_string();
                        }
                    }
                }
            }
            "7" => {
                if let Some(uri_bytes) = params.get(1) {
                    if let Ok(uri) = std::str::from_utf8(uri_bytes) {
                        // Parse file://hostname/path
                        if let Some(rest) = uri.strip_prefix("file://") {
                            if let Some(idx) = rest.find('/') {
                                self.cwd = rest[idx..].to_string();
                            }
                        }
                    }
                }
            }
            "8" => {
                // OSC 8 ; params ; URI ST
                let uri = params
                    .get(2)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("");
                self.cur_hyperlink = self.intern_hyperlink(uri);
            }
            "9" => {
                // OSC 9 ; message ST (iTerm2 / Claude Code / Codex notifications).
                // Ignore ConEmu progress sequences (`OSC 9 ; 4 ; state ; progress`).
                let first_arg = params
                    .get(1)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("");
                let is_conemu_progress = first_arg == "4" && params.len() >= 3;
                if !is_conemu_progress {
                    let msg = params[1..]
                        .iter()
                        .filter_map(|b| std::str::from_utf8(b).ok())
                        .collect::<Vec<_>>()
                        .join(";");
                    let trimmed = msg.trim();
                    if !trimmed.is_empty() {
                        self.last_notification = Some(trimmed.to_string());
                    }
                }
            }
            "99" => {
                // OSC 99 ; metadata ; payload ST (Kitty desktop notifications).
                let payload = params
                    .get(2)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("")
                    .trim();
                if !payload.is_empty() {
                    self.last_notification = Some(payload.to_string());
                }
            }
            "777" => {
                let kind = params
                    .get(1)
                    .and_then(|b| std::str::from_utf8(b).ok())
                    .unwrap_or("");
                match kind {
                    "notify" => {
                        let title = params
                            .get(2)
                            .and_then(|b| std::str::from_utf8(b).ok())
                            .unwrap_or("")
                            .trim();
                        let body = params
                            .get(3)
                            .and_then(|b| std::str::from_utf8(b).ok())
                            .unwrap_or("")
                            .trim();
                        let combined = match (title.is_empty(), body.is_empty()) {
                            (false, false) => format!("{title}: {body}"),
                            (false, true) => title.to_string(),
                            (true, false) => body.to_string(),
                            (true, true) => String::new(),
                        };
                        if !combined.is_empty() {
                            self.last_notification = Some(combined);
                        }
                    }
                    "git" => {
                        self.git_branch = params
                            .get(2)
                            .and_then(|b| std::str::from_utf8(b).ok())
                            .unwrap_or("")
                            .to_string();
                    }
                    "hist_updated" => {
                        self.history_dirty = true;
                    }
                    "comp_close" => {
                        self.completion_popup = None;
                    }
                    "comp_open" => {
                        let selected = params
                            .get(2)
                            .and_then(|b| std::str::from_utf8(b).ok())
                            .and_then(|s| s.parse::<usize>().ok())
                            .unwrap_or(0);
                        let raw_items = params
                            .get(3)
                            .and_then(|b| std::str::from_utf8(b).ok())
                            .unwrap_or("");
                        let mut items = Vec::new();
                        for part in raw_items.split('|') {
                            if let Some((badge, label)) = part.split_once(':') {
                                let decoded = decode_osc_field(label);
                                if !decoded.is_empty() {
                                    items.push(PopupEntry {
                                        kind: CompletionKind::from_badge(badge),
                                        label: decoded,
                                    });
                                }
                            }
                        }
                        if items.is_empty() {
                            self.completion_popup = None;
                        } else {
                            let selected = selected.min(items.len() - 1);
                            self.completion_popup = Some(PopupState { items, selected });
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn hook(&mut self, _params: &Params, _intermediates: &[u8], _ignore: bool, _action: char) {}
    fn put(&mut self, _byte: u8) {}
    fn unhook(&mut self) {}
}

#[cfg(test)]
mod ux_tests {
    use super::*;

    fn feed(grid: &mut TerminalGrid, s: &str) {
        let mut parser = vte::Parser::new();
        parser.advance(grid, s.as_bytes());
    }

    #[test]
    fn bell_sets_flag() {
        let mut g = TerminalGrid::new(40, 5, 100);
        assert!(!g.bell_rung);
        feed(&mut g, "hello\x07world");
        assert!(g.bell_rung);
    }

    #[test]
    fn search_finds_scrollback_and_live_matches_and_scrolls() {
        let mut g = TerminalGrid::new(40, 3, 100);
        feed(&mut g, "alpha one\r\n");
        feed(&mut g, "beta two\r\n");
        feed(&mut g, "ALPHA three\r\n");
        feed(&mut g, "gamma four\r\n");
        feed(&mut g, "alpha five");

        assert!(g.scrollback.len() >= 2);
        let ci = g.search("alpha", false);
        assert_eq!(ci.len(), 3);
        let cs = g.search("alpha", true);
        assert_eq!(cs.len(), 2);

        g.scroll_to_abs_row(ci[0].abs_row);
        assert!(g.scroll_offset > 0);
        assert_eq!(g.abs_row_for_vis_row(0), ci[0].abs_row);
    }

    #[test]
    fn url_at_detects_plain_text_and_balanced_parens() {
        let mut g = TerminalGrid::new(80, 3, 100);
        feed(
            &mut g,
            "see (https://en.wikipedia.org/wiki/Rust_(lang)).",
        );
        let hit = g.url_at(0, 10).expect("should detect URL");
        assert_eq!(hit.2, "https://en.wikipedia.org/wiki/Rust_(lang)");
        assert!(g.url_at(0, 0).is_none());
    }

    #[test]
    fn url_at_detects_osc8_hyperlink() {
        let mut g = TerminalGrid::new(80, 3, 100);
        feed(
            &mut g,
            "click \x1b]8;;https://example.com/docs\x07here\x1b]8;;\x07 now",
        );
        let hit = g.url_at(0, 7).expect("should detect OSC 8 link");
        assert_eq!(hit, (6, 9, "https://example.com/docs".to_string()));
        assert!(g.url_at(0, 2).is_none());
        assert!(g.url_at(0, 11).is_none());
    }

    #[test]
    fn link_or_path_at_detects_dirs_files_bare_ls_and_line_col() {
        let base = std::env::temp_dir().join(format!(
            "itsadri_link_test_{}",
            std::process::id()
        ));
        let sub = base.join("sub");
        let file = sub.join("hello.rs");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&sub).expect("create temp sub dir");
        std::fs::write(&file, "fn main() {}").expect("create temp file");

        let mut g = TerminalGrid::new(140, 8, 100);
        feed(&mut g, "sub  sub/  missing_name  ..\r\n");
        feed(&mut g, "at sub/hello.rs:42:10 and b/sub/hello.rs\r\n");
        feed(&mut g, &format!("abs {} end\r\n", sub.display()));
        feed(&mut g, &format!("uri file://{}\r\n", file.display()));
        feed(&mut g, "see sub/hello.rs. and https://rust-lang.org\r\n");

        // Bare ls directory name & trailing slash
        assert_eq!(
            g.link_or_path_at(0, 1, Some(&base)),
            Some((0, 2, ClickTarget::Directory(sub.clone())))
        );
        assert_eq!(
            g.link_or_path_at(0, 6, Some(&base)),
            Some((5, 8, ClickTarget::Directory(sub.clone())))
        );
        // Non-existent token returns None
        assert!(g.link_or_path_at(0, 14, Some(&base)).is_none());
        // Parent dir ".."
        assert_eq!(
            g.link_or_path_at(0, 25, Some(&base)),
            Some((
                25,
                26,
                ClickTarget::Directory(base.parent().unwrap().to_path_buf())
            ))
        );

        // Relative path with :line:col suffix and git diff b/ prefix
        assert_eq!(
            g.link_or_path_at(1, 6, Some(&base)),
            Some((3, 20, ClickTarget::File(file.clone())))
        );
        assert_eq!(
            g.link_or_path_at(1, 30, Some(&base)),
            Some((26, 39, ClickTarget::File(file.clone())))
        );

        // Absolute path (even without cwd)
        assert_eq!(
            g.link_or_path_at(2, 6, None),
            Some((
                4,
                4 + sub.display().to_string().len() - 1,
                ClickTarget::Directory(sub.clone())
            ))
        );

        // file:// URL pointing to existing file
        assert_eq!(
            g.link_or_path_at(3, 10, None),
            Some((
                4,
                4 + format!("file://{}", file.display()).len() - 1,
                ClickTarget::File(file.clone())
            ))
        );

        // Trailing sentence period stripped + plain URL still works
        assert_eq!(
            g.link_or_path_at(4, 7, Some(&base)),
            Some((4, 15, ClickTarget::File(file.clone())))
        );
        assert_eq!(
            g.link_or_path_at(4, 28, Some(&base)),
            Some((22, 42, ClickTarget::Url("https://rust-lang.org".to_string())))
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn link_or_path_at_detects_commands_and_rejects_prose() {
        let mut g = TerminalGrid::new(120, 14, 100);
        // Row 0: inline backticks (two commands separated by prose, plus non-command identifier)
        feed(&mut g, "Run `cargo test --locked` or `$ git status` (not `ClickTarget`)\r\n");
        // Row 1: direct `$ ` prompt
        feed(&mut g, "  $ npm run dev\r\n");
        // Row 2: shell prompt with path + `❯ `
        feed(&mut g, "~/proj ❯ docker compose up -d\r\n");
        // Row 3: bash user@host:dir$ prompt
        feed(&mut g, "adri@mac:~/app$ ls -la\r\n");
        // Row 4: standalone CLI command line with indentation
        feed(&mut g, "    git add .\r\n");
        // Row 5: standalone relative executable script
        feed(&mut g, "./scripts/deploy.sh --prod\r\n");
        // Row 6: TUI boxed standalone command
        feed(&mut g, "│ go test ./... │\r\n");
        // Row 7: markdown blockquote (not a command)
        feed(&mut g, "> Note: this is a regular blockquote\r\n");
        // Row 8: prose starting with CLI tool name
        feed(&mut g, "git is not installed on this machine.\r\n");
        // Row 9: prose starting with contextual command word
        feed(&mut g, "make sure the build passes before merging\r\n");
        // Row 10: dollar amount (not a prompt)
        feed(&mut g, "$ 50.00 total\r\n");
        // Row 11: contextual `make build`
        feed(&mut g, "make build\r\n");

        // Row 0: hovering inside first backticked command (including space at col 10)
        assert_eq!(
            g.link_or_path_at(0, 10, None),
            Some((5, 23, ClickTarget::Command("cargo test --locked".to_string())))
        );
        // Hovering prose between the two backtick spans returns None
        assert_eq!(g.link_or_path_at(0, 26, None), None);
        // Hovering second backticked command strips leading `$ `
        assert_eq!(
            g.link_or_path_at(0, 35, None),
            Some((32, 41, ClickTarget::Command("git status".to_string())))
        );
        // Hovering non-command identifier in backticks returns None
        assert_eq!(g.link_or_path_at(0, 52, None), None);

        // Row 1: `$ npm run dev`
        assert_eq!(
            g.link_or_path_at(1, 6, None),
            Some((4, 14, ClickTarget::Command("npm run dev".to_string())))
        );
        // Hovering before command on `$ ` returns None
        assert_eq!(g.link_or_path_at(1, 2, None), None);

        // Row 2: `~/proj ❯ docker compose up -d`
        assert_eq!(
            g.link_or_path_at(2, 12, None),
            Some((9, 28, ClickTarget::Command("docker compose up -d".to_string())))
        );

        // Row 3: `adri@mac:~/app$ ls -la`
        assert_eq!(
            g.link_or_path_at(3, 18, None),
            Some((16, 21, ClickTarget::Command("ls -la".to_string())))
        );

        // Row 4: `    git add .`
        assert_eq!(
            g.link_or_path_at(4, 6, None),
            Some((4, 12, ClickTarget::Command("git add .".to_string())))
        );

        // Row 5: `./scripts/deploy.sh --prod`
        assert_eq!(
            g.link_or_path_at(5, 4, None),
            Some((0, 25, ClickTarget::Command("./scripts/deploy.sh --prod".to_string())))
        );

        // Row 6: `│ go test ./... │`
        assert_eq!(
            g.link_or_path_at(6, 5, None),
            Some((2, 14, ClickTarget::Command("go test ./...".to_string())))
        );

        // Rows 7-10: prose / blockquote / currency rejected
        assert_eq!(g.link_or_path_at(7, 5, None), None);
        assert_eq!(g.link_or_path_at(8, 2, None), None);
        assert_eq!(g.link_or_path_at(9, 2, None), None);
        assert_eq!(g.link_or_path_at(10, 4, None), None);

        // Row 11: `make build`
        assert_eq!(
            g.link_or_path_at(11, 3, None),
            Some((0, 9, ClickTarget::Command("make build".to_string())))
        );
    }

    #[test]
    fn wide_chars_occupy_two_cells_wrap_at_edge_and_clean_overwrites() {
        let mut g = TerminalGrid::new(6, 4, 10);
        // "ab" (cols 0,1) + "中" (cols 2,3) + "c" (col 4) -> cursor at col 5
        feed(&mut g, "ab中c");
        assert_eq!(g.cursor_row, 0);
        assert_eq!(g.cursor_col, 5);
        assert_eq!(g.cells[0][2].ch, '中');
        assert_ne!(g.cells[0][2].flags & FLAG_WIDE, 0);
        assert_ne!(g.cells[0][3].flags & FLAG_WIDE_CONT, 0);
        assert_eq!(g.cells[0][4].ch, 'c');

        // Printing another wide char at col 5 (only 1 cell left) wraps to row 1 col 0..1
        feed(&mut g, "文x");
        assert_eq!(g.cells[0][5].ch, ' ');
        assert_eq!(g.cells[1][0].ch, '文');
        assert_ne!(g.cells[1][0].flags & FLAG_WIDE, 0);
        assert_ne!(g.cells[1][1].flags & FLAG_WIDE_CONT, 0);
        assert_eq!(g.cells[1][2].ch, 'x');
        assert_eq!(g.cursor_row, 1);
        assert_eq!(g.cursor_col, 3);

        // extract_text omits continuation sentinel cells
        assert_eq!(g.extract_text((0, 0), (1, 5)), "ab中c\n文x");

        // Overwriting the right half of '中' at (0,3) clears the orphaned left half at (0,2)
        feed(&mut g, "\x1b[1;4HZ");
        assert_eq!(g.cells[0][2].ch, ' ');
        assert_eq!(g.cells[0][2].flags & FLAG_WIDE, 0);
        assert_eq!(g.cells[0][3].ch, 'Z');
    }

    #[test]
    fn zero_width_chars_do_not_advance_cursor_or_cause_early_wrap() {
        let mut g = TerminalGrid::new(5, 3, 10);
        // Combining acute accent + variation selector + ZWSP must not consume cells
        feed(&mut g, "e\u{0301}\u{26A0}\u{FE0F}ab\u{200B}c");
        assert_eq!(g.cursor_row, 0);
        assert_eq!(g.cursor_col, 4);
        assert_eq!(g.extract_text((0, 0), (0, 4)), "e\u{26A0}abc");
        assert_eq!(g.extract_text((1, 0), (1, 4)), "");
    }

    #[test]
    fn decawm_disables_auto_wrap_at_right_margin() {
        let mut g = TerminalGrid::new(5, 3, 10);
        feed(&mut g, "\x1b[?7lABCDEFG");
        assert_eq!(g.cursor_row, 0);
        assert_eq!(g.cursor_col, 4);
        assert_eq!(g.extract_text((0, 0), (0, 4)), "ABCDG");
        assert_eq!(g.extract_text((1, 0), (1, 4)), "");

        // Re-enabling auto-wrap resumes wrapping
        feed(&mut g, "\x1b[?7h\r\n123456");
        assert_eq!(g.cursor_row, 2);
        assert_eq!(g.extract_text((1, 0), (2, 4)), "12345\n6");
    }

    #[test]
    fn rep_cht_cbt_irm_and_il_dl_cursor_col_reset() {
        let mut g = TerminalGrid::new(20, 4, 10);
        // REP: repeat '─' 4 more times -> 5 dashes
        feed(&mut g, "─\x1b[4b");
        assert_eq!(g.cursor_col, 5);
        assert_eq!(g.extract_text((0, 0), (0, 19)), "─────");

        // CHT / CBT: advance 2 tab stops (col 5 -> 8 -> 16), then back 1 tab stop (-> 8)
        feed(&mut g, "\x1b[2I");
        assert_eq!(g.cursor_col, 16);
        feed(&mut g, "\x1b[1Z");
        assert_eq!(g.cursor_col, 8);

        // IL resets cursor_col to 0 (prevents leaving huge leading gap on inserted line)
        feed(&mut g, "\x1b[1LHi");
        assert_eq!(g.cursor_col, 2);
        assert_eq!(g.extract_text((0, 0), (0, 19)), "Hi");

        // IRM (CSI 4 h) inserts rather than overwrites
        feed(&mut g, "\x1b[1;2H\x1b[4hX\x1b[4l");
        assert_eq!(g.extract_text((0, 0), (0, 19)), "HXi");
    }

    #[test]
    fn colon_sgr_subparams_and_save_restore_cursor_preserve_state() {
        let mut g = TerminalGrid::new(5, 3, 10);
        // Curly underline (4:3) must NOT set italic; colon truecolor (38:2::r:g:b) must set RGB
        feed(&mut g, "\x1b[4:3;38:2::10:20:30;58:2::255:0:0mA");
        let cell = g.cells[0][0];
        assert_ne!(cell.flags & FLAG_UNDERLINE, 0);
        assert_eq!(cell.flags & FLAG_ITALIC, 0);
        assert_eq!(cell.flags & FLAG_DIM, 0);
        assert_eq!(cell.fg, ColorSpec::TrueColor(Rgb::new(10, 20, 30)));

        // Save cursor at col 1, trigger wrap_next at col 4, then restore cursor:
        // restored cursor must NOT wrap on the next printed char.
        feed(&mut g, "\x1b7BCDE\x1b8Z");
        assert_eq!(g.cursor_row, 0);
        assert_eq!(g.cells[0][1].ch, 'Z');
    }

    #[test]
    fn captures_osc_notifications_and_ignores_conemu_progress() {
        let mut g = TerminalGrid::new(20, 4, 10);
        assert_eq!(g.last_notification, None);

        // ConEmu progress OSC 9;4;1;50 must be ignored
        feed(&mut g, "\x1b]9;4;1;50\x07");
        assert_eq!(g.last_notification, None);

        // OSC 9 notification
        feed(&mut g, "\x1b]9;Claude needs your permission\x07");
        assert_eq!(
            g.last_notification.as_deref(),
            Some("Claude needs your permission")
        );

        // OSC 777;notify
        feed(&mut g, "\x1b]777;notify;Codex;Task completed\x1b\\");
        assert_eq!(g.last_notification.as_deref(), Some("Codex: Task completed"));

        // OSC 99 (Kitty)
        feed(&mut g, "\x1b]99;i=1;Waiting for approval\x1b\\");
        assert_eq!(g.last_notification.as_deref(), Some("Waiting for approval"));
    }
}
