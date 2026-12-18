//! Atlassian Document Format (Jira's rich text JSON) to Markdown and back.
//!
//! Covers the nodes that show up in normal ticket descriptions. Unknown nodes
//! fall back to rendering their children, so text is never silently dropped.

use std::collections::HashMap;

use serde_json::{Value, json};

/// Resolves an attachment's filename to a URL Kanso can fetch it from, so an
/// image in a description renders instead of reading `[attachment]`. A media
/// node names its file in `alt`; the issue's attachment list has the URL.
#[derive(Default)]
pub struct Attachments(HashMap<String, String>);

impl Attachments {
    pub fn new(by_filename: HashMap<String, String>) -> Self {
        Self(by_filename)
    }

    fn url(&self, filename: &str) -> Option<&str> {
        self.0.get(filename).map(String::as_str)
    }
}

#[cfg(test)]
pub fn to_markdown(doc: &Value) -> String {
    to_markdown_with(doc, &Attachments::default())
}

/// Like [`to_markdown`], resolving media nodes to Markdown images against the
/// issue's attachments. Without a match a media node stays a text placeholder.
pub fn to_markdown_with(doc: &Value, atts: &Attachments) -> String {
    let mut out = String::new();
    blocks(children(doc), &mut out, "", atts);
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
fn blocks(nodes: &[Value], out: &mut String, indent: &str, atts: &Attachments) {
    for (i, node) in nodes.iter().enumerate() {
        if i > 0 {
            out.push('\n');
            out.push_str(indent);
            out.push('\n');
            out.push_str(indent);
        }
        block(node, out, indent, atts);
    }
}

fn block(node: &Value, out: &mut String, indent: &str, atts: &Attachments) {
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
        "bulletList" => list(node, out, indent, None, atts),
        "orderedList" => {
            let start = attr(node, "order").and_then(Value::as_u64).unwrap_or(1);
            list(node, out, indent, Some(start), atts);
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
            blocks(children(node), &mut inner, "", atts);
            let quoted: Vec<String> = inner
                .lines()
                .map(|l| format!("> {l}").trim_end().to_owned())
                .collect();
            push_lines(out, &quoted.join("\n"), indent);
        }
        "rule" => out.push_str("---"),
        "table" => table(node, out, indent, atts),
        "mediaSingle" | "mediaGroup" => media(node, out, atts),
        _ => {
            if children(node).iter().any(is_block) {
                blocks(children(node), out, indent, atts);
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

fn list(node: &Value, out: &mut String, indent: &str, start: Option<u64>, atts: &Attachments) {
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
            block(child, out, &child_indent, atts);
        }
    }
}

/// A `mediaSingle`/`mediaGroup` as one Markdown image per media child, each on
/// its own line so the renderer places it. A node names its file in `alt`;
/// matched to an attachment it becomes `![alt](url)`, else a text placeholder.
fn media(node: &Value, out: &mut String, atts: &Attachments) {
    let items: Vec<String> = children(node)
        .iter()
        .filter(|child| node_type(child) == "media")
        .map(|child| {
            let alt = attr_str(child, "alt").unwrap_or("").trim();
            match atts.url(alt) {
                Some(url) => format!("![{alt}]({url})"),
                None if alt.is_empty() => "[attachment]".to_owned(),
                None => format!("[{alt}]"),
            }
        })
        .collect();
    out.push_str(&items.join("\n"));
}

fn table(node: &Value, out: &mut String, indent: &str, atts: &Attachments) {
    let rows: Vec<Vec<String>> = children(node)
        .iter()
        .map(|row| {
            children(row)
                .iter()
                .map(|cell| {
                    let mut text = String::new();
                    blocks(children(cell), &mut text, "", atts);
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
                // Jira shows a card to a ticket as its key; the address is
                // long and holds nothing more.
                match ticket_of(url) {
                    Some(key) => out.push_str(&format!("[{key}]({url})")),
                    None => out.push_str(&format!("<{url}>")),
                }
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

/// Markdown to an ADF document, the reverse of [`to_markdown`]. A line break
/// inside a paragraph becomes a hard break, which is how `to_markdown` writes
/// them. Syntax ADF has no node for (tables, images) stays as text.
pub fn from_markdown(md: &str) -> Value {
    let lines: Vec<String> = md.lines().map(expand_tabs).collect();
    json!({"type": "doc", "version": 1, "content": md_blocks(&lines, false)})
}

fn expand_tabs(line: &str) -> String {
    let rest = line.trim_start_matches([' ', '\t']);
    let width = line[..line.len() - rest.len()]
        .chars()
        .fold(0, |w, c| if c == '\t' { w / 4 * 4 + 4 } else { w + 1 });
    format!("{}{rest}", " ".repeat(width))
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn strip_indent(line: &str, max: usize) -> &str {
    &line[indent_of(line).min(max)..]
}

/// ADF allows only paragraphs, lists and code inside a list item or a quote
/// (`nested`); headings, rules and quotes there stay text, since Jira rejects
/// the whole document over one misplaced node.
fn md_blocks(lines: &[String], nested: bool) -> Vec<Value> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim_start_matches(' ');
        if line.trim().is_empty() {
            i += 1;
            continue;
        }
        if let Some(fence) = Fence::open(line) {
            let indent = indent_of(&lines[i]);
            let mut code = Vec::new();
            i += 1;
            while let Some(next) = lines.get(i) {
                i += 1;
                if fence.closes(next.trim_start_matches(' ')) {
                    break;
                }
                code.push(strip_indent(next, indent));
            }
            out.push(code_block(fence.lang, &code.join("\n")));
            continue;
        }
        if !nested {
            if let Some((level, text)) = heading(line) {
                out.push(
                    json!({"type": "heading", "attrs": {"level": level}, "content": inlines(text)}),
                );
                i += 1;
                continue;
            }
            if is_rule(line) {
                out.push(json!({"type": "rule"}));
                i += 1;
                continue;
            }
            if quote_line(line).is_some() {
                let mut quoted = Vec::new();
                while let Some(rest) = lines
                    .get(i)
                    .and_then(|l| quote_line(l.trim_start_matches(' ')))
                {
                    quoted.push(rest.to_owned());
                    i += 1;
                }
                let mut content = md_blocks(&quoted, true);
                if content.is_empty() {
                    content.push(paragraph(""));
                }
                out.push(json!({"type": "blockquote", "content": content}));
                continue;
            }
        }
        if Marker::parse(&lines[i]).is_some() {
            let (node, next) = md_list(lines, i);
            out.push(node);
            i = next;
            continue;
        }
        let mut text = vec![line.trim_end()];
        i += 1;
        while let Some(next) = lines.get(i).map(|l| l.trim_start_matches(' ')) {
            if next.trim().is_empty() || starts_block(next, nested) {
                break;
            }
            text.push(next.trim_end());
            i += 1;
        }
        out.push(paragraph(&text.join("\n")));
    }
    out
}

fn starts_block(line: &str, nested: bool) -> bool {
    Fence::open(line).is_some()
        || Marker::parse(line).is_some()
        || (!nested && (heading(line).is_some() || is_rule(line) || quote_line(line).is_some()))
}

struct Fence<'a> {
    ch: char,
    len: usize,
    lang: &'a str,
}

impl<'a> Fence<'a> {
    fn open(line: &'a str) -> Option<Self> {
        let ch = line.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let len = line.chars().take_while(|&c| c == ch).count();
        let info = line[len..].trim();
        if len < 3 || (ch == '`' && info.contains('`')) {
            return None;
        }
        let lang = info.split_whitespace().next().unwrap_or("");
        Some(Self { ch, len, lang })
    }

    fn closes(&self, line: &str) -> bool {
        let line = line.trim_end();
        line.len() >= self.len && line.chars().all(|c| c == self.ch)
    }
}

fn code_block(lang: &str, code: &str) -> Value {
    let mut node = json!({"type": "codeBlock"});
    if !lang.is_empty() {
        node["attrs"] = json!({"language": lang});
    }
    // ADF rejects empty text nodes.
    if !code.is_empty() {
        node["content"] = json!([{"type": "text", "text": code}]);
    }
    node
}

fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.bytes().take_while(|&b| b == b'#').count();
    let rest = &line[level..];
    if !(1..=6).contains(&level) || !(rest.is_empty() || rest.starts_with(' ')) {
        return None;
    }
    let text = rest.trim();
    let text = match text.trim_end_matches('#') {
        "" => "",
        closed if closed.ends_with(' ') => closed.trim_end(),
        _ => text,
    };
    Some((level, text))
}

fn is_rule(line: &str) -> bool {
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    let Some(first) = marks.next().filter(|c| matches!(c, '-' | '*' | '_')) else {
        return false;
    };
    let mut count = 1;
    for c in marks {
        if c != first {
            return false;
        }
        count += 1;
    }
    count >= 3
}

fn quote_line(line: &str) -> Option<&str> {
    line.strip_prefix('>')
        .map(|rest| rest.strip_prefix(' ').unwrap_or(rest))
}

struct Marker {
    indent: usize,
    ordered: Option<u64>,
    /// From the marker to where the item's text starts.
    width: usize,
}

impl Marker {
    fn parse(line: &str) -> Option<(Self, &str)> {
        let indent = indent_of(line);
        let rest = &line[indent..];
        let (ordered, len) = if matches!(rest.bytes().next(), Some(b'-' | b'*' | b'+')) {
            (None, 1)
        } else {
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            if !(1..=9).contains(&digits)
                || !matches!(rest.as_bytes().get(digits), Some(b'.' | b')'))
            {
                return None;
            }
            (Some(rest[..digits].parse().ok()?), digits + 1)
        };
        let after = &rest[len..];
        let spaces = match indent_of(after) {
            0 if !after.is_empty() => return None,
            0 | 5.. => 1,
            n => n,
        };
        let text = after.get(spaces..).unwrap_or("");
        Some((
            Self {
                indent,
                ordered,
                width: len + spaces,
            },
            text,
        ))
    }
}

/// A list starting at `start`, and the line after it. An item holds every
/// line indented past its marker, so nesting follows indentation without
/// insisting on exact widths; an unindented line right after an item's text
/// continues it, as in CommonMark.
fn md_list(lines: &[String], start: usize) -> (Value, usize) {
    let (first, _) = Marker::parse(&lines[start]).expect("caller checked for a marker");
    let base = first.indent;
    let same_list = |line: &str| {
        Marker::parse(line).is_some_and(|(m, _)| {
            m.indent <= base && m.ordered.is_some() == first.ordered.is_some()
        })
    };
    let mut items = Vec::new();
    let mut i = start;
    loop {
        let (marker, rest) = Marker::parse(&lines[i]).expect("only marker lines start an item");
        let content = marker.indent + marker.width;
        let mut item = vec![rest.to_owned()];
        let mut fence = Fence::open(rest);
        i += 1;
        while let Some(line) = lines.get(i) {
            let text = line.trim_start_matches(' ');
            if let Some(open) = &fence {
                if open.closes(text) {
                    fence = None;
                }
            } else if text.is_empty() {
                let next = lines[i..].iter().find(|l| !l.trim().is_empty());
                if !next.is_some_and(|l| indent_of(l) > base) {
                    break;
                }
            } else if indent_of(line) > base {
                fence = Fence::open(text);
            } else if starts_block(text, false) || item.last().is_none_or(|l| l.trim().is_empty()) {
                break;
            }
            item.push(strip_indent(line, content).to_owned());
            i += 1;
        }
        let mut blocks = md_blocks(&item, true);
        if !blocks
            .first()
            .is_some_and(|b| matches!(node_type(b), "paragraph" | "codeBlock"))
        {
            blocks.insert(0, paragraph(""));
        }
        items.push(json!({"type": "listItem", "content": blocks}));
        match (i..lines.len()).find(|&j| !lines[j].trim().is_empty()) {
            Some(j) if same_list(&lines[j]) => i = j,
            _ => break,
        }
    }
    let node = match first.ordered {
        Some(order) => json!({"type": "orderedList", "attrs": {"order": order}, "content": items}),
        None => json!({"type": "bulletList", "content": items}),
    };
    (node, i)
}

fn paragraph(text: &str) -> Value {
    json!({"type": "paragraph", "content": inlines(text)})
}

fn inlines(text: &str) -> Vec<Value> {
    let mut nodes = Vec::new();
    inline_md(text, &[], &mut nodes);
    let mut merged: Vec<Value> = Vec::with_capacity(nodes.len());
    for node in nodes {
        if let Some(last) = merged.last_mut()
            && node_type(last) == "text"
            && node_type(&node) == "text"
            && last.get("marks") == node.get("marks")
        {
            let joined = format!(
                "{}{}",
                last["text"].as_str().unwrap_or(""),
                node["text"].as_str().unwrap_or("")
            );
            last["text"] = Value::String(joined);
        } else {
            merged.push(node);
        }
    }
    merged
}

/// `marks` lists the innermost mark first, the order `apply_marks` wraps them
/// in, so `[**b**](u)` comes back as written.
fn inline_md(s: &str, marks: &[Value], out: &mut Vec<Value>) {
    let bytes = s.as_bytes();
    let mut plain = String::new();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        match bytes[i] {
            b'\\' if bytes.get(i + 1) == Some(&b'\n') => {
                i += 1;
                continue;
            }
            b'\\' if bytes.get(i + 1).is_some_and(u8::is_ascii_punctuation) => {
                plain.push(char::from(bytes[i + 1]));
                i += 2;
                continue;
            }
            b'\n' => {
                flush(&mut plain, marks, out);
                out.push(json!({"type": "hardBreak"}));
                i += 1;
                continue;
            }
            b'`' => {
                let run = rest.bytes().take_while(|&b| b == b'`').count();
                match code_span(rest, run) {
                    Some((code, used)) => {
                        flush(&mut plain, marks, out);
                        let mut code_marks = vec![json!({"type": "code"})];
                        // Jira only accepts a link alongside the code mark.
                        code_marks.extend(marks.iter().filter(|m| node_type(m) == "link").cloned());
                        out.push(text_node(&code.replace('\n', " "), &code_marks));
                        i += used;
                    }
                    None => {
                        plain.push_str(&rest[..run]);
                        i += run;
                    }
                }
                continue;
            }
            b'*' | b'_' | b'~' => {
                if let Some((inner, mark, used)) = emphasis(s, i) {
                    flush(&mut plain, marks, out);
                    inline_md(inner, &with_mark(json!({"type": mark}), marks), out);
                    i += used;
                    continue;
                }
            }
            b'[' if i == 0 || bytes[i - 1] != b'!' => {
                if let Some((label, href, used)) = link(rest) {
                    flush(&mut plain, marks, out);
                    let mark = json!({"type": "link", "attrs": {"href": href}});
                    let label = if label.is_empty() { href } else { label };
                    inline_md(label, &with_mark(mark, marks), out);
                    i += used;
                    continue;
                }
            }
            b'<' => {
                if let Some((url, used)) = autolink(rest) {
                    flush(&mut plain, marks, out);
                    out.push(json!({"type": "inlineCard", "attrs": {"url": url}}));
                    i += used;
                    continue;
                }
            }
            _ => {}
        }
        let ch = rest.chars().next().expect("i is inside s");
        plain.push(ch);
        i += ch.len_utf8();
    }
    flush(&mut plain, marks, out);
}

fn flush(plain: &mut String, marks: &[Value], out: &mut Vec<Value>) {
    if !plain.is_empty() {
        out.push(text_node(&std::mem::take(plain), marks));
    }
}

fn text_node(text: &str, marks: &[Value]) -> Value {
    let mut node = json!({"type": "text", "text": text});
    if !marks.is_empty() {
        node["marks"] = Value::Array(marks.to_vec());
    }
    node
}

fn with_mark(mark: Value, marks: &[Value]) -> Vec<Value> {
    let mut all = Vec::with_capacity(marks.len() + 1);
    if !marks.iter().any(|m| node_type(m) == node_type(&mark)) {
        all.push(mark);
    }
    all.extend(marks.iter().cloned());
    all
}

/// The code between a run of `run` backticks and the next run as long.
fn code_span(s: &str, run: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    let mut j = run;
    while j < s.len() {
        if bytes[j] != b'`' {
            j += 1;
            continue;
        }
        let len = s[j..].bytes().take_while(|&b| b == b'`').count();
        if len == run {
            let code = &s[run..j];
            let code = match code.strip_prefix(' ').and_then(|c| c.strip_suffix(' ')) {
                Some(inner) if !inner.trim().is_empty() => inner,
                _ => code,
            };
            return Some((code, j + len));
        }
        j += len;
    }
    None
}

/// `**strong**`, `__strong__`, `*em*`, `_em_` or `~~strike~~` opening at
/// `i`: the text inside, the mark, and the bytes used. Delimiters must hug
/// the text, so `2 * 3 * 4` and `snake_case_name` stay as written.
fn emphasis(s: &str, i: usize) -> Option<(&str, &'static str, usize)> {
    let bytes = s.as_bytes();
    let c = bytes[i];
    let run = s[i..].bytes().take_while(|&b| b == c).count();
    let (width, mark) = match (c, run) {
        (b'~', 2) => (2, "strike"),
        (b'~', _) => return None,
        (_, 1) => (1, "em"),
        _ => (2, "strong"),
    };
    let word_char = |ch: Option<char>| ch.is_some_and(char::is_alphanumeric);
    let open_end = i + width;
    if s[open_end..].chars().next().is_none_or(char::is_whitespace)
        || (c == b'_' && word_char(s[..i].chars().next_back()))
    {
        return None;
    }
    let mut j = open_end + 1;
    while j < s.len() {
        if bytes[j] == b'`' {
            let run = s[j..].bytes().take_while(|&b| b == b'`').count();
            j += code_span(&s[j..], run).map_or(run, |(_, used)| used);
            continue;
        }
        if bytes[j] != c {
            j += 1;
            continue;
        }
        let len = s[j..].bytes().take_while(|&b| b == c).count();
        let after = j + len;
        let fits = match (width, len) {
            (1, 2) => false,
            (2, _) if c == b'~' => len == 2,
            _ => len >= width,
        };
        let hugs = !s[..j].chars().next_back().is_some_and(char::is_whitespace);
        let ends_word = c != b'_' || !word_char(s[after..].chars().next());
        if fits && hugs && ends_word {
            let close = after - width;
            return Some((&s[open_end..close], mark, after - i));
        }
        j = after;
    }
    None
}

/// `[label](href)` at the start of `s`: the label, the href and the bytes
/// used. A title after the href is dropped.
/// The key in a `…/browse/KEY-1` address, before any `?` or `#`.
fn ticket_of(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("/browse/")?;
    let key = rest.split(['?', '#', '/']).next()?;
    let (project, number) = key.split_once('-')?;
    let valid = project.starts_with(|c: char| c.is_ascii_uppercase())
        && project
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        && !number.is_empty()
        && number.chars().all(|c| c.is_ascii_digit());
    valid.then_some(key)
}

fn link(s: &str) -> Option<(&str, &str, usize)> {
    let bytes = s.as_bytes();
    let mut depth = 0;
    let mut j = 0;
    let label_end = loop {
        match bytes.get(j)? {
            b'\\' => j += 1,
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break j;
                }
            }
            _ => {}
        }
        j += 1;
    };
    if bytes.get(label_end + 1) != Some(&b'(') {
        return None;
    }
    let mut depth = 0;
    let mut k = label_end + 1;
    let close = loop {
        match bytes.get(k)? {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    break k;
                }
            }
            b'\n' => return None,
            _ => {}
        }
        k += 1;
    };
    let href = s[label_end + 2..close].split_whitespace().next()?;
    let href = href
        .strip_prefix('<')
        .and_then(|h| h.strip_suffix('>'))
        .unwrap_or(href);
    (!href.is_empty()).then(|| (&s[1..label_end], href, close + 1))
}

/// `<https://...>`, which `to_markdown` writes for an inline card.
fn autolink(s: &str) -> Option<(&str, usize)> {
    let end = s.find('>')?;
    let url = &s[1..end];
    let is_url = url.starts_with("https://") || url.starts_with("http://");
    (is_url && !url.contains(char::is_whitespace) && !url.contains('<')).then_some((url, end + 1))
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

    fn media_single(alt: &str) -> Value {
        json!({
            "type": "mediaSingle",
            "content": [{"type": "media", "attrs": {"type": "file", "alt": alt}}],
        })
    }

    #[test]
    fn media_becomes_an_image_when_its_attachment_is_known() {
        let doc = doc(vec![
            para(vec![text("Before")]),
            media_single("shot.png"),
            media_single("missing.png"),
        ]);
        let atts = Attachments::new(
            [("shot.png".to_owned(), "https://x.test/content/7".to_owned())]
                .into_iter()
                .collect(),
        );
        assert_eq!(
            to_markdown_with(&doc, &atts),
            "Before\n\n![shot.png](https://x.test/content/7)\n\n[missing.png]"
        );
        // Without the attachment list the image is just named.
        assert_eq!(to_markdown(&doc), "Before\n\n[shot.png]\n\n[missing.png]");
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

    fn marked(t: &str, marks: Value) -> Value {
        json!({"type": "text", "text": t, "marks": marks})
    }

    fn item(content: Vec<Value>) -> Value {
        json!({"type": "listItem", "content": content})
    }

    fn bullets(items: Vec<Value>) -> Value {
        json!({"type": "bulletList", "content": items})
    }

    fn numbered(order: u64, items: Vec<Value>) -> Value {
        json!({"type": "orderedList", "attrs": {"order": order}, "content": items})
    }

    fn hard_break() -> Value {
        json!({"type": "hardBreak"})
    }

    #[test]
    fn empty_markdown_is_an_empty_doc() {
        assert_eq!(from_markdown(""), doc(vec![]));
        assert_eq!(from_markdown("\n  \n"), doc(vec![]));
    }

    #[test]
    fn markdown_blocks() {
        let md = "# Title\n\nFirst line\nsecond line  \nthird\n\n```rust\nfn main() {}\n```\n\n> quoted\n> # not a heading\n\n***\n\n###### Six ##";
        assert_eq!(
            from_markdown(md),
            doc(vec![
                json!({"type": "heading", "attrs": {"level": 1}, "content": [text("Title")]}),
                para(vec![
                    text("First line"),
                    hard_break(),
                    text("second line"),
                    hard_break(),
                    text("third"),
                ]),
                json!({"type": "codeBlock", "attrs": {"language": "rust"}, "content": [text("fn main() {}")]}),
                json!({"type": "blockquote", "content": [
                    para(vec![text("quoted"), hard_break(), text("# not a heading")]),
                ]}),
                json!({"type": "rule"}),
                json!({"type": "heading", "attrs": {"level": 6}, "content": [text("Six")]}),
            ])
        );
    }

    #[test]
    fn markdown_inline_marks() {
        let md = "Make **exports** use `csv`, see [**the** docs](https://x.test \"t\"), *em*, _em_, ~~old~~ and <https://x.test/a>";
        let link = json!({"type": "link", "attrs": {"href": "https://x.test"}});
        assert_eq!(
            from_markdown(md),
            doc(vec![para(vec![
                text("Make "),
                marked("exports", json!([{"type": "strong"}])),
                text(" use "),
                marked("csv", json!([{"type": "code"}])),
                text(", see "),
                marked("the", json!([{"type": "strong"}, link])),
                marked(" docs", json!([link])),
                text(", "),
                marked("em", json!([{"type": "em"}])),
                text(", "),
                marked("em", json!([{"type": "em"}])),
                text(", "),
                marked("old", json!([{"type": "strike"}])),
                text(" and "),
                json!({"type": "inlineCard", "attrs": {"url": "https://x.test/a"}}),
            ])])
        );
    }

    #[test]
    fn a_card_to_a_ticket_reads_as_its_key() {
        let card = |url: &str| {
            json!({"type": "doc", "content": [{"type": "paragraph", "content": [
                {"type": "inlineCard", "attrs": {"url": url}}
            ]}]})
        };
        assert_eq!(
            to_markdown(&card(
                "https://acme.atlassian.net/browse/SHOP-142#icft=SHOP-142"
            )),
            "[SHOP-142](https://acme.atlassian.net/browse/SHOP-142#icft=SHOP-142)"
        );
        assert_eq!(
            to_markdown(&card("https://acme.example/wiki/spaces/DOC")),
            "<https://acme.example/wiki/spaces/DOC>"
        );
    }

    #[test]
    fn code_drops_marks_jira_refuses_next_to_it() {
        assert_eq!(
            from_markdown("**run `make`**"),
            doc(vec![para(vec![
                marked("run ", json!([{"type": "strong"}])),
                marked("make", json!([{"type": "code"}])),
            ])])
        );
    }

    #[test]
    fn unknown_markdown_stays_text() {
        for md in [
            "2 * 3 * 4",
            "snake_case_name",
            "![shot](a.png)",
            "| a | b |",
            "**unclosed",
            "#hashtag",
            "a ~single~ tilde",
        ] {
            assert_eq!(from_markdown(md), doc(vec![para(vec![text(md)])]), "{md}");
        }
        assert_eq!(
            from_markdown("\\*not em\\*"),
            doc(vec![para(vec![text("*not em*")])])
        );
    }

    #[test]
    fn markdown_lists() {
        let p = |t: &str| para(vec![text(t)]);
        assert_eq!(
            from_markdown("- one\n- two\n  1. a\n  2. b"),
            doc(vec![bullets(vec![
                item(vec![p("one")]),
                item(vec![
                    p("two"),
                    numbered(1, vec![item(vec![p("a")]), item(vec![p("b")])]),
                ]),
            ])])
        );
        assert_eq!(
            from_markdown("3) x\n4) y"),
            doc(vec![numbered(
                3,
                vec![item(vec![p("x")]), item(vec![p("y")])]
            )])
        );
        assert_eq!(
            from_markdown("- lazy\ncontinued"),
            doc(vec![bullets(vec![item(vec![para(vec![
                text("lazy"),
                hard_break(),
                text("continued"),
            ])])])])
        );
        assert_eq!(
            from_markdown("* first\n\n  second\n* third"),
            doc(vec![bullets(vec![
                item(vec![p("first"), p("second")]),
                item(vec![p("third")]),
            ])])
        );
        assert_eq!(
            from_markdown("1. step\n   ```sh\n   make\n   ```\n2. done"),
            doc(vec![numbered(
                1,
                vec![
                    item(vec![
                        p("step"),
                        json!({"type": "codeBlock", "attrs": {"language": "sh"}, "content": [text("make")]}),
                    ]),
                    item(vec![p("done")]),
                ]
            )])
        );
        assert_eq!(
            from_markdown("- - nested\n- # not a heading"),
            doc(vec![bullets(vec![
                item(vec![para(vec![]), bullets(vec![item(vec![p("nested")])])]),
                item(vec![p("# not a heading")]),
            ])])
        );
        assert_eq!(
            from_markdown("- a\n\nafter\n- b\n# H"),
            doc(vec![
                bullets(vec![item(vec![p("a")])]),
                p("after"),
                bullets(vec![item(vec![p("b")])]),
                json!({"type": "heading", "attrs": {"level": 1}, "content": [text("H")]}),
            ])
        );
    }

    #[test]
    fn markdown_round_trips_through_adf() {
        for md in [
            "## Goal\n\nMake **exports** use `csv`, see [docs](https://x.test)",
            "- one\n- two\n  1. a\n  2. b",
            "3. three\n4. four",
            "```php\necho 1;\n```",
            "> quoted\n>\n> - item",
            "---",
            "line one\nline two",
            "***both*** and ~~gone~~ and *em*, see <https://x.test/a>",
            "**[bold link](https://x.test)** and [`code`](https://y.test)",
            "- item\n  ```rust\n  let x = 1;\n  ```\n- next",
            "### Deep heading\n\nText",
        ] {
            assert_eq!(to_markdown(&from_markdown(md)), md);
        }
    }

    #[test]
    fn odd_markdown_still_converts() {
        for md in [
            "*é*",
            "é*x*é",
            "[é](ü",
            "`é",
            "_é_",
            "**",
            "*",
            "~~",
            "[]()",
            "<http://",
            ">",
            "-",
            "1.",
            "```",
            "\\",
            "a\\",
            "- a\n\n\n",
            "\t- tab\n\t\t- nested",
            "* * *",
            "#",
        ] {
            let doc = from_markdown(md);
            assert_eq!(doc["type"], "doc", "{md}");
        }
        assert_eq!(
            from_markdown("é **ü** ö"),
            doc(vec![para(vec![
                text("é "),
                marked("ü", json!([{"type": "strong"}])),
                text(" ö"),
            ])])
        );
    }
}
