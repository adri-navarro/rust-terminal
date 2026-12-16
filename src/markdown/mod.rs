//! Markdown parsing and document AST for the built-in `.md` viewer.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::path::{Path, PathBuf};

/// Returns `true` if `path` has a Markdown file extension (`.md`, `.markdown`, `.mdx`, `.mkd`).
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdx" | "mkd"
            )
        })
}

/// Resolves a Markdown link target relative to the currently open document's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedLink {
    Url(String),
    MarkdownFile(PathBuf),
    OtherFile(PathBuf),
}

pub fn resolve_markdown_link(raw: &str, current_file: &Path) -> Option<ResolvedLink> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    if trimmed.starts_with("http://")
        || trimmed.starts_with("https://")
        || trimmed.starts_with("mailto:")
    {
        return Some(ResolvedLink::Url(trimmed.to_string()));
    }
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let no_frag = rest.split(['#', '?']).next().unwrap_or(rest);
        let decoded = percent_decode(no_frag);
        let p = PathBuf::from(decoded);
        return if is_markdown_path(&p) {
            Some(ResolvedLink::MarkdownFile(p))
        } else {
            Some(ResolvedLink::OtherFile(p))
        };
    }

    // Relative or absolute local path (strip #anchor / ?query).
    let no_frag = trimmed.split(['#', '?']).next().unwrap_or(trimmed);
    if no_frag.is_empty() {
        return None;
    }
    let decoded = percent_decode(no_frag);
    let candidate = if decoded.starts_with('/') {
        PathBuf::from(decoded)
    } else if let Some(rest) = decoded.strip_prefix("~/") {
        dirs::home_dir()?.join(rest)
    } else {
        current_file.parent()?.join(decoded)
    };

    if is_markdown_path(&candidate) {
        Some(ResolvedLink::MarkdownFile(candidate))
    } else {
        Some(ResolvedLink::OtherFile(candidate))
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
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
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MdSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
    pub code: bool,
    pub link: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMarker {
    Bullet,
    Ordered(u64),
    Task(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MdBlock {
    Heading {
        level: u8,
        spans: Vec<MdSpan>,
    },
    Paragraph {
        spans: Vec<MdSpan>,
    },
    CodeBlock {
        lang: Option<String>,
        code: String,
    },
    ListItem {
        depth: usize,
        marker: ListMarker,
        spans: Vec<MdSpan>,
    },
    BlockQuote {
        blocks: Vec<MdBlock>,
    },
    Rule,
    Table {
        headers: Vec<Vec<MdSpan>>,
        rows: Vec<Vec<Vec<MdSpan>>>,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MarkdownDoc {
    pub blocks: Vec<MdBlock>,
}

/// Concatenates the plain text of a slice of spans.
pub fn plain_text_of_spans(spans: &[MdSpan]) -> String {
    let mut out = String::new();
    for s in spans {
        out.push_str(&s.text);
    }
    out
}

#[derive(Default)]
struct InlineStyle {
    bold: u32,
    italic: u32,
    strikethrough: u32,
    link: Option<String>,
}

impl InlineStyle {
    fn push_text(&self, target: &mut Vec<MdSpan>, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        let bold = self.bold > 0;
        let italic = self.italic > 0;
        let strikethrough = self.strikethrough > 0;
        if let Some(last) = target.last_mut() {
            if last.bold == bold
                && last.italic == italic
                && last.strikethrough == strikethrough
                && last.code == code
                && last.link == self.link
            {
                last.text.push_str(text);
                return;
            }
        }
        target.push(MdSpan {
            text: text.to_string(),
            bold,
            italic,
            strikethrough,
            code,
            link: self.link.clone(),
        });
    }
}

enum ListKind {
    Unordered,
    Ordered(u64),
}

struct TableBuilder {
    headers: Vec<Vec<MdSpan>>,
    rows: Vec<Vec<Vec<MdSpan>>>,
    in_head: bool,
    current_row: Vec<Vec<MdSpan>>,
    current_cell: Vec<MdSpan>,
}

impl TableBuilder {
    fn new() -> Self {
        Self {
            headers: Vec::new(),
            rows: Vec::new(),
            in_head: false,
            current_row: Vec::new(),
            current_cell: Vec::new(),
        }
    }
}

/// Parses a Markdown string into a structured `MarkdownDoc`.
pub fn parse_markdown(input: &str) -> MarkdownDoc {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(input, options);

    let mut root_blocks: Vec<MdBlock> = Vec::new();
    // Stack of open blockquote block lists. When non-empty, new blocks append to the top.
    let mut quote_stack: Vec<Vec<MdBlock>> = Vec::new();
    let mut list_stack: Vec<ListKind> = Vec::new();

    let mut style = InlineStyle::default();
    let mut active_heading: Option<(u8, Vec<MdSpan>)> = None;
    let mut active_para: Option<Vec<MdSpan>> = None;
    let mut active_code: Option<(Option<String>, String)> = None;
    // Stack of open list items: (depth, marker, spans, flushed)
    let mut item_stack: Vec<(usize, ListMarker, Vec<MdSpan>, bool)> = Vec::new();
    let mut active_table: Option<TableBuilder> = None;

    let push_block = |block: MdBlock,
                      quote_stack: &mut Vec<Vec<MdBlock>>,
                      root_blocks: &mut Vec<MdBlock>| {
        if let Some(top) = quote_stack.last_mut() {
            top.push(block);
        } else {
            root_blocks.push(block);
        }
    };

    let flush_current_item = |item_stack: &mut Vec<(usize, ListMarker, Vec<MdSpan>, bool)>,
                              quote_stack: &mut Vec<Vec<MdBlock>>,
                              root_blocks: &mut Vec<MdBlock>| {
        if let Some((depth, marker, spans, flushed)) = item_stack.last_mut() {
            if !*flushed && !spans.is_empty() {
                let block = MdBlock::ListItem {
                    depth: *depth,
                    marker: *marker,
                    spans: std::mem::take(spans),
                };
                *flushed = true;
                push_block(block, quote_stack, root_blocks);
            }
        }
    };

    for event in parser {
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    let lvl = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        HeadingLevel::H3 => 3,
                        HeadingLevel::H4 => 4,
                        HeadingLevel::H5 => 5,
                        HeadingLevel::H6 => 6,
                    };
                    active_heading = Some((lvl, Vec::new()));
                }
                Tag::Paragraph => {
                    if item_stack.is_none_or_flushed() {
                        active_para = Some(Vec::new());
                    }
                }
                Tag::CodeBlock(kind) => {
                    flush_current_item(&mut item_stack, &mut quote_stack, &mut root_blocks);
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => {
                            let first = info.split_whitespace().next().unwrap_or("").trim();
                            if first.is_empty() {
                                None
                            } else {
                                Some(first.to_string())
                            }
                        }
                        CodeBlockKind::Indented => None,
                    };
                    active_code = Some((lang, String::new()));
                }
                Tag::BlockQuote(_) => {
                    flush_current_item(&mut item_stack, &mut quote_stack, &mut root_blocks);
                    quote_stack.push(Vec::new());
                }
                Tag::List(start) => {
                    flush_current_item(&mut item_stack, &mut quote_stack, &mut root_blocks);
                    let kind = match start {
                        Some(n) => ListKind::Ordered(n),
                        None => ListKind::Unordered,
                    };
                    list_stack.push(kind);
                }
                Tag::Item => {
                    let depth = list_stack.len().saturating_sub(1);
                    let marker = match list_stack.last_mut() {
                        Some(ListKind::Ordered(n)) => {
                            let cur = *n;
                            *n += 1;
                            ListMarker::Ordered(cur)
                        }
                        _ => ListMarker::Bullet,
                    };
                    item_stack.push((depth, marker, Vec::new(), false));
                }
                Tag::Strong => style.bold += 1,
                Tag::Emphasis => style.italic += 1,
                Tag::Strikethrough => style.strikethrough += 1,
                Tag::Link { dest_url, .. } => {
                    style.link = Some(dest_url.to_string());
                }
                Tag::Table(_) => {
                    flush_current_item(&mut item_stack, &mut quote_stack, &mut root_blocks);
                    active_table = Some(TableBuilder::new());
                }
                Tag::TableHead => {
                    if let Some(t) = active_table.as_mut() {
                        t.in_head = true;
                        t.current_row.clear();
                    }
                }
                Tag::TableRow => {
                    if let Some(t) = active_table.as_mut() {
                        t.current_row.clear();
                    }
                }
                Tag::TableCell => {
                    if let Some(t) = active_table.as_mut() {
                        t.current_cell.clear();
                    }
                }
                _ => {}
            },
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => {
                    if let Some((level, spans)) = active_heading.take() {
                        push_block(
                            MdBlock::Heading { level, spans },
                            &mut quote_stack,
                            &mut root_blocks,
                        );
                    }
                }
                TagEnd::Paragraph => {
                    if let Some(spans) = active_para.take() {
                        if !spans.is_empty() {
                            push_block(
                                MdBlock::Paragraph { spans },
                                &mut quote_stack,
                                &mut root_blocks,
                            );
                        }
                    } else if let Some((_, _, spans, flushed)) = item_stack.last_mut() {
                        if !*flushed && !spans.is_empty() {
                            // Paragraph inside a list item; if another paragraph follows in the
                            // same item, flush this item now so the next one becomes a paragraph.
                            let _ = spans;
                        }
                    }
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, mut code)) = active_code.take() {
                        if code.ends_with('\n') {
                            code.pop();
                        }
                        push_block(
                            MdBlock::CodeBlock { lang, code },
                            &mut quote_stack,
                            &mut root_blocks,
                        );
                    }
                }
                TagEnd::BlockQuote(_) => {
                    if let Some(blocks) = quote_stack.pop() {
                        if !blocks.is_empty() {
                            push_block(
                                MdBlock::BlockQuote { blocks },
                                &mut quote_stack,
                                &mut root_blocks,
                            );
                        }
                    }
                }
                TagEnd::List(_) => {
                    list_stack.pop();
                }
                TagEnd::Item => {
                    if let Some((depth, marker, spans, flushed)) = item_stack.pop() {
                        if !flushed && !spans.is_empty() {
                            push_block(
                                MdBlock::ListItem {
                                    depth,
                                    marker,
                                    spans,
                                },
                                &mut quote_stack,
                                &mut root_blocks,
                            );
                        }
                    }
                }
                TagEnd::Strong => style.bold = style.bold.saturating_sub(1),
                TagEnd::Emphasis => style.italic = style.italic.saturating_sub(1),
                TagEnd::Strikethrough => style.strikethrough = style.strikethrough.saturating_sub(1),
                TagEnd::Link => style.link = None,
                TagEnd::TableCell => {
                    if let Some(t) = active_table.as_mut() {
                        let cell = std::mem::take(&mut t.current_cell);
                        if t.in_head {
                            t.headers.push(cell);
                        } else {
                            t.current_row.push(cell);
                        }
                    }
                }
                TagEnd::TableHead => {
                    if let Some(t) = active_table.as_mut() {
                        t.in_head = false;
                    }
                }
                TagEnd::TableRow => {
                    if let Some(t) = active_table.as_mut() {
                        if !t.in_head {
                            let row = std::mem::take(&mut t.current_row);
                            t.rows.push(row);
                        }
                    }
                }
                TagEnd::Table => {
                    if let Some(t) = active_table.take() {
                        push_block(
                            MdBlock::Table {
                                headers: t.headers,
                                rows: t.rows,
                            },
                            &mut quote_stack,
                            &mut root_blocks,
                        );
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some((_, ref mut code)) = active_code {
                    code.push_str(&text);
                } else if let Some(t) = active_table.as_mut() {
                    style.push_text(&mut t.current_cell, &text, false);
                } else if let Some((_, ref mut spans)) = active_heading {
                    style.push_text(spans, &text, false);
                } else if let Some(ref mut spans) = active_para {
                    style.push_text(spans, &text, false);
                } else if let Some((_, _, spans, flushed)) = item_stack.last_mut() {
                    if !*flushed {
                        style.push_text(spans, &text, false);
                    }
                }
            }
            Event::Code(code_text) => {
                if let Some(t) = active_table.as_mut() {
                    style.push_text(&mut t.current_cell, &code_text, true);
                } else if let Some((_, ref mut spans)) = active_heading {
                    style.push_text(spans, &code_text, true);
                } else if let Some(ref mut spans) = active_para {
                    style.push_text(spans, &code_text, true);
                } else if let Some((_, _, spans, flushed)) = item_stack.last_mut() {
                    if !*flushed {
                        style.push_text(spans, &code_text, true);
                    }
                }
            }
            Event::SoftBreak => {
                if let Some((_, ref mut code)) = active_code {
                    code.push('\n');
                } else if let Some(t) = active_table.as_mut() {
                    style.push_text(&mut t.current_cell, " ", false);
                } else if let Some((_, ref mut spans)) = active_heading {
                    style.push_text(spans, " ", false);
                } else if let Some(ref mut spans) = active_para {
                    style.push_text(spans, " ", false);
                } else if let Some((_, _, spans, flushed)) = item_stack.last_mut() {
                    if !*flushed {
                        style.push_text(spans, " ", false);
                    }
                }
            }
            Event::HardBreak => {
                if let Some((_, ref mut code)) = active_code {
                    code.push('\n');
                } else if let Some(ref mut spans) = active_para {
                    style.push_text(spans, "\n", false);
                } else if let Some((_, _, spans, flushed)) = item_stack.last_mut() {
                    if !*flushed {
                        style.push_text(spans, "\n", false);
                    }
                }
            }
            Event::Rule => {
                flush_current_item(&mut item_stack, &mut quote_stack, &mut root_blocks);
                push_block(MdBlock::Rule, &mut quote_stack, &mut root_blocks);
            }
            Event::TaskListMarker(checked) => {
                if let Some((_, marker, _, _)) = item_stack.last_mut() {
                    *marker = ListMarker::Task(checked);
                }
            }
            _ => {}
        }
    }

    MarkdownDoc {
        blocks: root_blocks,
    }
}

trait ItemStackExt {
    fn is_none_or_flushed(&self) -> bool;
}

impl ItemStackExt for Vec<(usize, ListMarker, Vec<MdSpan>, bool)> {
    fn is_none_or_flushed(&self) -> bool {
        self.last().is_none_or(|(_, _, _, flushed)| *flushed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_markdown_extensions_case_insensitively() {
        assert!(is_markdown_path(Path::new("README.md")));
        assert!(is_markdown_path(Path::new("/tmp/NOTES.MD")));
        assert!(is_markdown_path(Path::new("doc.markdown")));
        assert!(is_markdown_path(Path::new("page.mdx")));
        assert!(!is_markdown_path(Path::new("main.rs")));
        assert!(!is_markdown_path(Path::new("Makefile")));
    }

    #[test]
    fn parses_headings_inline_styles_and_links() {
        let doc = parse_markdown("# Title\n\nHello **bold** and `code` with [link](https://example.com).");
        assert_eq!(doc.blocks.len(), 2);
        match &doc.blocks[0] {
            MdBlock::Heading { level, spans } => {
                assert_eq!(*level, 1);
                assert_eq!(plain_text_of_spans(spans), "Title");
            }
            other => panic!("expected heading, got {other:?}"),
        }
        match &doc.blocks[1] {
            MdBlock::Paragraph { spans } => {
                assert!(spans.iter().any(|s| s.bold && s.text == "bold"));
                assert!(spans.iter().any(|s| s.code && s.text == "code"));
                assert!(spans
                    .iter()
                    .any(|s| s.link.as_deref() == Some("https://example.com") && s.text == "link"));
            }
            other => panic!("expected paragraph, got {other:?}"),
        }
    }

    #[test]
    fn parses_lists_tasks_code_quotes_and_tables() {
        let md = "\
- [x] Done task
- [ ] Open task

```rust
fn main() {}
```

> Quoted line

---

| Col A | Col B |
| --- | --- |
| 1 | 2 |
";
        let doc = parse_markdown(md);
        assert!(doc
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::ListItem { marker: ListMarker::Task(true), .. })));
        assert!(doc
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::ListItem { marker: ListMarker::Task(false), .. })));
        assert!(doc.blocks.iter().any(|b| matches!(
            b,
            MdBlock::CodeBlock { lang: Some(l), code } if l == "rust" && code == "fn main() {}"
        )));
        assert!(doc
            .blocks
            .iter()
            .any(|b| matches!(b, MdBlock::BlockQuote { .. })));
        assert!(doc.blocks.iter().any(|b| matches!(b, MdBlock::Rule)));
        assert!(doc.blocks.iter().any(|b| matches!(
            b,
            MdBlock::Table { headers, rows } if headers.len() == 2 && rows.len() == 1
        )));
    }

    #[test]
    fn resolves_relative_and_file_links() {
        let cur = Path::new("/Users/adri/docs/guide.md");
        assert_eq!(
            resolve_markdown_link("https://rust-lang.org", cur),
            Some(ResolvedLink::Url("https://rust-lang.org".into()))
        );
        assert_eq!(
            resolve_markdown_link("./other.md#section", cur),
            Some(ResolvedLink::MarkdownFile(PathBuf::from(
                "/Users/adri/docs/./other.md"
            )))
        );
        assert_eq!(
            resolve_markdown_link("file:///tmp/plan.md#L10-L20", cur),
            Some(ResolvedLink::MarkdownFile(PathBuf::from("/tmp/plan.md")))
        );
        assert_eq!(resolve_markdown_link("#local-anchor", cur), None);
    }
}
