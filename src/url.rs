//! The parts of Python's `urllib.parse` the server relied on, with the same
//! results: `urlsplit`, `unquote` and `parse_qs`.

pub struct Split<'a> {
    pub scheme: String,
    pub netloc: &'a str,
    pub path: &'a str,
    pub query: &'a str,
}

impl Split<'_> {
    /// Lowercased host without brackets, if any (`SplitResult.hostname`).
    pub fn hostname(&self) -> Option<String> {
        let host = self.netloc.rsplit_once('@').map_or(self.netloc, |(_, host)| host);
        let host = if let Some(rest) = host.strip_prefix('[') {
            rest.split(']').next().unwrap_or_default()
        } else {
            host.split(':').next().unwrap_or_default()
        };
        (!host.is_empty()).then(|| host.to_lowercase())
    }

    /// The user name, if the netloc has user information (`SplitResult.username`).
    pub fn username(&self) -> Option<&str> {
        self.netloc
            .rsplit_once('@')
            .map(|(userinfo, _)| userinfo.split(':').next().unwrap_or_default())
    }
}

/// `urllib.parse.urlsplit`; `Err` where Python raises `ValueError`.
pub fn split(url: &str) -> Result<Split<'_>, ()> {
    // WHATWG: leading C0 controls and spaces are dropped. Tabs and newlines
    // inside the URL are removed by Python; such URLs are rejected here instead.
    let url = url.trim_start_matches(|c: char| c <= ' ');
    if url.contains(['\t', '\r', '\n']) {
        return Err(());
    }
    let mut rest = url;
    let mut scheme = String::new();
    if let Some(colon) = url.find(':') {
        let candidate = &url[..colon];
        if colon > 0
            && candidate.starts_with(|c: char| c.is_ascii_alphabetic())
            && candidate
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            scheme = candidate.to_ascii_lowercase();
            rest = &url[colon + 1..];
        }
    }
    let mut netloc = "";
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        netloc = &after[..end];
        rest = &after[end..];
        if netloc.contains('[') != netloc.contains(']') {
            return Err(());
        }
    }
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    Ok(Split {
        scheme,
        netloc,
        path,
        query,
    })
}

/// `urllib.parse.unquote`: percent-decoding, then UTF-8 with replacement.
pub fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(byte) = bytes.get(index + 1..index + 3).and_then(|hex| {
                std::str::from_utf8(hex)
                    .ok()
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            })
        {
            decoded.push(byte);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

/// `urllib.parse.parse_qs` as name/value pairs in order: `&`-separated,
/// pairs without `=` or with an empty value are ignored, `+` is a space.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .filter(|(_, value)| !value.is_empty())
        .map(|(name, value)| (unquote(&name.replace('+', " ")), unquote(&value.replace('+', " "))))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_like_urlsplit() {
        let url = split("file:///tmp/a%20b.png?x=1#frag").unwrap();
        assert_eq!(
            (url.scheme.as_str(), url.netloc, url.path, url.query),
            ("file", "", "/tmp/a%20b.png", "x=1")
        );
        let url = split("HTTPS://User:pw@Example.COM:8080/art.jpg").unwrap();
        assert_eq!(url.scheme, "https");
        assert_eq!(url.hostname().as_deref(), Some("example.com"));
        assert_eq!(url.username(), Some("User"));
        let url = split("/cover?id=abc").unwrap();
        assert_eq!(
            (url.scheme.as_str(), url.netloc, url.path, url.query),
            ("", "", "/cover", "id=abc")
        );
        assert_eq!(split("//evil.test/x").unwrap().netloc, "evil.test");
        assert_eq!(split("javascript:alert(1)").unwrap().scheme, "javascript");
        assert_eq!(split("  file://localhost/x").unwrap().netloc, "localhost");
        assert!(split("http://[::1/x").is_err());
        assert_eq!(split("http://[::1]:80/").unwrap().hostname().as_deref(), Some("::1"));
        assert_eq!(split("http:///no-host").unwrap().hostname(), None);
        assert_eq!(split("1http://x").unwrap().scheme, "");
    }

    #[test]
    fn unquotes_bytes_as_utf8() {
        assert_eq!(unquote("/tmp/ok%C5%82adka%20%231%262.png"), "/tmp/okładka #1&2.png");
        assert_eq!(unquote("%zz%4"), "%zz%4");
        assert_eq!(unquote("bad%00path"), "bad\0path");
        assert_eq!(unquote("%ff"), "\u{fffd}");
    }

    #[test]
    fn parses_queries_like_parse_qs() {
        assert_eq!(parse_query("id=abc"), [("id".to_owned(), "abc".to_owned())]);
        assert_eq!(parse_query("id=a&id=b").len(), 2);
        assert!(parse_query("id=").is_empty());
        assert!(parse_query("id").is_empty());
        assert!(parse_query("").is_empty());
        assert_eq!(parse_query("i%64=a+b;c")[0], ("id".to_owned(), "a b;c".to_owned()));
    }
}
