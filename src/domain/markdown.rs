//! The block structure of GitLab Markdown that Kanso renders itself: fenced
//! code and images on a line of their own. The rest goes to tui-markdown.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chunk {
    Text(String),
    Code { lang: String, code: String },
    Image(ImageRef),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ImageRef {
    pub alt: String,
    /// As written: a full URL, or a path such as `/uploads/<secret>/a.png`.
    pub src: String,
}

impl ImageRef {
    /// The alt text, or the file name when GitLab left the default `image`.
    pub fn label(&self) -> String {
        let file = self.src.rsplit('/').next().unwrap_or(&self.src);
        match self.alt.trim() {
            "" | "image" => file.to_owned(),
            alt => alt.to_owned(),
        }
    }
}

/// `![alt](src)` alone on its line, with GitLab's optional `{width=..}`.
static IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^!\[([^\]]*)\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)(?:\{[^}]*\})?$"#)
        .expect("valid regex")
});

/// `![alt](src)` anywhere in a line, with GitLab's optional `{width=..}`.
static INLINE_IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"!\[([^\]]*)\]\(\s*<?([^)\s>]+)>?(?:\s+"[^"]*")?\s*\)(?:\{[^}]*\})?"#)
        .expect("valid regex")
});

/// A line of Markdown with its images named instead of spelled out, for
/// previews that show the text as it is.
pub fn name_images(line: &str) -> String {
    INLINE_IMAGE
        .replace_all(line, |found: &regex::Captures| {
            let image = ImageRef {
                alt: found[1].to_owned(),
                src: found[2].to_owned(),
            };
            format!("▣ {}", image.label())
        })
        .into_owned()
}

/// Splits Markdown into prose, fenced code blocks (``` or ~~~, at least
/// three, closed by the same character run) and images on a line of their
/// own. An unclosed fence runs to the end.
pub fn split(body: &str) -> Vec<Chunk> {
    let mut chunks = Vec::new();
    let mut text = String::new();
    let mut open: Option<(String, String, String)> = None; // fence, lang, code
    for line in body.lines() {
        let trimmed = line.trim_start();
        if let Some((fence, lang, code)) = &mut open {
            if trimmed.trim_end().starts_with(fence.as_str())
                && trimmed.trim_end().chars().all(|c| fence.starts_with(c))
            {
                chunks.push(Chunk::Code {
                    lang: std::mem::take(lang),
                    code: std::mem::take(code),
                });
                open = None;
            } else {
                code.push_str(line);
                code.push('\n');
            }
            continue;
        }
        if let Some(fence) = fence_of(trimmed) {
            if !text.is_empty() {
                chunks.push(Chunk::Text(std::mem::take(&mut text)));
            }
            let lang = trimmed[fence.len()..].trim().to_owned();
            open = Some((fence, lang, String::new()));
        } else if let Some(found) = IMAGE.captures(trimmed.trim_end()) {
            if !text.is_empty() {
                chunks.push(Chunk::Text(std::mem::take(&mut text)));
            }
            chunks.push(Chunk::Image(ImageRef {
                alt: found[1].to_owned(),
                src: found[2].to_owned(),
            }));
        } else {
            text.push_str(line);
            text.push('\n');
        }
    }
    if let Some((_, lang, code)) = open {
        chunks.push(Chunk::Code { lang, code });
    }
    if !text.is_empty() {
        chunks.push(Chunk::Text(text));
    }
    chunks
}

/// The images `split` finds, in order.
pub fn images_in(body: &str) -> Vec<ImageRef> {
    split(body)
        .into_iter()
        .filter_map(|chunk| match chunk {
            Chunk::Image(image) => Some(image),
            _ => None,
        })
        .collect()
}

fn fence_of(line: &str) -> Option<String> {
    let first = line.chars().next().filter(|c| *c == '`' || *c == '~')?;
    let run = line.chars().take_while(|c| *c == first).count();
    (run >= 3).then(|| first.to_string().repeat(run))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn previews_name_images_instead_of_spelling_them_out() {
        assert_eq!(
            name_images(
                "![Screenshot_2026-09-22](/uploads/861a/Screenshot.png){width=900 height=362}"
            ),
            "▣ Screenshot_2026-09-22"
        );
        assert_eq!(
            name_images("See ![image](/uploads/a/shot.png) and [a link](/x)"),
            "See ▣ shot.png and [a link](/x)"
        );
    }

    #[test]
    fn finds_images_on_their_own_line_but_not_in_code_or_prose() {
        let body = "Intro\n\n![image](/uploads/abc/shot.png){width=422 height=111}\n\n```\n![no](/x.png)\n```\nSee ![inline](/y.png) here\n  ![Login form](https://example.org/login.png \"title\")\n";
        assert_eq!(
            images_in(body),
            [
                ImageRef {
                    alt: "image".into(),
                    src: "/uploads/abc/shot.png".into()
                },
                ImageRef {
                    alt: "Login form".into(),
                    src: "https://example.org/login.png".into()
                },
            ]
        );
        assert_eq!(images_in(body)[0].label(), "shot.png");
        assert_eq!(images_in(body)[1].label(), "Login form");
    }
}
