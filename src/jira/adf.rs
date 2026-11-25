//! Atlassian Document Format (Jira's rich text JSON) to Markdown.
//!
//! Covers the nodes that show up in normal ticket descriptions. Unknown nodes
//! fall back to rendering their children, so text is never silently dropped.

use serde_json::Value;

pub fn to_markdown(doc: &Value) -> String {
    let mut out = String::new();
    blocks(children(doc), &mut out, "");
    out.trim_end().to_owned()
}

fn children(node: &Value) -> &[Value] {
    node.get("content")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or(&[])
}

fn node_type(node: &Value) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or("")
}

fn attr<'a>(node: &'a Value, name: &str) -> Option<&'a Value> {
    node.get("attrs").and_then(|a| a.get(name))
}

fn attr_str<'a>(node: &'a Value, name: &str) -> Option<&'a str> {
    attr(node, name).and_then(Value::as_str)
}

/// Renders block nodes separated by blank lines. `indent` prefixes every line
/// after the first, which is how list item continuations stay inside the item.
fn blocks(nodes: &[Value], out: &mut String, indent: &str) {
    for (i, node) in nodes.iter().enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(indent);
            out.push('\n');
            out.push_str(indent);
        }
        block(node, out, indent);
    }
}

fn block(node: &Value, out: &mut String, indent: &str) {
    match node_type(node) {
        "paragraph" => inline_children(node, out, indent),
        "heading" => {
            let level = attr(node, "level")
                .and_then(Value::as_u64)
                .unwrap_or(1)
                .clamp(1, 6);
            out.push_str(&"#".repeat(level as usize));
            out.push(' ');
            inline_children(node, out, indent);
        }
        "bulletList" => list(node, out, indent, None),
        "orderedList" => {
            let start = attr(node, "order").and_then(Value::as_u64).unwrap_or(1);
            list(node, out, indent, Some(start));
        }
        "codeBlock" => {
            let lang = attr_str(node, "language").unwrap_or("");
            let mut code = String::new();
            for child in children(node) {
                code.push_str(child.get("text").and_then(Value::as_str).unwrap_or(""));
            }
            push_lines(out, &format!("```{lang}\n{code}\n```"), indent);
        }
        "blockquote" | "panel" => {
            let mut inner = String::new();
            blocks(children(node), &mut inner, "");
            let quoted: Vec<String> = inner
                .lines()
                .map(|l| format!("> {l}").trim_end().to_owned())
                .collect();
            push_lines(out, &quoted.join("\n"), indent);
        }
        "rule" => out.push_str("---"),
        "table" => table(node, out, indent),
        "mediaSingle" | "mediaGroup" => out.push_str("[attachment]"),
        _ => {
            if children(node).iter().any(is_block) {
                blocks(children(node), out, indent);
            } else {
                inline_children(node, out, indent);
            }
        }
    }
}

fn is_block(node: &Value) -> bool {
    matches!(
        node_type(node),
        "paragraph"
            | "heading"
            | "bulletList"
            | "orderedList"
            | "codeBlock"
            | "blockquote"
            | "panel"
            | "rule"
            | "table"
            | "mediaSingle"
            | "mediaGroup"
    )
}

fn list(node: &Value, out: &mut String, indent: &str, start: Option<u64>) {
    for (i, item) in children(node).iter().enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(indent);
        }
        let marker = match start {
            Some(n) => format!("{}. ", n + i as u64),
            None => "- ".to_owned(),
        };
        out.push_str(&marker);
        let child_indent = format!("{indent}{}", " ".repeat(marker.len()));
        for (j, child) in children(item).iter().enumerate() {
            if j > 0 {
                out.push('\n');
                out.push_str(&child_indent);
            }
            block(child, out, &child_indent);
        }
    }
}

fn table(node: &Value, out: &mut String, indent: &str) {
    let rows: Vec<Vec<String>> = children(node)
        .iter()
        .map(|row| {
            children(row)
                .iter()
                .map(|cell| {
                    let mut text = String::new();
                    blocks(children(cell), &mut text, "");
                    text.replace('\n', " ").replace('|', "\\|")
                })
                .collect()
        })
        .collect();
    let Some(width) = rows.iter().map(Vec::len).max() else {
        return;
    };
    let mut lines = Vec::new();
    for (i, row) in rows.iter().enumerate() {
        let mut cells = row.clone();
        cells.resize(width, String::new());
        lines.push(format!("| {} |", cells.join(" | ")));
        if i == 0 {
            lines.push(format!("|{}", " --- |".repeat(width)));
        }
    }
    push_lines(out, &lines.join("\n"), indent);
}

fn push_lines(out: &mut String, text: &str, indent: &str) {
    for (i, line) in text.lines().enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(indent);
        }
        out.push_str(line);
    }
}

fn inline_children(node: &Value, out: &mut String, indent: &str) {
    for child in children(node) {
        inline(child, out, indent);
    }
}

fn inline(node: &Value, out: &mut String, indent: &str) {
    match node_type(node) {
        "text" => {
            let text = node.get("text").and_then(Value::as_str).unwrap_or("");
            out.push_str(&apply_marks(text, node.get("marks")));
        }
        "hardBreak" => {
            out.push('\n');
            out.push_str(indent);
        }
        "mention" => {
            let text = attr_str(node, "text").unwrap_or("@someone");
            if text.starts_with('@') {
                out.push_str(text);
            } else {
                out.push('@');
                out.push_str(text);
            }
        }
        "emoji" => out.push_str(
            attr_str(node, "text")
                .or_else(|| attr_str(node, "shortName"))
                .unwrap_or(""),
        ),
        "inlineCard" | "blockCard" | "embedCard" => {
            if let Some(url) = attr_str(node, "url") {
                out.push_str(&format!("<{url}>"));
            }
        }
        "status" => out.push_str(&format!("[{}]", attr_str(node, "text").unwrap_or(""))),
        "date" => out.push_str(attr_str(node, "timestamp").unwrap_or("")),
        _ => inline_children(node, out, indent),
    }
}

fn apply_marks(text: &str, marks: Option<&Value>) -> String {
    let Some(marks) = marks.and_then(Value::as_array) else {
        return text.to_owned();
    };
    let mut text = text.to_owned();
    for mark in marks {
        text = match node_type(mark) {
            "strong" => format!("**{text}**"),
            "em" => format!("*{text}*"),
            "code" => format!("`{text}`"),
            "strike" => format!("~~{text}~~"),
            "link" => match attr_str(mark, "href") {
                Some(href) => format!("[{text}]({href})"),
                None => text,
            },
            _ => text,
        };
    }
    text
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn text(t: &str) -> Value {
        json!({"type": "text", "text": t})
    }

    fn para(content: Vec<Value>) -> Value {
        json!({"type": "paragraph", "content": content})
    }

    fn doc(content: Vec<Value>) -> Value {
        json!({"type": "doc", "version": 1, "content": content})
    }

    #[test]
    fn paragraphs_headings_and_marks() {
        let doc = doc(vec![
            json!({"type": "heading", "attrs": {"level": 2}, "content": [text("Goal")]}),
            para(vec![
                text("Make "),
                json!({"type": "text", "text": "exports", "marks": [{"type": "strong"}]}),
                text(" use "),
                json!({"type": "text", "text": "csv", "marks": [{"type": "code"}]}),
                text(", see "),
                json!({"type": "text", "text": "docs", "marks": [{"type": "link", "attrs": {"href": "https://x.test"}}]}),
            ]),
        ]);
        assert_eq!(
            to_markdown(&doc),
            "## Goal\n\nMake **exports** use `csv`, see [docs](https://x.test)"
        );
    }

    #[test]
    fn nested_lists() {
        let item = |content: Vec<Value>| json!({"type": "listItem", "content": content});
        let doc = doc(vec![json!({"type": "bulletList", "content": [
            item(vec![para(vec![text("one")])]),
            item(vec![
                para(vec![text("two")]),
                json!({"type": "orderedList", "content": [
                    item(vec![para(vec![text("a")])]),
                    item(vec![para(vec![text("b")])]),
                ]}),
            ]),
        ]})]);
        assert_eq!(to_markdown(&doc), "- one\n- two\n  1. a\n  2. b");
    }

    #[test]
    fn code_block_mention_and_unknown_nodes() {
        let doc = doc(vec![
            json!({"type": "codeBlock", "attrs": {"language": "php"}, "content": [text("echo 1;")]}),
            para(vec![
                json!({"type": "mention", "attrs": {"id": "x", "text": "@Ada"}}),
                text(" "),
                json!({"type": "someFutureNode", "content": [text("kept")]}),
            ]),
        ]);
        assert_eq!(to_markdown(&doc), "```php\necho 1;\n```\n\n@Ada kept");
    }

    #[test]
    fn table_rows() {
        let cell = |t: &str| json!({"type": "tableCell", "content": [para(vec![text(t)])]});
        let doc = doc(vec![json!({"type": "table", "content": [
            {"type": "tableRow", "content": [cell("h1"), cell("h2")]},
            {"type": "tableRow", "content": [cell("a"), cell("b|c")]},
        ]})]);
        assert_eq!(
            to_markdown(&doc),
            "| h1 | h2 |\n| --- | --- |\n| a | b\\|c |"
        );
    }
}
