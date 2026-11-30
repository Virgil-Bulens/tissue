use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span, Text},
};

pub fn render(source: &str) -> Text<'static> {
    let mut lines = Vec::new();
    let mut current = Vec::new();
    let mut styles = vec![Style::default()];
    let mut lists: Vec<Option<u64>> = vec![];
    let mut links = Vec::new();
    let flush = |lines: &mut Vec<Line<'static>>, current: &mut Vec<Span<'static>>| {
        lines.push(Line::from(std::mem::take(current)));
    };
    for event in Parser::new_ext(
        source,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS,
    ) {
        let style = *styles.last().expect("base Markdown style");
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => {
                    styles.push(style.fg(Color::Cyan).add_modifier(Modifier::BOLD))
                }
                Tag::Emphasis => styles.push(style.add_modifier(Modifier::ITALIC)),
                Tag::Strong => styles.push(style.add_modifier(Modifier::BOLD)),
                Tag::Strikethrough => styles.push(style.add_modifier(Modifier::CROSSED_OUT)),
                Tag::CodeBlock(_) => styles.push(style.fg(Color::Yellow)),
                Tag::Link { dest_url, .. } => {
                    links.push(dest_url.into_string());
                    styles.push(style.fg(Color::Blue).add_modifier(Modifier::UNDERLINED));
                }
                Tag::Image { dest_url, .. } => {
                    current.push(Span::styled(format!("[image: {dest_url}] "), style));
                }
                Tag::BlockQuote(_) => current.push(Span::styled("> ", style.fg(Color::DarkGray))),
                Tag::List(start) => lists.push(start),
                Tag::Item => {
                    if !current.is_empty() {
                        flush(&mut lines, &mut current);
                    }
                    let indent = "  ".repeat(lists.len().saturating_sub(1));
                    let bullet = match lists.last_mut() {
                        Some(Some(number)) => {
                            let bullet = format!("{number}. ");
                            *number += 1;
                            bullet
                        }
                        _ => "- ".into(),
                    };
                    current.push(Span::raw(format!("{indent}{bullet}")));
                }
                Tag::TableHead => styles.push(style.add_modifier(Modifier::BOLD)),
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) | TagEnd::CodeBlock => {
                    styles.pop();
                    if !current.is_empty() {
                        flush(&mut lines, &mut current);
                    }
                    lines.push(Line::default());
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                    styles.pop();
                }
                TagEnd::Link => {
                    styles.pop();
                    if let Some(url) = links.pop() {
                        current.push(Span::styled(
                            format!(" ({url})"),
                            Style::default().fg(Color::DarkGray),
                        ));
                    }
                }
                TagEnd::Paragraph => {
                    if !current.is_empty() {
                        flush(&mut lines, &mut current);
                    }
                    lines.push(Line::default());
                }
                TagEnd::Item => {
                    if !current.is_empty() {
                        flush(&mut lines, &mut current);
                    }
                }
                TagEnd::List(_) => {
                    lists.pop();
                }
                TagEnd::TableCell => current.push(Span::raw(" | ")),
                TagEnd::TableHead => {
                    styles.pop();
                    flush(&mut lines, &mut current);
                }
                TagEnd::TableRow => flush(&mut lines, &mut current),
                TagEnd::Table => lines.push(Line::default()),
                _ => {}
            },
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                for (i, part) in text.split('\n').enumerate() {
                    if i > 0 {
                        flush(&mut lines, &mut current);
                    }
                    current.push(Span::styled(part.to_owned(), style));
                }
            }
            Event::Code(text) => {
                current.push(Span::styled(text.into_string(), style.fg(Color::Yellow)))
            }
            Event::SoftBreak => current.push(Span::raw(" ")),
            Event::HardBreak => flush(&mut lines, &mut current),
            Event::Rule => {
                if !current.is_empty() {
                    flush(&mut lines, &mut current);
                }
                lines.push(Line::styled(
                    "────────────────────",
                    Style::default().fg(Color::DarkGray),
                ));
            }
            Event::TaskListMarker(checked) => {
                current.push(Span::raw(if checked { "[x] " } else { "[ ] " }))
            }
            Event::FootnoteReference(text) => current.push(Span::raw(format!("[{text}]"))),
            Event::InlineMath(text) | Event::DisplayMath(text) => {
                current.push(Span::raw(text.into_string()))
            }
        }
    }
    if !current.is_empty() {
        flush(&mut lines, &mut current);
    }
    Text::from(lines)
}
