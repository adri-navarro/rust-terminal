//! Pure domain model for saved `.env` files and lossless `.env` parsing/serialization.
//!
//! Contains zero I/O or UI dependencies.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum EnvEditorError {
    #[error("Path cannot be empty")]
    EmptyPath,
    #[error("Env file not found (id={0})")]
    NotFound(u64),
    #[error("Env file list storage error: {0}")]
    Storage(String),
    #[error("I/O error: {0}")]
    Io(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvFileEntry {
    pub id: u64,
    #[serde(default)]
    pub name: String,
    pub path: String,
}

impl EnvFileEntry {
    /// Label shown in the UI: the trimmed name if set, otherwise `<parent>/<file>` or the path.
    pub fn display_name(&self) -> String {
        let name = self.name.trim();
        if !name.is_empty() {
            return name.to_string();
        }
        let p = Path::new(self.path.trim());
        match (p.parent().and_then(|d| d.file_name()), p.file_name()) {
            (Some(parent), Some(file)) => {
                format!("{}/{}", parent.to_string_lossy(), file.to_string_lossy())
            }
            (None, Some(file)) => file.to_string_lossy().into_owned(),
            _ => self.path.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), EnvEditorError> {
        if self.path.trim().is_empty() {
            return Err(EnvEditorError::EmptyPath);
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteStyle {
    None,
    Single,
    Double,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvVar {
    pub export_prefix: bool,
    pub key: String,
    pub value: String,
    pub quote: QuoteStyle,
    /// Trailing inline comment including its leading whitespace (e.g. `" # db port"`).
    pub inline_comment: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvLine {
    /// Blank lines, `# comments`, or any non-assignment line preserved verbatim.
    Raw(String),
    /// A `KEY=VALUE` (or `export KEY=VALUE`) assignment line.
    Var(EnvVar),
}

/// Lossless representation of a `.env` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvDocument {
    pub lines: Vec<EnvLine>,
    pub trailing_newline: bool,
}

impl EnvDocument {
    pub fn empty() -> Self {
        Self {
            lines: Vec::new(),
            trailing_newline: true,
        }
    }

    pub fn parse(content: &str) -> Self {
        if content.is_empty() {
            return Self::empty();
        }
        let trailing_newline = content.ends_with('\n');
        let mut lines = Vec::new();
        for raw_line in content.lines() {
            // Strip Windows CR if present
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if let Some(var) = parse_env_line(line) {
                lines.push(EnvLine::Var(var));
            } else {
                lines.push(EnvLine::Raw(line.to_string()));
            }
        }
        Self {
            lines,
            trailing_newline,
        }
    }

    pub fn serialize(&self) -> String {
        if self.lines.is_empty() {
            return String::new();
        }
        let mut out = Vec::with_capacity(self.lines.len());
        for line in &self.lines {
            match line {
                EnvLine::Raw(s) => out.push(s.clone()),
                EnvLine::Var(v) => out.push(format_env_var(v)),
            }
        }
        let mut joined = out.join("\n");
        if self.trailing_newline || !joined.is_empty() {
            joined.push('\n');
        }
        joined
    }

    /// Returns all variable entries in order.
    pub fn vars(&self) -> Vec<&EnvVar> {
        self.lines
            .iter()
            .filter_map(|l| match l {
                EnvLine::Var(v) => Some(v),
                EnvLine::Raw(_) => None,
            })
            .collect()
    }

    pub fn var_count(&self) -> usize {
        self.lines
            .iter()
            .filter(|l| matches!(l, EnvLine::Var(_)))
            .count()
    }

    pub fn var_at(&self, var_idx: usize) -> Option<&EnvVar> {
        self.lines
            .iter()
            .filter_map(|l| match l {
                EnvLine::Var(v) => Some(v),
                EnvLine::Raw(_) => None,
            })
            .nth(var_idx)
    }

    pub fn var_at_mut(&mut self, var_idx: usize) -> Option<&mut EnvVar> {
        self.lines
            .iter_mut()
            .filter_map(|l| match l {
                EnvLine::Var(v) => Some(v),
                EnvLine::Raw(_) => None,
            })
            .nth(var_idx)
    }

    /// Appends a new variable line and returns its 0-based variable index.
    pub fn push_var(&mut self, key: String, value: String) -> usize {
        self.lines.push(EnvLine::Var(EnvVar {
            export_prefix: false,
            key,
            value,
            quote: QuoteStyle::None,
            inline_comment: None,
        }));
        self.var_count() - 1
    }

    /// Removes the `var_idx`-th variable from the document.
    pub fn remove_var(&mut self, var_idx: usize) -> bool {
        let mut seen = 0usize;
        let mut line_pos = None;
        for (i, line) in self.lines.iter().enumerate() {
            if matches!(line, EnvLine::Var(_)) {
                if seen == var_idx {
                    line_pos = Some(i);
                    break;
                }
                seen += 1;
            }
        }
        if let Some(pos) = line_pos {
            self.lines.remove(pos);
            true
        } else {
            false
        }
    }

    /// Returns the set of non-empty keys that appear more than once.
    pub fn duplicate_keys(&self) -> HashSet<String> {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for line in &self.lines {
            if let EnvLine::Var(v) = line {
                let k = v.key.trim();
                if !k.is_empty() {
                    *counts.entry(k).or_insert(0) += 1;
                }
            }
        }
        counts
            .into_iter()
            .filter_map(|(k, c)| if c > 1 { Some(k.to_string()) } else { None })
            .collect()
    }
}

fn parse_env_line(line: &str) -> Option<EnvVar> {
    let trimmed_start = line.trim_start();
    if trimmed_start.is_empty() || trimmed_start.starts_with('#') {
        return None;
    }

    let (export_prefix, rest) = if let Some(after) = trimmed_start.strip_prefix("export") {
        if after.starts_with(char::is_whitespace) {
            (true, after.trim_start())
        } else {
            (false, trimmed_start)
        }
    } else {
        (false, trimmed_start)
    };

    let eq_pos = rest.find('=')?;
    let key = rest[..eq_pos].trim();
    if key.is_empty() || key.chars().any(char::is_whitespace) {
        return None;
    }

    let rhs = &rest[eq_pos + 1..];
    let (value, quote, inline_comment) = parse_env_value(rhs);

    Some(EnvVar {
        export_prefix,
        key: key.to_string(),
        value,
        quote,
        inline_comment,
    })
}

fn parse_env_value(rhs: &str) -> (String, QuoteStyle, Option<String>) {
    let trimmed = rhs.trim_start();
    if let Some(after_open) = trimmed.strip_prefix('"') {
        // Double-quoted value with basic escape support
        let mut out = String::new();
        let mut chars = after_open.char_indices().peekable();
        let mut closed_at = None;
        while let Some((idx, ch)) = chars.next() {
            if ch == '\\' {
                if let Some(&(_, next_ch)) = chars.peek() {
                    chars.next();
                    match next_ch {
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        other => {
                            out.push('\\');
                            out.push(other);
                        }
                    }
                } else {
                    out.push('\\');
                }
            } else if ch == '"' {
                closed_at = Some(idx + 1);
                break;
            } else {
                out.push(ch);
            }
        }
        if let Some(end) = closed_at {
            let tail = &after_open[end..];
            let comment = if tail.trim_start().starts_with('#') {
                Some(tail.to_string())
            } else {
                None
            };
            return (out, QuoteStyle::Double, comment);
        }
        // Unclosed quote: fall back to raw unquoted
        return (trimmed.to_string(), QuoteStyle::None, None);
    }

    if let Some(after_open) = trimmed.strip_prefix('\'') {
        if let Some(end) = after_open.find('\'') {
            let val = &after_open[..end];
            let tail = &after_open[end + 1..];
            let comment = if tail.trim_start().starts_with('#') {
                Some(tail.to_string())
            } else {
                None
            };
            return (val.to_string(), QuoteStyle::Single, comment);
        }
        return (trimmed.to_string(), QuoteStyle::None, None);
    }

    // Unquoted value: an inline `#` preceded by whitespace starts a comment.
    let mut prev_ws = false;
    for (idx, ch) in rhs.char_indices() {
        if ch == '#' && prev_ws {
            let val_part = rhs[..idx].trim_end();
            let ws_start = val_part.len();
            let comment = rhs[ws_start..].to_string();
            return (val_part.trim_start().to_string(), QuoteStyle::None, Some(comment));
        }
        prev_ws = ch.is_whitespace();
    }

    (rhs.trim().to_string(), QuoteStyle::None, None)
}

fn needs_quoting(val: &str) -> bool {
    if val.is_empty() {
        return false;
    }
    if val.starts_with(char::is_whitespace) || val.ends_with(char::is_whitespace) {
        return true;
    }
    val.chars().any(|c| matches!(c, '#' | '"' | '\'' | '\n' | '\r' | '\t' | ' '))
}

fn escape_double_quoted(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out
}

fn format_env_var(v: &EnvVar) -> String {
    let prefix = if v.export_prefix { "export " } else { "" };
    let key = v.key.trim();
    let val_str = match v.quote {
        QuoteStyle::Single if !v.value.contains('\'') && !v.value.contains('\n') => {
            format!("'{}'", v.value)
        }
        QuoteStyle::Double => format!("\"{}\"", escape_double_quoted(&v.value)),
        QuoteStyle::None if !needs_quoting(&v.value) => v.value.clone(),
        _ => format!("\"{}\"", escape_double_quoted(&v.value)),
    };
    match &v.inline_comment {
        Some(comment) => format!("{prefix}{key}={val_str}{comment}"),
        None => format!("{prefix}{key}={val_str}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_serialize_preserves_comments_blanks_export_and_quotes() {
        let src = "\
# Database config
DATABASE_URL=\"postgres://user:pass@localhost:5432/app\"

export PORT=8080 # server port
SECRET='hello world'
PLAIN=abc123
";
        let doc = EnvDocument::parse(src);
        assert_eq!(doc.var_count(), 4);
        assert_eq!(doc.var_at(0).unwrap().key, "DATABASE_URL");
        assert_eq!(doc.var_at(0).unwrap().value, "postgres://user:pass@localhost:5432/app");
        assert_eq!(doc.var_at(0).unwrap().quote, QuoteStyle::Double);

        assert!(doc.var_at(1).unwrap().export_prefix);
        assert_eq!(doc.var_at(1).unwrap().key, "PORT");
        assert_eq!(doc.var_at(1).unwrap().value, "8080");
        assert_eq!(doc.var_at(1).unwrap().inline_comment.as_deref(), Some(" # server port"));

        assert_eq!(doc.var_at(2).unwrap().key, "SECRET");
        assert_eq!(doc.var_at(2).unwrap().value, "hello world");
        assert_eq!(doc.var_at(2).unwrap().quote, QuoteStyle::Single);

        assert_eq!(doc.var_at(3).unwrap().key, "PLAIN");
        assert_eq!(doc.var_at(3).unwrap().value, "abc123");

        assert_eq!(doc.serialize(), src);
    }

    #[test]
    fn add_edit_delete_variables_and_auto_quote_spaces() {
        let mut doc = EnvDocument::parse("# Header\nFOO=bar\n");
        doc.var_at_mut(0).unwrap().value = "hello world".to_string();
        let idx = doc.push_var("API_KEY".to_string(), "sk_123".to_string());
        assert_eq!(idx, 1);
        assert_eq!(doc.serialize(), "# Header\nFOO=\"hello world\"\nAPI_KEY=sk_123\n");

        assert!(doc.remove_var(0));
        assert_eq!(doc.var_count(), 1);
        assert_eq!(doc.serialize(), "# Header\nAPI_KEY=sk_123\n");
    }

    #[test]
    fn detects_duplicate_keys() {
        let doc = EnvDocument::parse("A=1\nB=2\nA=3\n");
        let dups = doc.duplicate_keys();
        assert!(dups.contains("A"));
        assert!(!dups.contains("B"));
    }

    #[test]
    fn entry_display_name_falls_back_to_parent_and_filename() {
        let e = EnvFileEntry {
            id: 1,
            name: String::new(),
            path: "/Users/adri/StudioProjects/my-app/.env.local".to_string(),
        };
        assert_eq!(e.display_name(), "my-app/.env.local");

        let named = EnvFileEntry {
            id: 2,
            name: "  Backend Prod  ".to_string(),
            path: "/tmp/.env".to_string(),
        };
        assert_eq!(named.display_name(), "Backend Prod");
    }
}
