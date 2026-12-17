//! Raw messages and headers, as IMAP hands them over, into `domain::mail`.

use base64::Engine;
use jiff::Timestamp;
use mail_parser::{AddressList, MessageParser};

use crate::domain::mail::{Address, MailBody, MailMessage, tidy};

/// Flags and sizes come from the IMAP fetch, the rest from the headers.
pub struct Fetched<'a> {
    pub folder: &'a str,
    pub uid: u32,
    pub seen: bool,
    pub flagged: bool,
    pub answered: bool,
    pub size: u32,
    pub internal_date: Option<Timestamp>,
    /// The header, or the whole message.
    pub raw: &'a [u8],
}

fn addresses(list: Option<AddressList>) -> Vec<Address> {
    list.map(|list| {
        list.mailboxes()
            .map(|m| Address {
                name: m.name().unwrap_or_default().trim().to_owned(),
                email: m.address().unwrap_or_default().trim().to_owned(),
            })
            .collect()
    })
    .unwrap_or_default()
}

/// The conversation part of Outlook's Thread-Index: its first 22 bytes
/// (a timestamp and a GUID), the same for every message of a conversation.
fn thread_index(value: &str) -> Option<String> {
    let compact: String = value.split_whitespace().collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(compact)
        .ok()?;
    if bytes.len() < 22 {
        return None;
    }
    Some(format!(
        "ti:{}",
        bytes[..22]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    ))
}

pub fn message(fetched: &Fetched) -> MailMessage {
    let parsed = MessageParser::default().parse_headers(fetched.raw);
    let Some(parsed) = parsed else {
        return MailMessage {
            folder: fetched.folder.to_owned(),
            uid: fetched.uid,
            message_id: String::new(),
            conversation: String::new(),
            subject: String::new(),
            from: Address::default(),
            to: vec![],
            cc: vec![],
            date: fetched.internal_date,
            seen: fetched.seen,
            flagged: fetched.flagged,
            answered: fetched.answered,
            attachments: false,
            size: fetched.size,
            links: vec![],
        };
    };
    let mut links: Vec<String> = Vec::new();
    if let Some(value) = parsed
        .headers()
        .get("thread-index")
        .and_then(|h| std::str::from_utf8(h.raw_value()).ok())
        .and_then(thread_index)
    {
        links.push(value);
    }
    for list in [parsed.in_reply_to(), parsed.references()]
        .into_iter()
        .flatten()
    {
        for id in list.iter() {
            let id = id.trim().to_owned();
            if !id.is_empty() && !links.contains(&id) {
                links.push(id);
            }
        }
    }
    let date = parsed
        .date()
        .and_then(|d| Timestamp::from_second(d.to_timestamp()).ok())
        .or(fetched.internal_date);
    let content_type = parsed
        .headers()
        .get("content-type")
        .map(|h| String::from_utf8_lossy(h.raw_value()).to_lowercase())
        .unwrap_or_default();
    MailMessage {
        folder: fetched.folder.to_owned(),
        uid: fetched.uid,
        message_id: parsed.message_id().unwrap_or_default().trim().to_owned(),
        conversation: String::new(),
        subject: parsed.subject().unwrap_or_default().trim().to_owned(),
        from: addresses(parsed.from())
            .into_iter()
            .next()
            .unwrap_or_default(),
        to: addresses(parsed.to()),
        cc: addresses(parsed.cc()),
        date,
        seen: fetched.seen,
        flagged: fetched.flagged,
        answered: fetched.answered,
        attachments: content_type.contains("multipart/mixed"),
        size: fetched.size,
        links,
    }
}

/// The readable text: the plain text part, else the HTML one turned into
/// text, and the names of the attachments.
pub fn body(raw: &[u8]) -> MailBody {
    let Some(parsed) = MessageParser::default().parse(raw) else {
        return MailBody::default();
    };
    let text = parsed
        .body_text(0)
        .map(|t| t.into_owned())
        .unwrap_or_default();
    let attachment_names = parsed
        .attachments()
        .filter_map(|part| part.attachment_name().map(str::to_owned))
        .collect();
    // A text-only message lists its text part as its HTML body too.
    let html = parsed
        .html_body()
        .find(|part| matches!(part.kind(), mail_parser::PartKind::Html))
        .and_then(|part| part.text())
        .map(|html| html.into_owned());
    let inline = parsed
        .parts()
        .filter(|part| {
            part.content_type()
                .is_some_and(|t| t.ctype().eq_ignore_ascii_case("image"))
        })
        .filter_map(|part| {
            let id = part.content_id()?.trim_matches(['<', '>']).to_owned();
            Some((id, std::sync::Arc::new(part.decoded().into_owned())))
        })
        .collect();
    MailBody {
        text: tidy(&text.replace('\r', "")),
        attachment_names,
        html,
        inline,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAW: &[u8] = b"From: Mila Peters <mila@acme.example>\r\n\
To: Robin Vos <robin@acme.example>, ops@acme.example\r\n\
Subject: RE: Invoice export\r\n\
Date: Tue, 15 Dec 2026 10:00:00 +0100\r\n\
Message-ID: <b@acme.example>\r\n\
In-Reply-To: <a@acme.example>\r\n\
References: <a@acme.example>\r\n\
Thread-Index: AQHbTq8Z3w8k2l0iRUa3Yv9cJ1H5pAAAABCD\r\n\
Content-Type: multipart/mixed; boundary=\"b\"\r\n\
\r\n\
--b\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<p>Looks <b>good</b> to me.</p>\r\n\
--b\r\n\
Content-Type: application/pdf; name=\"invoice.pdf\"\r\n\
Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
\r\n\
JVBERi0=\r\n\
--b--\r\n";

    #[test]
    fn headers_become_a_message_linked_to_its_conversation() {
        let m = message(&Fetched {
            folder: "INBOX",
            uid: 7,
            seen: true,
            flagged: false,
            answered: false,
            size: 900,
            internal_date: None,
            raw: RAW,
        });
        assert_eq!(m.subject, "RE: Invoice export");
        assert_eq!(m.from.label(), "Mila Peters");
        assert_eq!(m.from.email, "mila@acme.example");
        assert_eq!(m.to.len(), 2);
        assert_eq!(m.message_id, "b@acme.example");
        assert!(m.links[0].starts_with("ti:"), "{:?}", m.links);
        assert!(m.links.contains(&"a@acme.example".to_owned()));
        assert!(m.attachments);
        assert_eq!(m.date.unwrap().to_string(), "2026-12-15T09:00:00Z");
    }

    #[test]
    fn the_body_is_text_even_when_only_html_was_sent() {
        let b = body(RAW);
        assert_eq!(b.text, "Looks good to me.");
        assert_eq!(b.attachment_names, ["invoice.pdf"]);
    }
}
