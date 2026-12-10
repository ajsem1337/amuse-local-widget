//! The `/metadata` snapshot, shared by concurrent requests for 0.75 seconds.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::cover::Covers;
use crate::mpris::{self, Shared};

pub const CACHE: Duration = Duration::from_millis(750);

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Metadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    #[serde(rename = "artUrl")]
    pub art_url: String,
    pub status: String,
    pub position: Option<f64>,
    pub duration: Option<f64>,
}

impl Metadata {
    pub fn stopped() -> Self {
        Self {
            title: String::new(),
            artist: String::new(),
            album: String::new(),
            art_url: String::new(),
            status: "Stopped".into(),
            position: None,
            duration: None,
        }
    }
}

/// Where snapshots come from; tests substitute their own.
pub trait Source: Send + Sync {
    fn read(&self) -> Metadata;
}

pub struct Mpris {
    pub players: Shared,
    pub covers: Arc<Covers>,
    /// `PLAYER`: names as for `playerctl --player`.
    pub preferred: String,
}

impl Source for Mpris {
    fn read(&self) -> Metadata {
        let player = {
            let state = self.players.lock().unwrap();
            mpris::choose(state.players.values(), &self.preferred).cloned()
        };
        let Some(player) = player else {
            return Metadata::stopped();
        };
        let status = if player.status.is_empty() {
            "Stopped".to_owned()
        } else {
            player.status
        };
        Metadata {
            title: player.track.title,
            artist: player.track.artist,
            album: player.track.album,
            art_url: self.covers.url(&player.track.art_url),
            status,
            position: mpris::position(&self.players, &player.instance),
            duration: mpris::seconds(player.track.length),
        }
    }
}

pub struct Cached<S> {
    source: S,
    last: Mutex<Option<(Instant, Metadata)>>,
}

impl<S: Source> Cached<S> {
    pub fn new(source: S) -> Self {
        Self {
            source,
            last: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub fn source(&self) -> &S {
        &self.source
    }

    /// The current snapshot; requests arriving while one is read share it.
    pub fn get(&self) -> Metadata {
        let mut last = self.last.lock().unwrap();
        if let Some((taken, metadata)) = last.as_ref()
            && taken.elapsed() < CACHE
        {
            return metadata.clone();
        }
        let metadata = self.source.read();
        *last = Some((Instant::now(), metadata.clone()));
        metadata
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Counting(AtomicUsize);

    impl Source for Counting {
        fn read(&self) -> Metadata {
            self.0.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(50));
            Metadata::stopped()
        }
    }

    #[test]
    fn concurrent_requests_share_a_snapshot() {
        let cached = Arc::new(Cached::new(Counting(AtomicUsize::new(0))));
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let cached = Arc::clone(&cached);
                std::thread::spawn(move || cached.get())
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap().status, "Stopped");
        }
        assert_eq!(cached.source().0.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn json_keeps_the_api_fields_and_nulls() {
        let mut metadata = Metadata::stopped();
        metadata.title = "🎵".into();
        metadata.duration = Some(240.0);
        assert_eq!(
            serde_json::to_string(&metadata).unwrap(),
            r#"{"title":"🎵","artist":"","album":"","artUrl":"","status":"Stopped","position":null,"duration":240.0}"#
        );
    }

    #[test]
    fn no_player_means_stopped() {
        let source = Mpris {
            players: Shared::default(),
            covers: Arc::default(),
            preferred: String::new(),
        };
        assert_eq!(source.read(), Metadata::stopped());
    }
}
