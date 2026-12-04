//! Open trackers known by service, from the list in `data/trackers.tsv`.

use std::sync::LazyLock;

use regex_lite::{Regex, RegexBuilder};

const LIST: &str = include_str!("../data/trackers.tsv");

/// Most patterns are plain text, which a substring search finds far faster
/// than `regex_lite` does.
enum Pattern {
    /// Lowercased, with its dots taken as dots.
    Text(String),
    Regex(Regex),
}

static TRACKERS: LazyLock<Vec<(&str, Pattern)>> = LazyLock::new(|| {
    patterns()
        .filter_map(|(service, pattern)| Some((service, compile(pattern)?)))
        .collect()
});

fn patterns() -> impl Iterator<Item = (&'static str, &'static str)> {
    LIST.lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('\t'))
}

fn compile(pattern: &str) -> Option<Pattern> {
    let text = pattern.replace("\\?", "?").replace("\\.", ".");
    let syntax = pattern.replace("\\?", "").replace("\\.", "");
    if !syntax.contains([
        '\\', '[', ']', '(', ')', '*', '+', '?', '{', '}', '|', '^', '$',
    ]) {
        return Some(Pattern::Text(text.to_ascii_lowercase()));
    }
    let regex = RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .ok()?;
    Some(Pattern::Regex(regex))
}

/// The service whose tracker loads from `url`, if it is a known one.
pub(crate) fn service(url: &str) -> Option<&'static str> {
    let lower = url.to_ascii_lowercase();
    TRACKERS
        .iter()
        .find(|(_, pattern)| match pattern {
            Pattern::Text(text) => lower.contains(text.as_str()),
            Pattern::Regex(regex) => regex.is_match(url),
        })
        .map(|(service, _)| *service)
}

#[cfg(test)]
mod tests {
    use super::{TRACKERS, patterns, service};

    #[test]
    fn every_pattern_compiles() {
        assert_eq!(TRACKERS.len(), patterns().count());
    }

    #[test]
    fn names_the_service_whatever_the_case() {
        assert_eq!(
            service("https://T.HubSpotEmail.net/e1t/o/x"),
            Some("HubSpot")
        );
        assert_eq!(service("https://x.test/lt.php?l=1"), Some("ActiveCampaign"));
        assert_eq!(service("https://mkt123.com/open/1"), Some("Acoustic"));
        assert_eq!(service("https://cdn.example.org/logo.png"), None);
    }
}
