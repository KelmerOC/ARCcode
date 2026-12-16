//! Lightweight zero-dependency Markdown block & inline parser/renderer for `iced 0.14.0`.
//! Supports headings (`#`/`##`/`###`), fenced code blocks (```` ``` ````), bullet/numbered lists,
//! and inline `**bold**`, `*italic*`, and `` `code` `` spans.

use arccode_core::ui_utils::ThemePackDef;
use iced::font::{Style as FontStyle, Weight};
use iced::widget::{column, container, rich_text, row, span, text};
use iced::{Border, Element, Font, Length};

use crate::app::Message;
use crate::themes::rgb_to_color;

/// Parsed inline Markdown segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineSpan {
    Plain(String),
    Bold(String),
    Italic(String),
    Code(String),
}

/// Parsed top-level Markdown block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkdownBlock {
    Heading {
        level: u8,
        spans: Vec<InlineSpan>,
    },
    Paragraph {
        spans: Vec<InlineSpan>,
    },
    BulletItem {
        marker: String,
        spans: Vec<InlineSpan>,
    },
    CodeBlock {
        language: Option<String>,
        code: String,
    },
}

/// Parses Markdown text into structured blocks safely (never panics on unclosed markers).
pub fn parse_markdown_blocks(input: &str) -> Vec<MarkdownBlock> {
    let mut blocks = Vec::new();
    let mut paragraph_lines: Vec<String> = Vec::new();
    let mut in_code = false;
    let mut code_lang: Option<String> = None;
    let mut code_lines: Vec<String> = Vec::new();

    let flush_paragraph = |buf: &mut Vec<String>, out: &mut Vec<MarkdownBlock>| {
        if !buf.is_empty() {
            let joined = buf.join(" ");
            buf.clear();
            if !joined.trim().is_empty() {
                out.push(MarkdownBlock::Paragraph {
                    spans: parse_inline_spans(&joined),
                });
            }
        }
    };

    for raw_line in input.lines() {
        let trimmed_start = raw_line.trim_start();
        if let Some(fence_rest) = trimmed_start.strip_prefix("```") {
            if in_code {
                blocks.push(MarkdownBlock::CodeBlock {
                    language: code_lang.take(),
                    code: code_lines.join("\n"),
                });
                code_lines.clear();
                in_code = false;
            } else {
                flush_paragraph(&mut paragraph_lines, &mut blocks);
                let lang = fence_rest.trim();
                code_lang = (!lang.is_empty()).then(|| lang.to_string());
                in_code = true;
            }
            continue;
        }

        if in_code {
            code_lines.push(raw_line.to_string());
            continue;
        }

        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            continue;
        }

        if let Some(h) = parse_heading_line(trimmed) {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            blocks.push(h);
            continue;
        }

        if let Some(item) = parse_list_item(trimmed_start) {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            blocks.push(item);
            continue;
        }

        paragraph_lines.push(trimmed.to_string());
    }

    if in_code {
        blocks.push(MarkdownBlock::CodeBlock {
            language: code_lang,
            code: code_lines.join("\n"),
        });
    }
    flush_paragraph(&mut paragraph_lines, &mut blocks);

    blocks
}

fn parse_heading_line(trimmed: &str) -> Option<MarkdownBlock> {
    for (level, prefix) in [(3_u8, "### "), (2_u8, "## "), (1_u8, "# ")] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return Some(MarkdownBlock::Heading {
                level,
                spans: parse_inline_spans(rest.trim()),
            });
        }
    }
    None
}

fn parse_list_item(trimmed_start: &str) -> Option<MarkdownBlock> {
    if let Some(rest) = trimmed_start
        .strip_prefix("- ")
        .or_else(|| trimmed_start.strip_prefix("* "))
    {
        return Some(MarkdownBlock::BulletItem {
            marker: String::from("•"),
            spans: parse_inline_spans(rest.trim()),
        });
    }

    if let Some((num_part, rest)) = trimmed_start.split_once(". ")
        && !num_part.is_empty()
        && num_part.len() <= 3
        && num_part.bytes().all(|b| b.is_ascii_digit())
    {
        return Some(MarkdownBlock::BulletItem {
            marker: format!("{num_part}."),
            spans: parse_inline_spans(rest.trim()),
        });
    }

    None
}

/// Parses inline `**bold**`, `*italic*`, and `` `code` `` spans cleanly.
pub fn parse_inline_spans(text_in: &str) -> Vec<InlineSpan> {
    let mut out = Vec::new();
    let mut plain = String::new();
    let chars: Vec<char> = text_in.chars().collect();
    let mut i = 0usize;

    let flush_plain = |buf: &mut String, out_vec: &mut Vec<InlineSpan>| {
        if !buf.is_empty() {
            out_vec.push(InlineSpan::Plain(std::mem::take(buf)));
        }
    };

    while i < chars.len() {
        // Inline code: `...`
        if chars[i] == '`'
            && let Some(end) = find_closing_char(&chars, i + 1, '`')
        {
            flush_plain(&mut plain, &mut out);
            let inner: String = chars[i + 1..end].iter().collect();
            out.push(InlineSpan::Code(inner));
            i = end + 1;
            continue;
        }

        // Bold: **...**
        if i + 1 < chars.len()
            && chars[i] == '*'
            && chars[i + 1] == '*'
            && let Some(end) = find_closing_double_star(&chars, i + 2)
        {
            flush_plain(&mut plain, &mut out);
            let inner: String = chars[i + 2..end].iter().collect();
            out.push(InlineSpan::Bold(inner));
            i = end + 2;
            continue;
        }

        // Italic: *...*
        if chars[i] == '*'
            && let Some(end) = find_closing_char(&chars, i + 1, '*')
        {
            flush_plain(&mut plain, &mut out);
            let inner: String = chars[i + 1..end].iter().collect();
            out.push(InlineSpan::Italic(inner));
            i = end + 1;
            continue;
        }

        plain.push(chars[i]);
        i += 1;
    }

    flush_plain(&mut plain, &mut out);
    if out.is_empty() {
        out.push(InlineSpan::Plain(String::new()));
    }
    out
}

fn find_closing_char(chars: &[char], start: usize, target: char) -> Option<usize> {
    (start..chars.len()).find(|&idx| chars[idx] == target)
}

fn find_closing_double_star(chars: &[char], start: usize) -> Option<usize> {
    if start + 1 >= chars.len() {
        return None;
    }
    (start..chars.len() - 1).find(|&idx| chars[idx] == '*' && chars[idx + 1] == '*')
}

/// Renders Markdown blocks natively using `iced` (`rich_text`, monospace code blocks, headings, lists).
pub fn view_markdown<'a>(body: &str, pack: &ThemePackDef) -> Element<'a, Message> {
    let blocks = parse_markdown_blocks(body);
    let mut col = column![].spacing(6).width(Length::Fill);

    for block in blocks {
        match block {
            MarkdownBlock::Heading { level, spans } => {
                let size = match level {
                    1 => 18.0,
                    2 => 16.0,
                    _ => 15.0,
                };
                col = col.push(render_spans(spans, size, true, pack));
            }
            MarkdownBlock::Paragraph { spans } => {
                col = col.push(render_spans(spans, 14.0, false, pack));
            }
            MarkdownBlock::BulletItem { marker, spans } => {
                let item_row = row![
                    text(marker).size(14).color(rgb_to_color(pack.ui.accent)),
                    render_spans(spans, 14.0, false, pack),
                ]
                .spacing(8);
                col = col.push(container(item_row).padding([0, 6]));
            }
            MarkdownBlock::CodeBlock { language, code } => {
                let mut code_col = column![].spacing(4).width(Length::Fill);
                if let Some(lang) = language {
                    code_col = code_col.push(
                        text(lang)
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(rgb_to_color(pack.ui.text_muted)),
                    );
                }
                code_col = code_col.push(
                    text(code)
                        .size(13)
                        .font(Font::MONOSPACE)
                        .color(rgb_to_color(pack.ui.text_primary)),
                );
                let code_box = container(code_col).padding(8).width(Length::Fill).style({
                    let bg = rgb_to_color(pack.ui.background);
                    let border = rgb_to_color(pack.ui.border);
                    move |_t| container::Style {
                        background: Some(bg.into()),
                        border: Border {
                            color: border,
                            width: 1.0,
                            radius: 4.0.into(),
                        },
                        ..Default::default()
                    }
                });
                col = col.push(code_box);
            }
        }
    }

    col.into()
}

fn render_spans<'a>(
    spans_in: Vec<InlineSpan>,
    base_size: f32,
    force_bold: bool,
    pack: &ThemePackDef,
) -> Element<'a, Message> {
    let primary = rgb_to_color(pack.ui.text_primary);
    let accent = rgb_to_color(pack.ui.accent);
    let bold_font = Font {
        weight: Weight::Bold,
        ..Font::DEFAULT
    };
    let italic_font = Font {
        style: FontStyle::Italic,
        ..Font::DEFAULT
    };

    let iced_spans: Vec<iced::widget::text::Span<'a, (), Font>> = spans_in
        .into_iter()
        .map(|s| match s {
            InlineSpan::Plain(t) => {
                let sp = span::<(), Font>(t).size(base_size).color(primary);
                if force_bold { sp.font(bold_font) } else { sp }
            }
            InlineSpan::Bold(t) => span::<(), Font>(t)
                .size(base_size)
                .font(bold_font)
                .color(primary),
            InlineSpan::Italic(t) => {
                let font = if force_bold {
                    Font {
                        weight: Weight::Bold,
                        style: FontStyle::Italic,
                        ..Font::DEFAULT
                    }
                } else {
                    italic_font
                };
                span::<(), Font>(t)
                    .size(base_size)
                    .font(font)
                    .color(primary)
            }
            InlineSpan::Code(t) => span::<(), Font>(t)
                .size((base_size - 1.0).max(11.0))
                .font(Font::MONOSPACE)
                .color(accent),
        })
        .collect();

    rich_text::<(), Message, iced::Theme, iced::Renderer>(iced_spans).into()
}
