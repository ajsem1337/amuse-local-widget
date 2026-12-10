//! The widget's local HTTP server: explicit routes only, localhost hosts and
//! same-origin requests only, no CORS. Request handling follows Python's
//! `BaseHTTPRequestHandler` (HTTP/1.0 responses, one request per connection).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::cover::Covers;
use crate::metadata::{Cached, Source};
use crate::url;

const SOCKET_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_LINE: u64 = 65536;
const MAX_HEADERS: usize = 100;
const MAX_CONNECTIONS: usize = 256;

pub struct App<S> {
    /// Directory holding index.html, read on every request so a new theme applies at once.
    pub root: PathBuf,
    pub metadata: Cached<S>,
    pub covers: Arc<Covers>,
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
}

impl Response {
    fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            content_type: "text/plain",
            body: body.as_bytes().to_vec(),
        }
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        414 => "Request-URI Too Long",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        505 => "HTTP Version Not Supported",
        _ => "Error",
    }
}

/// RFC 7231 IMF-fixdate.
fn http_date(time: SystemTime) -> String {
    let secs = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    const WEEKDAYS: [&str; 7] = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"];
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}, {day:02} {} {year} {:02}:{:02}:{:02} GMT",
        WEEKDAYS[days.rem_euclid(7) as usize],
        MONTHS[(month - 1) as usize],
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

fn write_response(stream: &mut TcpStream, response: &Response) {
    let head = format!(
        "HTTP/1.0 {} {}\r\nDate: {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nCross-Origin-Resource-Policy: same-origin\r\nReferrer-Policy: no-referrer\r\n\
         Connection: close\r\n\r\n",
        response.status,
        reason(response.status),
        http_date(SystemTime::now()),
        response.content_type,
        response.body.len()
    );
    let _ = stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(&response.body));
    let _ = stream.flush();
}

/// A line of at most MAX_LINE bytes, without its line ending; `Err(true)` if longer.
fn read_line(reader: &mut impl BufRead) -> Result<Option<String>, bool> {
    let mut line = Vec::new();
    let read = reader
        .take(MAX_LINE + 1)
        .read_until(b'\n', &mut line)
        .map_err(|_| false)?;
    if read == 0 {
        return Ok(None);
    }
    if line.len() as u64 > MAX_LINE {
        return Err(true);
    }
    while line.last().is_some_and(|b| *b == b'\n' || *b == b'\r') {
        line.pop();
    }
    // Python decodes the request as ISO-8859-1.
    Ok(Some(line.iter().map(|&b| b as char).collect()))
}

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
}

impl Request {
    /// The first header with this name, like `email.message.Message.get`.
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

fn parse(reader: &mut impl BufRead) -> Result<Option<Request>, Response> {
    let line = match read_line(reader) {
        Ok(Some(line)) => line,
        Ok(None) | Err(false) => return Ok(None),
        Err(true) => return Err(Response::text(414, "Request-URI Too Long")),
    };
    let words: Vec<&str> = line.split_whitespace().collect();
    if words.is_empty() {
        return Ok(None);
    }
    if words.len() >= 3 {
        let version = words[words.len() - 1];
        let numbers = version.strip_prefix("HTTP/").and_then(|v| v.split_once('.'));
        let Some((major, minor)) = numbers.and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?)))
        else {
            return Err(Response::text(400, "Bad request version"));
        };
        if (major, minor) >= (2, 0) {
            return Err(Response::text(505, "Invalid HTTP version"));
        }
    }
    if !(2..=3).contains(&words.len()) {
        return Err(Response::text(400, "Bad request syntax"));
    }
    if words.len() == 2 && words[0] != "GET" {
        return Err(Response::text(400, "Bad HTTP/0.9 request type"));
    }
    let method = words[0].to_owned();
    let mut target = words[1].to_owned();
    // Python 3.12: a target starting with // is not a network path.
    if target.starts_with("//") {
        target = format!("/{}", target.trim_start_matches('/'));
    }
    let mut headers: Vec<(String, String)> = Vec::new();
    if words.len() == 3 {
        loop {
            let line = match read_line(reader) {
                Ok(Some(line)) => line,
                Ok(None) => break,
                Err(true) => return Err(Response::text(431, "Line too long")),
                Err(false) => return Ok(None),
            };
            if line.is_empty() {
                break;
            }
            if line.starts_with([' ', '\t']) {
                if let Some((_, value)) = headers.last_mut() {
                    value.push(' ');
                    value.push_str(line.trim());
                }
                continue;
            }
            if headers.len() >= MAX_HEADERS {
                return Err(Response::text(431, "Too many headers"));
            }
            if let Some((name, value)) = line.split_once(':') {
                headers.push((name.trim().to_owned(), value.trim().to_owned()));
            }
        }
    }
    Ok(Some(Request {
        method,
        target,
        headers,
    }))
}

impl<S: Source> App<S> {
    fn respond(&self, request: &Request, port: u16) -> Response {
        if request.method != "GET" {
            return Response::text(501, &format!("Unsupported method ('{}')", request.method));
        }
        let allowed = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
        let host = request.header("Host").unwrap_or_default().to_lowercase();
        if !allowed.contains(&host) {
            return Response::text(403, "Forbidden host");
        }
        if request.header("Sec-Fetch-Site") == Some("cross-site") {
            return Response::text(403, "Forbidden origin");
        }
        if let Some(origin) = request.header("Origin").filter(|origin| !origin.is_empty())
            && !allowed.iter().any(|host| origin == format!("http://{host}"))
        {
            return Response::text(403, "Forbidden origin");
        }
        let Ok(parsed) = url::split(&request.target) else {
            return Response::text(400, "Bad request");
        };
        if !parsed.scheme.is_empty() || !parsed.netloc.is_empty() {
            return Response::text(400, "Bad request");
        }
        match parsed.path {
            "/" | "/index.html" => match std::fs::read(self.root.join("index.html")) {
                Ok(body) => Response {
                    status: 200,
                    content_type: "text/html; charset=utf-8",
                    body,
                },
                Err(_) => Response::text(500, "Widget file unavailable"),
            },
            "/metadata" => Response {
                status: 200,
                content_type: "application/json; charset=utf-8",
                body: serde_json::to_vec(&self.metadata.get()).expect("metadata serializes"),
            },
            "/cover" => {
                let query = url::parse_query(parsed.query);
                let token = match query.as_slice() {
                    [(name, token)] if name == "id" => Some(token),
                    _ => None,
                };
                match token.and_then(|token| self.covers.get(token)) {
                    Some((data, content_type)) => Response {
                        status: 200,
                        content_type,
                        body: data.to_vec(),
                    },
                    None => Response::text(404, "404"),
                }
            }
            _ => Response::text(404, "404"),
        }
    }

    fn connection(&self, mut stream: TcpStream, port: u16) {
        let _ = stream.set_read_timeout(Some(SOCKET_TIMEOUT));
        let _ = stream.set_write_timeout(Some(SOCKET_TIMEOUT));
        let Ok(reader) = stream.try_clone() else { return };
        let response = match parse(&mut BufReader::new(reader)) {
            Ok(Some(request)) => self.respond(&request, port),
            Ok(None) => return,
            Err(response) => response,
        };
        write_response(&mut stream, &response);
    }
}

/// Serve until the listener fails; one thread per connection.
pub fn serve<S: Source + 'static>(listener: TcpListener, app: Arc<App<S>>) {
    let port = listener.local_addr().map(|address| address.port()).unwrap_or_default();
    let active = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if active.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            active.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let (app, counter) = (Arc::clone(&app), Arc::clone(&active));
        let spawned = std::thread::Builder::new().name("http".into()).spawn(move || {
            app.connection(stream, port);
            counter.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metadata::Metadata;
    use std::fs;
    use std::io::Read;
    use std::sync::Mutex;

    struct Fixed(Mutex<Metadata>);

    impl Source for Fixed {
        fn read(&self) -> Metadata {
            self.0.lock().unwrap().clone()
        }
    }

    struct Server {
        port: u16,
        covers: Arc<Covers>,
        root: PathBuf,
    }

    fn server() -> Server {
        let root = std::env::temp_dir().join(format!(
            "amuse-http-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("index.html"), "<title>Now Playing</title>").unwrap();
        fs::write(root.join("server.py"), "secret").unwrap();
        let covers = Arc::new(Covers::default());
        let mut metadata = Metadata::stopped();
        metadata.title = "🎵".into();
        let app = Arc::new(App {
            root: root.clone(),
            metadata: Cached::new(Fixed(Mutex::new(metadata))),
            covers: Arc::clone(&covers),
        });
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || serve(listener, app));
        Server { port, covers, root }
    }

    /// (status, headers, body) for a raw request.
    fn raw(port: u16, request: &[u8]) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.write_all(request).unwrap();
        let mut response = Vec::new();
        stream.read_to_end(&mut response).unwrap();
        let split = response
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .expect("complete response");
        let head = String::from_utf8_lossy(&response[..split]).into_owned();
        let mut lines = head.split("\r\n");
        let status = lines.next().unwrap().split(' ').nth(1).unwrap().parse().unwrap();
        let headers = lines
            .filter_map(|l| l.split_once(": "))
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect();
        (status, headers, response[split + 4..].to_vec())
    }

    fn get(port: u16, path: &str, headers: &[(&str, &str)]) -> (u16, Vec<(String, String)>, Vec<u8>) {
        let mut request = format!("GET {path} HTTP/1.1\r\n");
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
            request += &format!("Host: 127.0.0.1:{port}\r\n");
        }
        for (key, value) in headers {
            request += &format!("{key}: {value}\r\n");
        }
        raw(port, format!("{request}\r\n").as_bytes())
    }

    fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    #[test]
    fn ui_and_metadata() {
        let server = server();
        let (status, headers, body) = get(server.port, "/", &[]);
        assert_eq!(status, 200);
        assert!(String::from_utf8_lossy(&body).contains("Now Playing"));
        assert_eq!(
            header(&headers, "Content-Length").unwrap().parse::<usize>().unwrap(),
            body.len()
        );
        assert_eq!(header(&headers, "X-Content-Type-Options"), Some("nosniff"));
        assert_eq!(header(&headers, "Cache-Control"), Some("no-store"));
        assert_eq!(header(&headers, "Cross-Origin-Resource-Policy"), Some("same-origin"));
        assert_eq!(header(&headers, "Referrer-Policy"), Some("no-referrer"));
        assert_eq!(header(&headers, "Content-Type"), Some("text/html; charset=utf-8"));
        assert!(header(&headers, "Access-Control-Allow-Origin").is_none());
        assert_eq!(get(server.port, "/index.html?obs=1", &[]).0, 200);
        let (status, headers, body) = get(
            server.port,
            "/metadata",
            &[("Host", &format!("localhost:{}", server.port))],
        );
        assert_eq!(status, 200);
        assert_eq!(
            header(&headers, "Content-Type"),
            Some("application/json; charset=utf-8")
        );
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["title"], "🎵");
        assert!(json["position"].is_null());
        // A new theme is served without a restart.
        fs::write(server.root.join("index.html"), "<title>Now Playing v2</title>").unwrap();
        assert!(String::from_utf8_lossy(&get(server.port, "/", &[]).2).contains("v2"));
    }

    #[test]
    fn source_and_traversal_are_unavailable() {
        let server = server();
        for path in [
            "/server.py",
            "/.git/config",
            "/../README.md",
            "/%2e%2e/README.md",
            "/systemd/amuse-widget.service",
            "/cover?path=/etc/passwd",
            "//etc/passwd",
            "/index.html/",
            "*",
        ] {
            assert_eq!(get(server.port, path, &[]).0, 404, "{path}");
        }
        assert_eq!(get(server.port, "http://127.0.0.1/metadata", &[]).0, 400);
    }

    #[test]
    fn host_and_cross_site_requests_are_blocked() {
        let server = server();
        for headers in [
            &[("Host", "attacker.test")][..],
            &[("Host", "127.0.0.1")],
            &[("Host", "127.0.0.1:1")],
            &[("Origin", "https://attacker.test")],
            &[("Origin", "http://127.0.0.1")],
            &[("Sec-Fetch-Site", "cross-site")],
        ] {
            assert_eq!(get(server.port, "/metadata", headers).0, 403, "{headers:?}");
        }
        assert_eq!(raw(server.port, b"GET /metadata HTTP/1.1\r\n\r\n").0, 403, "no Host");
        let origin = format!("http://127.0.0.1:{}", server.port);
        assert_eq!(get(server.port, "/", &[("Origin", &origin)]).0, 200);
        assert_eq!(
            get(server.port, "/", &[("Host", &format!("LOCALHOST:{}", server.port))]).0,
            200
        );
        assert_eq!(get(server.port, "/", &[("Sec-Fetch-Site", "same-origin")]).0, 200);
    }

    #[test]
    fn only_registered_covers_are_served() {
        let server = server();
        let dir = server.root.join("covers");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("art.png");
        let data = b"\x89PNG\r\n\x1a\ncover bytes";
        fs::write(&path, data).unwrap();
        let url = server.covers.url(&format!("file://{}", path.display()));
        fs::remove_file(&path).unwrap();
        let (status, headers, body) = get(server.port, &url, &[]);
        assert_eq!((status, body.as_slice()), (200, &data[..]));
        assert_eq!(header(&headers, "Content-Type"), Some("image/png"));
        let token = url.strip_prefix("/cover?id=").unwrap();
        for bad in [
            format!("{url}&path=/etc/passwd"),
            format!("{url}&id={token}"),
            "/cover?id=unknown".to_owned(),
            "/cover?id=".to_owned(),
            "/cover".to_owned(),
        ] {
            assert_eq!(get(server.port, &bad, &[]).0, 404, "{bad}");
        }
        assert_eq!(
            get(server.port, &format!("/cover?i%64={token}"), &[]).0,
            200,
            "names are unquoted like parse_qs"
        );
    }

    #[test]
    fn malformed_and_unsupported_requests() {
        let server = server();
        let host = format!("Host: 127.0.0.1:{}\r\n", server.port);
        assert_eq!(
            raw(server.port, format!("POST /metadata HTTP/1.1\r\n{host}\r\n").as_bytes()).0,
            501
        );
        assert_eq!(
            raw(server.port, format!("HEAD / HTTP/1.1\r\n{host}\r\n").as_bytes()).0,
            501
        );
        assert_eq!(raw(server.port, b"GET / HTTP/2.0\r\n\r\n").0, 505);
        assert_eq!(raw(server.port, b"GET / FTP/1.0\r\n\r\n").0, 400);
        assert_eq!(raw(server.port, b"GET / HTTP/1.1 extra\r\n\r\n").0, 400);
        assert_eq!(raw(server.port, b"POST /\r\n\r\n").0, 400);
        let long = format!("GET /{} HTTP/1.1\r\n\r\n", "a".repeat(70_000));
        assert_eq!(raw(server.port, long.as_bytes()).0, 414);
        let many: String = (0..101).map(|i| format!("X-{i}: y\r\n")).collect();
        assert_eq!(
            raw(server.port, format!("GET / HTTP/1.1\r\n{host}{many}\r\n").as_bytes()).0,
            431
        );
        // A client that sends nothing is closed after the socket timeout without a response.
        let mut idle = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
        idle.shutdown(std::net::Shutdown::Write).unwrap();
        let mut nothing = Vec::new();
        idle.read_to_end(&mut nothing).unwrap();
        assert!(nothing.is_empty());
    }

    #[test]
    fn missing_widget_file_is_a_server_error() {
        let server = server();
        fs::remove_file(server.root.join("index.html")).unwrap();
        assert_eq!(get(server.port, "/", &[]).0, 500);
    }

    #[test]
    fn dates_are_imf_fixdate() {
        assert_eq!(http_date(UNIX_EPOCH), "Thu, 01 Jan 1970 00:00:00 GMT");
        let time = UNIX_EPOCH + Duration::from_secs(1_796_860_800);
        assert_eq!(http_date(time), "Thu, 10 Dec 2026 00:00:00 GMT");
        assert_eq!(
            http_date(UNIX_EPOCH + Duration::from_secs(951_782_400)),
            "Tue, 29 Feb 2000 00:00:00 GMT"
        );
    }
}
