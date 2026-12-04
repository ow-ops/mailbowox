//! HTML cleaning for the reader. Messages render where their own scripts
//! cannot run, but the markup is cleaned anyway: no scripts, forms, event
//! handlers or URL-loading styles, and no remote resources unless the user
//! asked (remote images track opens). Tracking pixels go even then.

use std::{
    borrow::Cow,
    cell::RefCell,
    collections::{BTreeSet, HashMap, HashSet},
    sync::{
        Arc, Mutex, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
};

use ammonia::{Builder, UrlRelative};
use html5ever::tokenizer::{
    BufferQueue, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
};
use percent_encoding::percent_decode_str;
use url::Url;

use crate::trackers;

pub(crate) struct Sanitized {
    pub html: String,
    pub has_remote_content: bool,
    pub blocked_remote: u32,
    pub trackers: Vec<String>,
    pub shown: HashSet<String>,
}

#[cfg(test)]
pub(crate) fn sanitize_html(html: &str, allow_remote: bool) -> Sanitized {
    sanitize_html_with(html, allow_remote, HashMap::new())
}

/// `inline` maps a Content-ID to the `data:` URL of that part; an image
/// that names one by `cid:` gets it as its source. Nothing else in the
/// markup can carry a `data:` URL.
pub(crate) fn sanitize_html_with(
    html: &str,
    allow_remote: bool,
    inline: HashMap<String, String>,
) -> Sanitized {
    let remote = Arc::new(AtomicU32::new(0));
    let seen = remote.clone();
    let pixels = tracking_pixels(html);
    let removed = Arc::new(Mutex::new(BTreeSet::new()));
    let trackers = removed.clone();
    let inline = Arc::new(
        inline
            .into_iter()
            .map(|(id, data)| (id, (data, AtomicBool::new(false))))
            .collect::<HashMap<_, _>>(),
    );
    let images = inline.clone();

    let html = Builder::default()
        // Its text would otherwise show above the message.
        .add_clean_content_tags(["title"])
        .add_generic_attributes(["style", "background", "bgcolor", "align", "valign"])
        .add_tag_attributes("img", ["srcset"])
        .add_url_schemes(["cid"])
        .url_relative(UrlRelative::Custom(Box::new(network_path)))
        .attribute_filter(move |element, attribute, value| {
            if element == "img"
                && attribute == "src"
                && let Some((data, shown)) = inline_source(value, &images)
            {
                shown.store(true, Ordering::Relaxed);
                return Some(data.clone().into());
            }
            if element == "img"
                && let Some(domain) = tracker(attribute, value, &pixels)
            {
                trackers
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(domain);
                return None;
            }
            filter_attribute(attribute, value, allow_remote, &seen)
        })
        .clean(html)
        .to_string();

    let remote = remote.load(Ordering::Relaxed);
    Sanitized {
        html,
        has_remote_content: remote > 0,
        blocked_remote: if allow_remote { 0 } else { remote },
        trackers: std::mem::take(&mut *removed.lock().unwrap_or_else(PoisonError::into_inner))
            .into_iter()
            .collect(),
        shown: inline
            .iter()
            .filter(|(_, (_, shown))| shown.load(Ordering::Relaxed))
            .map(|(id, _)| id.clone())
            .collect(),
    }
}

// Deny would drop a protocol-relative URL before the filter counts it as remote.
fn network_path(url: &str) -> Option<Cow<'_, str>> {
    url.starts_with("//")
        .then(|| Cow::Owned(format!("https:{url}")))
}

fn filter_attribute<'u>(
    attribute: &str,
    value: &'u str,
    allow_remote: bool,
    remote: &AtomicU32,
) -> Option<Cow<'u, str>> {
    let loads_remote = match attribute {
        "src" | "background" => is_remote_url(value),
        "srcset" => value.split(',').any(is_remote_url),
        "style" => {
            let lower = value.to_ascii_lowercase();
            if lower.contains("expression(") || lower.contains("javascript:") {
                return None;
            }
            // A backslash can spell either of them with CSS escapes.
            lower.contains("url(") || lower.contains("image-set(") || lower.contains('\\')
        }
        _ => false,
    };
    if !loads_remote {
        return Some(value.into());
    }
    remote.fetch_add(1, Ordering::Relaxed);
    allow_remote.then_some(value.into())
}

fn inline_source<'a>(
    value: &str,
    inline: &'a HashMap<String, (String, AtomicBool)>,
) -> Option<&'a (String, AtomicBool)> {
    let (scheme, id) = value.trim().split_once(':')?;
    if !scheme.eq_ignore_ascii_case("cid") {
        return None;
    }
    let id = percent_decode_str(id).decode_utf8().ok()?;
    inline.get(id.as_ref())
}

/// Stands for the message itself, which has no address: a URL that resolves
/// to another host loads from the network.
const MESSAGE: &str = "https://message.invalid/";

/// Parsed as a browser parses it (the URL standard drops tabs, newlines and
/// surrounding control characters), so a URL can't be written to look local
/// here and still load there.
fn is_remote_url(value: &str) -> bool {
    remote_url(value).is_some()
}

/// The URL a remote source loads, resolved, so the same image matches
/// however its `src` was written.
fn remote_url(value: &str) -> Option<Url> {
    let message = Url::parse(MESSAGE).ok()?;
    let url = message.join(value).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.host_str() != message.host_str())
        .then_some(url)
}

/// For the `src` and `srcset` of an image `tracking_pixels` found.
fn tracker(attribute: &str, value: &str, pixels: &Pixels) -> Option<String> {
    match attribute {
        "src" => pixels.sources.get(remote_url(value)?.as_str()).cloned(),
        "srcset" => pixels.srcsets.get(value).cloned(),
        _ => None,
    }
}

fn domain(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    psl::domain_str(host).unwrap_or(host).to_ascii_lowercase()
}

/// Who each tracker reports to: the service when it is a known one, else
/// the domain it loads from.
#[derive(Default)]
struct Pixels {
    /// By resolved URL.
    sources: HashMap<String, String>,
    srcsets: HashMap<String, String>,
}

#[derive(Default)]
struct PixelSink(RefCell<Pixels>);

impl TokenSink for PixelSink {
    type Handle = ();

    fn process_token(&self, token: Token, _line: u64) -> TokenSinkResult<()> {
        if let Token::TagToken(tag) = token
            && tag.kind == TagKind::StartTag
            && &*tag.name == "img"
        {
            let attribute = |name: &str| {
                tag.attrs
                    .iter()
                    .find(|attr| &*attr.name.local == name)
                    .map(|attr| &*attr.value)
            };
            if let Some(url) = attribute("src").and_then(remote_url)
                && let Some(reports_to) = reports_to(
                    &url,
                    &Look::of(
                        attribute("width"),
                        attribute("height"),
                        attribute("style").unwrap_or_default(),
                    ),
                )
            {
                let mut pixels = self.0.borrow_mut();
                if let Some(srcset) = attribute("srcset") {
                    pixels.srcsets.insert(srcset.to_owned(), reports_to.clone());
                }
                pixels.sources.insert(url.into(), reports_to);
            }
        }
        TokenSinkResult::Continue
    }
}

/// Remote images too small to see or hidden by their own style, and images
/// from a known tracking service that don't claim a size to show at: open
/// trackers. The sanitizer drops `<style>` blocks, so nothing else can hide one.
fn tracking_pixels(html: &str) -> Pixels {
    let input = BufferQueue::default();
    input.push_back(html.into());
    let tokenizer = Tokenizer::new(PixelSink::default(), TokenizerOpts::default());
    // The sink never pauses the tokenizer for a script, so feeding finishes.
    let _done = tokenizer.feed(&input);
    tokenizer.end();
    tokenizer.sink.0.take()
}

/// Some tracking services also serve a newsletter's real images, which say
/// how big they show.
fn reports_to(url: &Url, look: &Look) -> Option<String> {
    if look.unseen() {
        return Some(trackers::service(url.as_str()).map_or_else(|| domain(url), str::to_owned));
    }
    if look.sized() {
        return None;
    }
    trackers::service(url.as_str()).map(str::to_owned)
}

struct Look {
    width: Option<u32>,
    height: Option<u32>,
    hidden: bool,
}

impl Look {
    fn of(width: Option<&str>, height: Option<&str>, style: &str) -> Self {
        let mut look = Self {
            width: width.and_then(px),
            height: height.and_then(px),
            hidden: false,
        };
        for declaration in style.split(';') {
            let Some((property, value)) = declaration.split_once(':') else {
                continue;
            };
            let value = value.trim().to_ascii_lowercase();
            match property.trim().to_ascii_lowercase().as_str() {
                "width" => look.width = px(&value).or(look.width),
                "height" => look.height = px(&value).or(look.height),
                "display" => look.hidden |= value == "none",
                "visibility" => look.hidden |= value == "hidden",
                "opacity" => {
                    look.hidden |= value.parse::<f32>().is_ok_and(|opacity| opacity <= 0.0);
                }
                _ => {}
            }
        }
        look
    }

    /// No bigger than a pixel either way, nothing at all one way, or hidden.
    /// A one-pixel-high rule or spacer stays.
    fn unseen(&self) -> bool {
        self.hidden
            || self.width == Some(0)
            || self.height == Some(0)
            || self.width.is_some_and(|w| w <= 1) && self.height.is_some_and(|h| h <= 1)
    }

    fn sized(&self) -> bool {
        self.width.is_some_and(|w| w > 1) || self.height.is_some_and(|h| h > 1)
    }
}

/// A length in pixels, as `1`, `1px` or ` 0 `; `None` for any other unit.
fn px(value: &str) -> Option<u32> {
    let value = value.trim();
    value
        .strip_suffix("px")
        .unwrap_or(value)
        .trim()
        .parse()
        .ok()
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{sanitize_html, sanitize_html_with};

    #[test]
    fn remote_urls_written_to_slip_past_a_prefix_check_are_blocked() {
        for src in [
            "ht\ttps://t.test/p.gif",
            "\u{1}https://t.test/p.gif",
            "https\n://t.test/p.gif",
            " //t.test/p.gif",
            "/\t/t.test/p.gif",
            "HTTP://t.test/p.gif",
        ] {
            let out = sanitize_html(&format!("<img src=\"{src}\">"), false);
            assert_eq!(out.blocked_remote, 1, "{src:?}");
            assert!(!out.html.contains("t.test"), "{src:?}: {}", out.html);
        }
        for style in [
            "background: image-set('https://t.test/p.gif' 1x)",
            "background: \\75rl(https://t.test/p.gif)",
        ] {
            let out = sanitize_html(&format!("<p style=\"{style}\">x</p>"), false);
            assert_eq!(out.blocked_remote, 1, "{style:?}");
            assert!(!out.html.contains("t.test"), "{style:?}: {}", out.html);
        }
    }

    #[test]
    fn local_and_inline_sources_are_not_remote() {
        for src in [
            "cid:logo",
            "data:image/png;base64,AAAA",
            "logo.png",
            "/logo.png",
            "#top",
        ] {
            assert_eq!(
                sanitize_html(&format!("<img src=\"{src}\">"), false).blocked_remote,
                0,
                "{src:?}"
            );
        }
    }

    #[test]
    fn an_image_named_by_content_id_gets_its_data() {
        let inline = HashMap::from([(
            "logo@example".to_owned(),
            "data:image/png;base64,AAAA".to_owned(),
        )]);
        let out = sanitize_html_with(
            r#"<img src="CID:logo@example"><img src="cid:other"><a href="data:text/html,x">x</a>"#,
            false,
            inline,
        );
        assert!(out.html.contains(r#"src="data:image/png;base64,AAAA""#));
        assert!(out.html.contains(r#"src="cid:other""#));
        assert!(!out.html.contains("data:text/html"));
        assert_eq!(out.blocked_remote, 0);
    }

    #[test]
    fn scripts_and_their_content_are_removed() {
        let out = sanitize_html("<p>hi</p><script>alert(1)</script>", false);
        assert_eq!(out.html, "<p>hi</p>");
    }

    #[test]
    fn the_title_and_its_text_are_removed() {
        let out = sanitize_html(
            r#"<html><head><title>Hi <a style="color:inherit">x.test</a></title></head><body><p>hi</p></body></html>"#,
            false,
        );
        assert_eq!(out.html, "<p>hi</p>");
    }

    #[test]
    fn event_handlers_are_removed() {
        let out = sanitize_html(r#"<p onclick="steal()">hi</p>"#, false);
        assert_eq!(out.html, "<p>hi</p>");
    }

    #[test]
    fn forms_are_unwrapped() {
        let out = sanitize_html(
            r#"<form action="https://evil.test"><input name="pw"><button>go</button></form>"#,
            true,
        );
        assert!(!out.html.contains("<form"));
        assert!(!out.html.contains("<input"));
        assert!(!out.html.contains("<button"));
    }

    #[test]
    fn remote_images_are_blocked_and_reported() {
        let out = sanitize_html(r#"<img src="https://t.test/pixel.gif" alt="x">"#, false);
        assert!(out.has_remote_content);
        assert_eq!(out.blocked_remote, 1);
        assert!(!out.html.contains("t.test"));
        assert!(out.html.contains(r#"alt="x""#));
    }

    #[test]
    fn tracking_pixels_are_removed_even_with_remote_images_allowed() {
        for img in [
            r#"<img src="https://t.test/o.gif" width="1" height="1">"#,
            r#"<img src="https://t.test/o.gif" style="width: 1px; height:1PX">"#,
            r#"<img src="https://t.test/o.gif" width="600" height="0">"#,
            r#"<img src="https://t.test/o.gif" style="display:none">"#,
            r#"<img src="https://t.test/o.gif" style="opacity: 0">"#,
            r#"<img src="//t.test/o.gif" width=1 height=1 srcset="https://t.test/o2.gif 2x">"#,
            r#"<img src="https://t.test/o.gif?a=1&amp;b=2" width="1" height="1">"#,
        ] {
            for allow_remote in [false, true] {
                let out = sanitize_html(
                    &format!(r#"{img}<img src="https://cdn.test/logo.png">"#),
                    allow_remote,
                );
                assert_eq!(out.trackers, ["t.test"], "{img}");
                assert!(!out.html.contains("t.test"), "{img}: {}", out.html);
                assert_eq!(out.html.contains("cdn.test"), allow_remote, "{img}");
                assert_eq!(out.blocked_remote, u32::from(!allow_remote), "{img}");
            }
        }
    }

    #[test]
    fn a_known_service_is_named_and_its_sized_images_stay() {
        let out = sanitize_html(
            r#"<img src="https://t.hubspotemail.net/e1t/o/abc"><img src="https://t.hubspotemail.net/banner.png" width="600" height="200"><img src="https://list.test/o.gif" width="1" height="1">"#,
            true,
        );
        assert_eq!(out.trackers, ["HubSpot", "list.test"]);
        assert!(!out.html.contains("e1t/o/abc"), "{}", out.html);
        assert!(out.html.contains("banner.png"), "{}", out.html);
    }

    #[test]
    fn spacers_and_tiny_images_the_message_carries_are_not_trackers() {
        let inline = HashMap::from([("dot".to_owned(), "data:image/gif;base64,R0lGOD".to_owned())]);
        let out = sanitize_html_with(
            r#"<img src="https://t.test/rule.gif" width="1" height="20"><img src="cid:dot" width="1" height="1"><img src="https://t.test/s.gif" width="50%" height="1">"#,
            true,
            inline,
        );
        assert_eq!(out.trackers, Vec::<String>::new());
        assert!(
            out.html.contains("rule.gif")
                && out.html.contains("data:image/gif")
                && out.html.contains("s.gif")
        );
    }

    #[test]
    fn a_tracker_shows_once_however_often_it_appears() {
        let pixel = r#"<img src="https://a.mail.t.test/o.gif" width="1" height="1">"#;
        let other = r#"<img src="https://o.test/o.gif" width="0" height="0">"#;
        let out = sanitize_html(&format!("{pixel}{pixel}{other}"), false);
        assert_eq!(out.trackers, ["o.test", "t.test"]);
        assert_eq!(out.blocked_remote, 0);
        assert!(!out.has_remote_content);
    }

    #[test]
    fn remote_images_stay_when_allowed() {
        let out = sanitize_html(r#"<img src="https://t.test/a.png">"#, true);
        assert!(out.has_remote_content);
        assert_eq!(out.blocked_remote, 0);
        assert!(out.html.contains("https://t.test/a.png"));
    }

    #[test]
    fn protocol_relative_and_srcset_urls_count_as_remote() {
        let out = sanitize_html(
            r#"<img src="//t.test/a.png"><img srcset="a.png 1x, https://t.test/b.png 2x">"#,
            false,
        );
        assert!(out.has_remote_content);
        assert!(!out.html.contains("t.test"));
    }

    #[test]
    fn protocol_relative_images_are_counted_and_load_over_https_once_allowed() {
        let html = r#"<img src="//t.test/a.png">"#;
        let blocked = sanitize_html(html, false);
        assert_eq!(blocked.blocked_remote, 1);
        assert!(!blocked.html.contains("t.test"));
        let allowed = sanitize_html(html, true);
        assert!(allowed.html.contains(r#"src="https://t.test/a.png""#));
    }

    #[test]
    fn relative_urls_are_removed() {
        let out = sanitize_html(r#"<img src="a.png"><a href="/x">l</a>"#, true);
        assert_eq!(out.html, "<img><a rel=\"noopener noreferrer\">l</a>");
    }

    #[test]
    fn cid_images_are_kept() {
        let out = sanitize_html(r#"<img src="cid:logo@example">"#, false);
        assert!(!out.has_remote_content);
        assert_eq!(out.blocked_remote, 0);
        assert!(out.html.contains(r#"src="cid:logo@example""#));
    }

    #[test]
    fn styles_loading_urls_are_dropped() {
        let out = sanitize_html(
            r#"<p style="color: red">a</p><div style="background: url(https://t.test/x)">b</div>"#,
            false,
        );
        assert!(out.has_remote_content);
        assert!(out.html.contains("color: red"));
        assert!(!out.html.contains("t.test"));
    }

    #[test]
    fn background_attributes_are_remote_content() {
        let out = sanitize_html(
            r#"<table background="http://t.test/bg.png"></table>"#,
            false,
        );
        assert!(out.has_remote_content);
        assert!(!out.html.contains("t.test"));
    }

    #[test]
    fn every_blocked_load_is_counted() {
        let out = sanitize_html(
            r#"<img src="https://t.test/photo.jpg">
               <img srcset="https://t.test/logo.png 2x">
               <table background="http://t.test/bg.png"></table>
               <div style="background-image: url('https://t.test/x.png')">b</div>
               <img src="cid:inline@example">
               <a href="https://example.org">link</a>"#,
            false,
        );
        assert_eq!(out.blocked_remote, 4);
    }

    #[test]
    fn style_blocks_and_links_to_stylesheets_are_removed() {
        let out = sanitize_html(
            r#"<link rel="stylesheet" href="https://t.test/a.css"><style>p{}</style><p>x</p>"#,
            false,
        );
        assert_eq!(out.html, "<p>x</p>");
    }

    #[test]
    fn javascript_links_are_removed() {
        let out = sanitize_html(r#"<a href="javascript:alert(1)">x</a>"#, true);
        assert!(!out.html.contains("javascript"));
    }

    #[test]
    fn plain_links_are_kept_without_counting_as_remote() {
        let out = sanitize_html(r#"<a href="https://example.org">x</a>"#, false);
        assert!(!out.has_remote_content);
        assert!(out.html.contains(r#"href="https://example.org""#));
    }
}
