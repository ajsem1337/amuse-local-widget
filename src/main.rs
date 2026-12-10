//! Local Now Playing widget for OBS: serves index.html and the current MPRIS
//! track on http://127.0.0.1:8765.

mod cover;
mod http;
mod metadata;
mod mpris;
mod sha256;
mod url;

use std::net::TcpListener;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use cover::Covers;
use metadata::{Cached, Mpris};

const HOST: &str = "127.0.0.1";
const PORT: u16 = 8765;

/// The checkout holding index.html: the binary lives in bin/<arch>/ (or target/<profile>/).
fn root() -> PathBuf {
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .unwrap_or_default();
    exe.ancestors()
        .skip(1)
        .take(3)
        .find(|dir| dir.join("index.html").is_file())
        .map(PathBuf::from)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default()
}

fn main() -> ExitCode {
    let listener = match TcpListener::bind((HOST, PORT)) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("Cannot listen on {HOST}:{PORT}: {error}. Stop the other widget process first.");
            return ExitCode::FAILURE;
        }
    };
    let players = mpris::Shared::default();
    let follower = Arc::clone(&players);
    if let Err(error) = std::thread::Builder::new()
        .name("mpris".into())
        .spawn(move || mpris::follow(follower))
    {
        eprintln!("Cannot start the MPRIS thread: {error}");
        return ExitCode::FAILURE;
    }
    let covers = Arc::new(Covers::default());
    let source = Mpris {
        players,
        covers: Arc::clone(&covers),
        preferred: std::env::var("PLAYER").unwrap_or_default(),
    };
    let app = Arc::new(http::App {
        root: root(),
        metadata: Cached::new(source),
        covers,
    });
    println!("Now Playing widget: http://{HOST}:{PORT}");
    println!("OBS Browser Source -> URL above");
    http::serve(listener, app);
    ExitCode::FAILURE
}
