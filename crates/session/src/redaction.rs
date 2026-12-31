//! Removes credentials from text before the SDK stores or returns it.
use regex_lite::Regex;
use std::sync::LazyLock;

const MIN_SECRET_CHARS: usize = 3;
const MAX_TRANSPORT_DETAIL_CHARS: usize = 512;

fn pattern(source: &str) -> Regex {
    Regex::new(source).expect("static redaction pattern")
}

static TOKEN_QUERY: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)([?&]token=)[^&\s#]+"));
static BEARER: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]+"));
static SECRET_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)\b(token|pkey|algo[_-]?key|secret|password|authorization)\s*[:=]\s*[^\s,;]+")
});
static HTTP_URL: LazyLock<Regex> = LazyLock::new(|| pattern(r#"(?i)https?://[^\s"'<>]+"#));
static CREDENTIAL_QUERY: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i)([?&](?:token|access_token|auth|authorization|key|secret|signature|sig|expires)=)[^&\s#]+",
    )
});
static FIRMWARE_ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?i)\b(token|secret|password|authorization|api[_-]?key)\s*[:=]\s*[^\s,;]+")
});
static URL_USERINFO: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)\b([a-z][a-z0-9+.-]*://)[^/\s?#]*@"));

/// Replace the supplied secrets and any recognizable credential in `text`.
/// Secrets shorter than three characters are ignored, because replacing them
/// would destroy unrelated text.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn redact_text(text: String, secrets: Vec<String>) -> String {
    let mut secrets: Vec<_> = secrets
        .iter()
        .filter(|secret| secret.chars().count() >= MIN_SECRET_CHARS)
        .collect();
    secrets.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    let text = secrets
        .into_iter()
        .fold(text, |text, secret| text.replace(secret, "[redacted]"));
    let text = TOKEN_QUERY.replace_all(&text, "${1}[redacted]");
    let text = BEARER.replace_all(&text, "Bearer [redacted]");
    SECRET_ASSIGNMENT
        .replace_all(&text, "${1}=[redacted]")
        .into_owned()
}

/// Keep only the scheme, host and path of a URL.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn redact_url_for_display(url: String) -> String {
    display_url(&url).unwrap_or_else(|| "[invalid-url]".into())
}

fn display_url(url: &str) -> Option<String> {
    let url = url.trim();
    let (scheme, rest) = url.split_once("://")?;
    let valid_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    let rest = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let (authority, path) = rest.split_at(rest.find(['/', '\\']).unwrap_or(rest.len()));
    let host = authority.rsplit('@').next()?.to_ascii_lowercase();
    if !valid_scheme
        || host.is_empty()
        || host.starts_with(':')
        || rest.contains(char::is_whitespace)
    {
        return None;
    }
    let scheme = scheme.to_ascii_lowercase();
    let host = match scheme.as_str() {
        "https" | "wss" => host.strip_suffix(":443").unwrap_or(&host),
        "http" | "ws" => host.strip_suffix(":80").unwrap_or(&host),
        _ => &host,
    };
    let path = if path.is_empty() { "/" } else { path };
    Some(format!("{scheme}://{host}{path}"))
}

/// Remove URL credentials, query tokens and authorization values from a
/// firmware download or installation message.
#[cfg_attr(feature = "uniffi", uniffi::export)]
pub fn redact_firmware_text(text: String) -> String {
    let text = HTTP_URL.replace_all(&text, |found: &regex_lite::Captures| {
        display_url(&found[0]).unwrap_or_else(|| "[invalid-url]".into())
    });
    let text = CREDENTIAL_QUERY.replace_all(&text, "${1}[redacted]");
    let text = BEARER.replace_all(&text, "Bearer [redacted]");
    FIRMWARE_ASSIGNMENT
        .replace_all(&text, "${1}=[redacted]")
        .into_owned()
}

/// Bounded adapter failure text without credentials.
pub(crate) fn transport_detail(detail: &str, secrets: &[String]) -> String {
    // Configured secrets go first: a pattern may otherwise split one of them.
    let text = redact_text(detail.trim().to_owned(), secrets.to_vec());
    let text = redact_firmware_text(text);
    URL_USERINFO
        .replace_all(&text, "${1}")
        .chars()
        .take(MAX_TRANSPORT_DETAIL_CHARS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_text_loses_configured_secrets_and_tokens() {
        assert_eq!(
            redact_text(
                "ws://localhost/?token=example-value status demo-value".into(),
                vec!["demo-value".into()],
            ),
            "ws://localhost/?token=[redacted] status [redacted]"
        );
        assert_eq!(
            redact_text(
                "ab abcd abc".into(),
                vec!["ab".into(), "abc".into(), "abcd".into()]
            ),
            "ab [redacted] [redacted]"
        );
        assert_eq!(
            redact_text("AlgoKey: k1, PKEY=k2; bearer a.b".into(), vec![]),
            "AlgoKey=[redacted], PKEY=[redacted]; Bearer [redacted]"
        );
        assert_eq!(redact_text("user denied".into(), vec![]), "user denied");
    }

    #[test]
    fn firmware_text_loses_url_credentials_query_tokens_and_bearer_headers() {
        let url = "https://user:pa55word@firmware.invalid/file.bin?token=topsecret&x=1";
        assert_eq!(
            redact_url_for_display(url.into()),
            "https://firmware.invalid/file.bin"
        );
        let message = redact_firmware_text(format!(
            "failed {url} Authorization: Bearer abc.def token=inline-secret password: hunter2"
        ));
        for secret in [
            "pa55word",
            "topsecret",
            "abc.def",
            "inline-secret",
            "hunter2",
        ] {
            assert!(!message.contains(secret), "{message}");
        }
        assert!(message.contains("https://firmware.invalid/file.bin"));
    }

    #[test]
    fn display_urls_are_normalized_or_rejected() {
        for (url, expected) in [
            ("HTTPS://Host.Invalid:443?key=1", "https://host.invalid/"),
            ("http://host.invalid:8080/a#b", "http://host.invalid:8080/a"),
            ("https://a@b@host.invalid/p", "https://host.invalid/p"),
            ("not a url", "[invalid-url]"),
            ("https://?token=abc", "[invalid-url]"),
        ] {
            assert_eq!(redact_url_for_display(url.into()), expected);
        }
    }

    #[test]
    fn transport_details_keep_the_cause_and_stay_bounded() {
        assert_eq!(
            transport_detail("write exploded at ws://me:pw@127.0.0.1:1/?token=t1", &[]),
            "write exploded at ws://127.0.0.1:1/?token=[redacted]"
        );
        assert_eq!(
            transport_detail(&"가".repeat(900), &[]).chars().count(),
            512
        );
    }
}
