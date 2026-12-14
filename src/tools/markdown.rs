use std::path::Path;

use gtk4::gio;
use gtk4::prelude::FileExt;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd, html};

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const MARKDOWN_CSS: &str = r#"
:root {
    color-scheme: light dark;
    --bg: #ffffff;
    --fg: #1f2328;
    --muted: #656d76;
    --border: #d0d7de;
    --surface: #f6f8fa;
    --code-bg: #f3f4f6;
    --accent: #0969da;
    --quote-border: #d0d7de;
}

@media (prefers-color-scheme: dark) {
    :root {
        --bg: #1e1e1e;
        --fg: #e6edf3;
        --muted: #8b949e;
        --border: #30363d;
        --surface: #252526;
        --code-bg: #2d2d30;
        --accent: #58a6ff;
        --quote-border: #3b434b;
    }
}

* {
    box-sizing: border-box;
}

body {
    margin: 0;
    padding: 28px 36px 48px;
    background: var(--bg);
    color: var(--fg);
    font-family: -apple-system, BlinkMacSystemFont, "Cantarell", "Segoe UI", "Ubuntu", sans-serif;
    font-size: 15px;
    line-height: 1.65;
    word-wrap: break-word;
}

main {
    max-width: 860px;
    margin: 0 auto;
}

h1, h2, h3, h4, h5, h6 {
    margin-top: 1.4em;
    margin-bottom: 0.55em;
    font-weight: 600;
    line-height: 1.25;
}

h1 {
    font-size: 1.9em;
    padding-bottom: 0.3em;
    border-bottom: 1px solid var(--border);
}

h2 {
    font-size: 1.45em;
    padding-bottom: 0.25em;
    border-bottom: 1px solid var(--border);
}

h3 { font-size: 1.2em; }
h4 { font-size: 1.05em; }

p, ul, ol, blockquote, table, pre {
    margin-top: 0;
    margin-bottom: 1em;
}

a {
    color: var(--accent);
    text-decoration: none;
}

a:hover {
    text-decoration: underline;
}

code {
    font-family: "JetBrains Mono", "Fira Code", "Ubuntu Mono", monospace;
    font-size: 0.9em;
    background: var(--code-bg);
    padding: 0.15em 0.4em;
    border-radius: 4px;
}

pre {
    background: var(--code-bg);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 14px 16px;
    overflow-x: auto;
    line-height: 1.45;
}

pre code {
    background: transparent;
    padding: 0;
    border-radius: 0;
    font-size: 0.88em;
}

blockquote {
    margin-left: 0;
    padding: 0.2em 1em;
    color: var(--muted);
    border-left: 4px solid var(--quote-border);
}

hr {
    height: 1px;
    border: 0;
    background: var(--border);
    margin: 1.5em 0;
}

ul, ol {
    padding-left: 1.8em;
}

li + li {
    margin-top: 0.25em;
}

input[type="checkbox"] {
    margin-right: 0.45em;
    accent-color: var(--accent);
}

table {
    width: 100%;
    border-collapse: collapse;
    display: block;
    overflow-x: auto;
}

th, td {
    border: 1px solid var(--border);
    padding: 8px 12px;
    text-align: left;
}

th {
    background: var(--surface);
    font-weight: 600;
}

tr:nth-child(even) td {
    background: color-mix(in srgb, var(--surface) 45%, transparent);
}

img {
    max-width: 100%;
    height: auto;
    border-radius: 6px;
}

.welcome-card {
    margin: 48px auto 0;
    max-width: 560px;
    padding: 28px 32px;
    border: 1px dashed var(--border);
    border-radius: 12px;
    background: var(--surface);
}

.welcome-card h1 {
    margin-top: 0;
    border-bottom: none;
    padding-bottom: 0;
    font-size: 1.5em;
}

.welcome-card ul {
    margin-bottom: 0;
}

kbd {
    font-family: "Ubuntu Mono", monospace;
    font-size: 0.88em;
    padding: 2px 6px;
    border: 1px solid var(--border);
    border-radius: 4px;
    background: var(--bg);
}
"#;

/// Renders a Markdown string into a complete styled HTML5 document.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn render_markdown_to_html(markdown: &str) -> String {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_SMART_PUNCTUATION
        | Options::ENABLE_HEADING_ATTRIBUTES;

    let parser = Parser::new_ext(markdown, options);
    let mut body = String::new();
    html::push_html(&mut body, parser);

    wrap_html(&body)
}

/// Renders the initial empty-state welcome card in HTML.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn render_welcome_html() -> String {
    let body = r#"
<section class="welcome-card">
  <h1>Markdown Viewer</h1>
  <p>Render local Markdown files or raw Markdown snippets with native GNOME integration.</p>
  <ul>
    <li><strong>Drag &amp; drop</strong> a <code>.md</code> file or text snippet anywhere onto this pane.</li>
    <li><strong>Paste raw Markdown</strong> with <kbd>Ctrl+V</kbd> or the <em>Paste</em> button in the toolbar.</li>
    <li><strong>Open</strong> a file from disk using the <em>Open…</em> button.</li>
    <li>Switch to <strong>Split</strong> or <strong>Raw</strong> view to type or edit Markdown live.</li>
  </ul>
</section>
"#;
    wrap_html(body)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn wrap_html(body: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<style>{MARKDOWN_CSS}</style>
</head>
<body>
<main>{body}</main>
</body>
</html>"#
    )
}

/// Computes a trailing-slash `file://` base URI for the parent directory of `path`.
pub fn base_uri_for_path(path: &Path) -> Option<String> {
    let parent = path.parent()?;
    let uri = gio::File::for_path(parent).uri();
    let mut uri_str = uri.to_string();
    if !uri_str.ends_with('/') {
        uri_str.push('/');
    }
    Some(uri_str)
}

/// Converts Markdown to clean plain text for platforms without an embedded HTML WebView.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub fn render_markdown_to_plain_preview(markdown: &str) -> String {
    let mut options = Options::empty();
    options.insert(Options::ENABLE_TABLES);
    options.insert(Options::ENABLE_STRIKETHROUGH);
    options.insert(Options::ENABLE_TASKLISTS);

    let parser = Parser::new_ext(markdown, options);
    let mut out = String::new();
    let mut list_depths: Vec<Option<u64>> = Vec::new();
    let mut link_dest: Option<String> = None;

    for event in parser {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                if !out.is_empty() && !out.ends_with("\n\n") {
                    out.push('\n');
                }
                for _ in 0..(level as usize) {
                    out.push('#');
                }
                out.push(' ');
            }
            Event::End(TagEnd::Heading(_)) => out.push_str("\n\n"),
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => out.push_str("\n\n"),
            Event::Start(Tag::BlockQuote(_)) => out.push_str("> "),
            Event::End(TagEnd::BlockQuote(_)) => out.push('\n'),
            Event::Start(Tag::List(start)) => list_depths.push(start),
            Event::End(TagEnd::List(_)) => {
                list_depths.pop();
                if list_depths.is_empty() {
                    out.push('\n');
                }
            }
            Event::Start(Tag::Item) => {
                let indent = "  ".repeat(list_depths.len().saturating_sub(1));
                out.push_str(&indent);
                match list_depths.last_mut() {
                    Some(Some(num)) => {
                        out.push_str(&format!("{num}. "));
                        *num += 1;
                    }
                    _ => out.push_str("• "),
                }
            }
            Event::End(TagEnd::Item) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            Event::Start(Tag::CodeBlock(_)) => out.push_str("```\n"),
            Event::End(TagEnd::CodeBlock) => {
                if !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str("```\n\n");
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                link_dest = Some(dest_url.to_string());
            }
            Event::End(TagEnd::Link) => {
                if let Some(dest) = link_dest.take()
                    && !dest.is_empty()
                {
                    out.push_str(&format!(" ({dest})"));
                }
            }
            Event::Text(text) => out.push_str(&text),
            Event::Code(code) => {
                out.push('`');
                out.push_str(&code);
                out.push('`');
            }
            Event::SoftBreak => out.push(' '),
            Event::HardBreak => out.push('\n'),
            Event::Rule => out.push_str("---\n\n"),
            Event::TaskListMarker(checked) => {
                out.push_str(if checked { "[x] " } else { "[ ] " });
            }
            _ => {}
        }
    }

    out.trim_end().to_string()
}

/// Returns `(lines, words)` for the given Markdown text.
pub fn document_stats(markdown: &str) -> (usize, usize) {
    if markdown.is_empty() {
        return (0, 0);
    }
    let lines = markdown.lines().count();
    let words = markdown.split_whitespace().count();
    (lines, words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_headings_emphasis_links_and_code() {
        let md = "# Title\n\nSome **bold** and *italic* [link](https://example.com).\n\n```rust\nfn main() {}\n```";
        let html = render_markdown_to_html(md);

        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("<h1>Title</h1>"));
        assert!(html.contains("<strong>bold</strong>"));
        assert!(html.contains("<em>italic</em>"));
        assert!(html.contains(r#"<a href="https://example.com">link</a>"#));
        assert!(html.contains(r#"<code class="language-rust">fn main() {}</code>"#) || html.contains("fn main() {}"));
    }

    #[test]
    fn renders_gfm_tables_and_tasklists() {
        let md = "| Key | Value |\n| --- | --- |\n| A | 1 |\n\n- [x] Done\n- [ ] Todo\n";
        let html = render_markdown_to_html(md);

        assert!(html.contains("<table>"));
        assert!(html.contains("<th>Key</th>"));
        assert!(html.contains("<td>1</td>"));
        assert!(html.contains(r#"type="checkbox""#));
        assert!(html.contains("checked"));
    }

    #[test]
    fn renders_welcome_html() {
        let html = render_welcome_html();
        assert!(html.contains("<!DOCTYPE html>"));
        assert!(html.contains("Markdown Viewer"));
        assert!(html.contains("Drag &amp; drop"));
    }

    #[test]
    fn computes_document_stats() {
        assert_eq!(document_stats(""), (0, 0));
        assert_eq!(document_stats("hello world\nsecond line"), (2, 4));
        assert_eq!(document_stats("   \n  "), (2, 0));
    }

    #[test]
    fn builds_base_uri_with_trailing_slash() {
        let path = std::env::temp_dir().join("aurora_readme.md");
        let uri = base_uri_for_path(&path).expect("parent exists");
        assert!(uri.starts_with("file://"));
        assert!(uri.ends_with('/'));
    }

    #[test]
    fn renders_plain_preview_cleanly() {
        let md = "# Heading\n\n- [x] Task one\n- See [Docs](https://example.com)\n\n```rust\nlet x = 1;\n```";
        let plain = render_markdown_to_plain_preview(md);
        assert!(plain.contains("# Heading"));
        assert!(plain.contains("[x] Task one"));
        assert!(plain.contains("Docs (https://example.com)"));
        assert!(plain.contains("let x = 1;"));
    }
}
