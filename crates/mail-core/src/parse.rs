//! Turns a raw email into the text and headers the app shows.

use mail_parser::{AddressList, Message, MessageParser, PartKind};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Addr {
    pub name: String,
    pub addr: String,
}

impl Addr {
    /// The name if there is one, otherwise the address.
    pub fn short(&self) -> &str {
        if self.name.is_empty() {
            &self.addr
        } else {
            &self.name
        }
    }
    pub fn full(&self) -> String {
        if self.name.is_empty() {
            self.addr.clone()
        } else if self
            .name
            .chars()
            .all(|c| c.is_alphanumeric() || " .'_-".contains(c))
        {
            format!("{} <{}>", self.name, self.addr)
        } else {
            let name = self.name.replace(['"', '\\'], "");
            format!("\"{name}\" <{}>", self.addr)
        }
    }
}

pub fn join(list: &[Addr]) -> String {
    list.iter().map(Addr::full).collect::<Vec<_>>().join(", ")
}

#[derive(Clone, Debug, Default)]
pub struct Parsed {
    pub message_id: String,
    pub references: Vec<String>,
    pub from: Addr,
    pub to: Vec<Addr>,
    pub cc: Vec<Addr>,
    pub reply_to: Vec<Addr>,
    pub subject: String,
    pub body: String,
    pub links: Vec<String>,
    pub attachments: Vec<AttachmentInfo>,
    pub list_unsubscribe: Option<String>,
    pub one_click: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AttachmentInfo {
    pub name: String,
    pub mime: String,
    pub size: u64,
}

pub struct Attachment {
    pub info: AttachmentInfo,
    pub bytes: Vec<u8>,
}

/// Never fails: an unreadable email still shows up, just without a body.
pub fn parse(raw: &[u8]) -> Parsed {
    let Some(msg) = MessageParser::default().parse(raw) else {
        return Parsed {
            subject: "(unreadable email)".into(),
            body: "This email could not be read. Open it in Gmail instead.".into(),
            ..Default::default()
        };
    };
    let (body, links) = body_of(&msg);
    let mut references: Vec<String> = msg
        .references()
        .map(|l| l.iter().map(one_line).collect())
        .unwrap_or_default();
    if references.is_empty() {
        references = msg
            .in_reply_to()
            .map(|l| l.iter().map(one_line).collect())
            .unwrap_or_default();
    }
    let raw_header = |name: &str| {
        msg.headers()
            .all(name)
            .map(|h| String::from_utf8_lossy(h.raw_value()).into_owned())
            .map(|v| v.split_whitespace().collect::<Vec<_>>().join(" "))
            .next()
    };
    Parsed {
        message_id: msg.message_id().map(one_line).unwrap_or_default(),
        references,
        from: addrs(msg.from()).into_iter().next().unwrap_or_default(),
        to: addrs(msg.to()),
        cc: addrs(msg.cc()),
        reply_to: addrs(msg.reply_to()),
        subject: msg.subject().map(one_line).unwrap_or_default(),
        body,
        links,
        attachments: attachment_parts(&msg).map(|(i, _)| i).collect(),
        list_unsubscribe: raw_header("List-Unsubscribe").filter(|v| v.contains('<')),
        one_click: raw_header("List-Unsubscribe-Post").is_some_and(|v| {
            v.replace(' ', "")
                .eq_ignore_ascii_case("List-Unsubscribe=One-Click")
        }),
    }
}

pub fn attachments(raw: &[u8]) -> Vec<Attachment> {
    let Some(msg) = MessageParser::default().parse(raw) else {
        return vec![];
    };
    attachment_parts(&msg)
        .map(|(info, part)| Attachment {
            info,
            bytes: part.decoded().into_owned(),
        })
        .collect()
}

fn attachment_parts<'m>(
    msg: &'m Message<'m>,
) -> impl Iterator<Item = (AttachmentInfo, mail_parser::MessagePart<'m>)> + use<'m> {
    msg.attachments().enumerate().map(|(i, part)| {
        let mime = part
            .content_type()
            .map(|c| {
                format!("{}/{}", c.ctype(), c.subtype().unwrap_or("octet-stream")).to_lowercase()
            })
            .filter(|m| m.bytes().all(|b| b.is_ascii_graphic()))
            .unwrap_or_else(|| "application/octet-stream".into());
        let name = part
            .attachment_name()
            .map(safe_file_name)
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| {
                let ext = if mime == "message/rfc822" { ".eml" } else { "" };
                format!("attachment-{}{ext}", i + 1)
            });
        (
            AttachmentInfo {
                name,
                mime,
                size: part.decoded_len() as u64,
            },
            part,
        )
    })
}

/// Strips folders and hidden characters so a name can only land where it is saved.
pub fn safe_file_name(name: &str) -> String {
    let name = one_line(name);
    let last = name.rsplit(['/', '\\']).next().unwrap_or("");
    let clean: String = last
        .chars()
        .filter(|c| !"<>:\"|?*".contains(*c))
        .take(120)
        .collect();
    clean.trim().trim_start_matches('.').to_string()
}

fn addrs(list: Option<AddressList<'_>>) -> Vec<Addr> {
    let Some(list) = list else { return vec![] };
    list.mailboxes()
        .filter_map(|m| {
            let addr = one_line(m.address()?);
            let name = one_line(m.name().unwrap_or(""));
            (!addr.is_empty()).then(|| Addr {
                name: if name == addr { String::new() } else { name },
                addr,
            })
        })
        .collect()
}

/// Characters that could fake text direction, hide text or drive a terminal.
fn hidden(c: char) -> bool {
    (c.is_control() && c != '\n' && c != '\t')
        || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}'
            | '\u{FEFF}' | '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{180E}')
}

pub fn one_line(s: &str) -> String {
    let clean: String = s
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !hidden(*c))
        .collect();
    clean.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn body_of(msg: &Message<'_>) -> (String, Vec<String>) {
    let mut plain = String::new();
    for part in msg
        .text_body()
        .filter(|p| matches!(p.kind(), PartKind::Text))
    {
        part.text_into(&mut plain);
        plain.push('\n');
    }
    let mut html = String::new();
    for part in msg
        .html_body()
        .filter(|p| matches!(p.kind(), PartKind::Html))
    {
        part.text_into(&mut html);
    }
    if html.is_empty() {
        return plain_text(&plain);
    }
    let from_html = html_text(&html);
    // Marketing mail often has a stub plain part ("view in browser"), so use it only when it holds up.
    let plain_len = plain.trim().len();
    if plain_len > 0 && plain_len * 3 >= from_html.0.len() && !plain.contains("</") {
        plain_text(&plain)
    } else {
        from_html
    }
}

/// Plain text, with long web addresses replaced by numbered links.
pub fn plain_text(text: &str) -> (String, Vec<String>) {
    let mut links = Links::default();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = find_url(rest) {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = tail
            .find(|c: char| c.is_whitespace() || "<>\"".contains(c))
            .unwrap_or(tail.len());
        let mut url = &tail[..end];
        while let Some(last) = url.chars().last() {
            let unmatched = last == ')' && url.matches('(').count() < url.matches(')').count();
            if ".,;:!?'*]".contains(last) || unmatched {
                url = &url[..url.len() - last.len_utf8()];
            } else {
                break;
            }
        }
        if let Some(n) = links.add(url) {
            if url.len() <= 60 {
                out.push_str(&format!("{url} [{n}]"));
            } else {
                out.push_str(&format!("[{n}]"));
            }
        } else {
            out.push_str(url);
        }
        rest = &tail[url.len()..];
    }
    out.push_str(rest);
    (tidy(&out), links.urls)
}

fn find_url(s: &str) -> Option<usize> {
    match (s.find("https://"), s.find("http://")) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

#[derive(Default)]
struct Links {
    urls: Vec<String>,
}

impl Links {
    fn add(&mut self, url: &str) -> Option<usize> {
        let url = url.trim();
        let parsed = url::Url::parse(url).ok()?;
        if !matches!(parsed.scheme(), "http" | "https" | "mailto") {
            return None;
        }
        let url = parsed.to_string();
        if let Some(i) = self.urls.iter().position(|u| *u == url) {
            return Some(i + 1);
        }
        self.urls.push(url);
        Some(self.urls.len())
    }
}

/// Readable text from an HTML email. Links become `text [n]`; images are dropped.
///
/// Reads the HTML once from start to end without building a tree, so a hostile
/// email with extreme nesting cannot make it slow.
pub fn html_text(html: &str) -> (String, Vec<String>) {
    let mut links = Links::default();
    let mut out = String::new();
    // Inside a hidden element: its tag name and how many of the same name are open.
    let mut hiding: Option<(String, usize)> = None;
    // Address and text start of the open link. HTML links do not nest.
    let mut link: Option<(String, usize)> = None;
    // Open lists: the next number for `ol`, none for `ul`.
    let mut lists: Vec<Option<u32>> = vec![];
    let mut rest = html;
    while !rest.is_empty() {
        let Some(tag) = next_tag(rest) else {
            if hiding.is_none() {
                push_text(&mut out, rest);
            }
            break;
        };
        if hiding.is_none() {
            push_text(&mut out, &rest[..tag.start]);
        }
        rest = &rest[tag.end..];
        let name = tag.name.as_str();
        if let Some((hidden_name, depth)) = &mut hiding {
            if name == hidden_name {
                *depth = if tag.closing { *depth - 1 } else { *depth + 1 };
                if *depth == 0 {
                    hiding = None;
                }
            }
            continue;
        }
        if !tag.closing {
            if matches!(name, "script" | "style" | "title" | "noscript" | "textarea") {
                // Their content is not HTML, so jump straight to the end tag.
                let end = format!("</{name}");
                rest = find_ignore_case(rest, &end).map_or("", |i| &rest[i..]);
                continue;
            }
            let void = matches!(
                name,
                "br" | "hr" | "img" | "input" | "meta" | "link" | "area" | "col" | "wbr" | "source"
            );
            if !void
                && !tag.self_closing
                && (matches!(name, "template" | "svg") || is_hidden(tag.attrs))
            {
                hiding = Some((name.to_string(), 1));
                continue;
            }
        }
        match name {
            "br" => out.push('\n'),
            "hr" => out.push_str("\n----\n"),
            "li" if !tag.closing => match lists.last_mut() {
                Some(Some(n)) => {
                    out.push_str(&format!("\n{n}. "));
                    *n = n.saturating_add(1);
                }
                _ => out.push_str("\n- "),
            },
            "ul" | "ol" => {
                if tag.closing {
                    lists.pop();
                } else {
                    lists.push((name == "ol").then_some(1));
                }
                out.push_str("\n\n");
            }
            "td" | "th" if !tag.closing => out.push(' '),
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "table" | "pre" => {
                out.push_str("\n\n")
            }
            "div" | "tr" | "section" | "article" | "header" | "footer" => out.push('\n'),
            "a" => {
                if let Some((href, start)) = link.take() {
                    close_link(&mut out, &mut links, &href, start);
                }
                if !tag.closing {
                    link = attribute(tag.attrs, "href").map(|h| (h, out.len()));
                }
            }
            _ => {}
        }
    }
    if let Some((href, start)) = link {
        close_link(&mut out, &mut links, &href, start);
    }
    (tidy(&out), links.urls)
}

fn close_link(out: &mut String, links: &mut Links, href: &str, start: usize) {
    let Some(n) = links.add(href) else { return };
    if out[start..].trim().is_empty() {
        out.push_str(&format!("[link {n}] "));
    } else {
        out.truncate(out.trim_end().len());
        out.push_str(&format!(" [{n}] "));
    }
}

/// Adds text with entities decoded and runs of spaces collapsed.
fn push_text(out: &mut String, text: &str) {
    let mut space = out.is_empty() || out.ends_with([' ', '\n']);
    for c in html_escape::decode_html_entities(text).chars() {
        // A non-breaking space is kept, because it is there on purpose.
        if c.is_whitespace() && c != '\u{a0}' {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
}

struct Tag<'a> {
    /// Position of `<` and of the character after `>`.
    start: usize,
    end: usize,
    name: String,
    closing: bool,
    self_closing: bool,
    attrs: &'a str,
}

/// Finds the next tag or comment. A lone `<` is ordinary text.
fn next_tag(s: &str) -> Option<Tag<'_>> {
    let b = s.as_bytes();
    let mut from = 0;
    while let Some(i) = s[from..].find('<') {
        let start = from + i;
        let after = &s[start + 1..];
        let skip = |end: usize| Tag {
            start,
            end,
            name: String::new(),
            closing: false,
            self_closing: true,
            attrs: "",
        };
        if let Some(comment) = after.strip_prefix("!--") {
            let end = comment.find("-->").map_or(s.len(), |e| start + 4 + e + 3);
            return Some(skip(end));
        }
        if after.starts_with(['!', '?']) {
            return Some(skip(after.find('>').map_or(s.len(), |e| start + 1 + e + 1)));
        }
        let closing = after.starts_with('/');
        let name_at = start + 1 + closing as usize;
        if !b.get(name_at).is_some_and(u8::is_ascii_alphabetic) {
            from = start + 1;
            continue;
        }
        let name_len = s[name_at..]
            .find(|c: char| c.is_whitespace() || c == '>' || c == '/')
            .unwrap_or(s.len() - name_at);
        let attrs_at = name_at + name_len;
        // A `>` inside quotes does not end the tag.
        let mut quote = None;
        let mut close = s.len();
        for (i, c) in b.iter().enumerate().skip(attrs_at) {
            match (quote, c) {
                (None, b'>') => {
                    close = i;
                    break;
                }
                (None, b'"' | b'\'') if b[i - 1] == b'=' || b[i - 1].is_ascii_whitespace() => {
                    quote = Some(*c)
                }
                (Some(q), c) if q == *c => quote = None,
                _ => {}
            }
        }
        let attrs = &s[attrs_at..close];
        return Some(Tag {
            start,
            end: (close + 1).min(s.len()),
            name: s[name_at..attrs_at].to_ascii_lowercase(),
            closing,
            self_closing: attrs.ends_with('/'),
            attrs,
        });
    }
    None
}

fn attribute(attrs: &str, wanted: &str) -> Option<String> {
    let mut rest = attrs;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '/');
        if rest.is_empty() {
            return None;
        }
        let name_len = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let (name, after) = rest.split_at(name_len);
        let after = after.trim_start();
        let Some(value) = after.strip_prefix('=') else {
            rest = after;
            continue;
        };
        let value = value.trim_start();
        let (value, next) = match value.chars().next() {
            Some(q @ ('"' | '\'')) => value[1..].split_once(q).unwrap_or((&value[1..], "")),
            _ => value.split_at(value.find(char::is_whitespace).unwrap_or(value.len())),
        };
        if name.eq_ignore_ascii_case(wanted) {
            return Some(html_escape::decode_html_entities(value).into_owned());
        }
        rest = next;
    }
}

fn is_hidden(attrs: &str) -> bool {
    attribute(attrs, "style").is_some_and(|s| {
        let s: String = s
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .to_lowercase();
        s.contains("display:none") || s.contains("visibility:hidden")
    })
}

fn find_ignore_case(s: &str, lower: &str) -> Option<usize> {
    s.as_bytes()
        .windows(lower.len())
        .position(|w| w.eq_ignore_ascii_case(lower.as_bytes()))
}

/// Trims lines, drops hidden characters, and allows at most one blank line in a row.
fn tidy(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut blank = 0;
    for line in s.lines() {
        let line: String = line
            .chars()
            .map(|c| if c == '\u{a0}' { ' ' } else { c })
            .filter(|c| !hidden(*c))
            .collect();
        // Keep indentation in plain text, but not lines of only spaces.
        let line = line.replace('\t', "    ");
        let line = line.trim_end();
        if line.trim().is_empty() {
            blank += 1;
            continue;
        }
        if !out.is_empty() {
            out.push_str(if blank > 0 { "\n\n" } else { "\n" });
        }
        blank = 0;
        out.push_str(line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_becomes_text_with_numbered_links() {
        let (text, links) = html_text(
            r#"<html><head><title>no</title><style>p{}</style></head><body><p>Hello&nbsp;<b>Sam</b></p>
            <div style="display: none">preheader <p>nested</p></div>
            <p>Read <a href="https://example.com/a?x=1&amp;y=2">the post</a> or <a href="javascript:alert(1)">bad</a></p>
            <ul><li>One</li><li>Two</li></ul><a href="https://example.com/i"><img src="https://t.example/p.gif"></a></body></html>"#,
        );
        assert_eq!(
            text,
            "Hello Sam\n\nRead the post [1] or bad\n\n- One\n- Two\n\n[link 2]"
        );
        assert_eq!(
            links,
            ["https://example.com/a?x=1&y=2", "https://example.com/i"]
        );
    }

    #[test]
    fn plain_links() {
        let long = format!("https://example.com/{}", "a".repeat(80));
        let (text, links) = plain_text(&format!("See (https://example.com/x). Then {long}, ok"));
        assert_eq!(text, "See (https://example.com/x [1]). Then [2], ok");
        assert_eq!(links[1], long);
    }

    #[test]
    fn hostile_html_is_quick() {
        let started = std::time::Instant::now();
        for piece in [
            "<div>",
            "<b>",
            "<",
            "<a href='",
            "<a x ",
            "<!--",
            "</",
            "<script>",
            "<p style=display:none>",
            "<a href=https://a.example/",
            "<table><tr><td>",
        ] {
            html_text(&(piece.repeat(200_000) + "end"));
        }
        assert!(
            html_text(&("<div>".repeat(200_000) + "deep"))
                .0
                .contains("deep")
        );
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }

    #[test]
    fn odd_html() {
        assert_eq!(
            html_text("<ol><li>a<li>b</ol><ul><li>c</ul>").0,
            "1. a\n2. b\n\n- c"
        );
        assert_eq!(
            html_text("1 < 2 <b title='a > b'>x</b> &amp;lt; <!-- <p>no --> y").0,
            "1 < 2 x &lt; y"
        );
        assert_eq!(
            html_text("<STYLE>a{}</STYLE>ok<script>if (a<b) '</p>'</script>!").0,
            "ok!"
        );
        assert_eq!(
            html_text("a<div style='visibility:hidden'>b<div>c</div>d</div>e").0,
            "ae"
        );
        assert_eq!(
            html_text("<a href=\"https://x.example/\">one<a href='https://y.example/'>two").0,
            "one [1] two [2]"
        );
        assert_eq!(
            html_text("caf\u{e9}<br/>\u{1F600}<").0,
            "caf\u{e9}\n\u{1F600}<"
        );
    }

    #[test]
    fn headers_and_attachments() {
        let raw = b"From: \"Shop, Inc\" <news@shop.example>\r\nTo: a@b.example, C <c@d.example>\r\nSubject: =?UTF-8?Q?Caf=C3=A9_\x1b[31m?= now\r\nMessage-ID: <1@shop.example>\r\nList-Unsubscribe: <mailto:u@shop.example>,\r\n <https://shop.example/u?id=1>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=x\r\n\r\n--x\r\nContent-Type: text/plain\r\n\r\nHi there\r\n--x\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=\"../../.bashrc\"\r\n\r\nPDF\r\n--x--\r\n";
        let p = parse(raw);
        assert_eq!(
            p.from,
            Addr {
                name: "Shop, Inc".into(),
                addr: "news@shop.example".into()
            }
        );
        assert_eq!(p.from.full(), "\"Shop, Inc\" <news@shop.example>");
        assert_eq!(p.to.len(), 2);
        assert!(
            p.subject.starts_with("Café") && !p.subject.contains('\x1b'),
            "{}",
            p.subject
        );
        assert_eq!(p.body, "Hi there");
        assert_eq!(
            p.list_unsubscribe.as_deref(),
            Some("<mailto:u@shop.example>, <https://shop.example/u?id=1>")
        );
        assert!(p.one_click);
        assert_eq!(p.attachments[0].name, "bashrc");
        assert_eq!(attachments(raw)[0].bytes, b"PDF");
    }

    #[test]
    fn rubbish_is_survivable() {
        parse(b"");
        parse(&[0xff, 0xfe, 0, 1, 2]);
        parse(b"Subject: x");
    }
}
