//! MPRIS players on the session bus, kept current from D-Bus signals.
//!
//! Player names, playback status and track metadata change only through
//! `NameOwnerChanged` and `PropertiesChanged`; nothing is polled. MPRIS does
//! not signal `Position` while playing, so it is read when a snapshot needs it.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use futures_core::Stream;
use zbus::fdo::{DBusProxy, PropertiesProxy};
use zbus::message::Type;
use zbus::names::InterfaceName;
use zbus::{Connection, MatchRule, Message, MessageStream};
use zbus::{OwnedVariant, Variant};

const PREFIX: &str = "org.mpris.MediaPlayer2.";
const PATH: &str = "/org/mpris/MediaPlayer2";
const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
/// The same limit playerctl queries had.
pub const TIMEOUT: Duration = Duration::from_millis(750);
/// Preferred among players in the same state, like the Python server.
const PREFERRED: [&str; 4] = ["chromium.instance", "spotify", "vlc", "youtube"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art_url: String,
    /// `mpris:length` in microseconds, as reported.
    pub length: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Player {
    /// The bus name after `org.mpris.MediaPlayer2.`, as playerctl's `playerInstance`.
    pub instance: String,
    pub owner: String,
    pub status: String,
    pub track: Track,
}

#[derive(Default)]
pub struct Players {
    pub players: BTreeMap<String, Player>,
    connection: Option<Connection>,
}

pub type Shared = Arc<Mutex<Players>>;

/// playerctl's `--player` matching: the whole instance, or a prefix of it
/// ending at a dot (`io` and `io.github` both match `io.github.App.instance-1`).
fn matches(instance: &str, name: &str) -> bool {
    name == "%any" || instance == name || instance.strip_prefix(name).is_some_and(|rest| rest.starts_with('.'))
}

/// The player a snapshot reads. `preferred` is the `PLAYER` setting.
pub fn choose<'a>(players: impl IntoIterator<Item = &'a Player>, preferred: &str) -> Option<&'a Player> {
    let players: Vec<&Player> = players.into_iter().collect();
    let rank = |player: &&Player| {
        let state = match player.status.as_str() {
            "Playing" => 0,
            "Paused" => 1,
            _ => 2,
        };
        let priority = PREFERRED
            .iter()
            .position(|prefix| player.instance.starts_with(prefix))
            .unwrap_or(PREFERRED.len());
        (state, priority, player.instance.clone())
    };
    let preferred = preferred.trim();
    if preferred.is_empty() {
        return players.into_iter().min_by_key(rank);
    }
    // Like `playerctl --player=LIST`: the first listed name with a running player.
    preferred
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .find_map(|name| {
            players
                .iter()
                .copied()
                .filter(|player| matches(&player.instance, name))
                .min_by_key(rank)
        })
}

/// playerctl's text for a metadata value: arrays are joined with ", ".
fn text(value: &Variant<'_>) -> String {
    match value {
        Variant::Str(s) => s.as_str().to_owned(),
        Variant::ObjectPath(p) => p.as_str().to_owned(),
        Variant::Variant(inner) => text(inner),
        Variant::Array(items) => items.iter().map(text).collect::<Vec<_>>().join(", "),
        Variant::Bool(b) => b.to_string(),
        Variant::U8(n) => n.to_string(),
        Variant::I16(n) => n.to_string(),
        Variant::U16(n) => n.to_string(),
        Variant::I32(n) => n.to_string(),
        Variant::U32(n) => n.to_string(),
        Variant::I64(n) => n.to_string(),
        Variant::U64(n) => n.to_string(),
        Variant::F64(n) => format!("{n:.6}"),
        _ => String::new(),
    }
}

fn number(value: &Variant<'_>) -> Option<f64> {
    match value {
        Variant::Variant(inner) => number(inner),
        Variant::U8(n) => Some(f64::from(*n)),
        Variant::I16(n) => Some(f64::from(*n)),
        Variant::U16(n) => Some(f64::from(*n)),
        Variant::I32(n) => Some(f64::from(*n)),
        Variant::U32(n) => Some(f64::from(*n)),
        Variant::I64(n) => Some(*n as f64),
        Variant::U64(n) => Some(*n as f64),
        Variant::F64(n) => Some(*n),
        Variant::Str(s) => s.as_str().trim().parse().ok(),
        _ => None,
    }
}

/// The track from an MPRIS `Metadata` dictionary (a{sv}).
pub fn track(metadata: &Variant<'_>) -> Track {
    let mut track = Track::default();
    let Variant::Dict(dict) = (match metadata {
        Variant::Variant(inner) => inner.as_ref(),
        other => other,
    }) else {
        return track;
    };
    for (key, value) in dict.iter() {
        let Variant::Str(key) = key else { continue };
        match key.as_str() {
            "xesam:title" => track.title = text(value).trim().to_owned(),
            "xesam:artist" => track.artist = text(value).trim().to_owned(),
            "xesam:album" => track.album = text(value).trim().to_owned(),
            "mpris:artUrl" => track.art_url = text(value).trim().to_owned(),
            "mpris:length" => track.length = number(value),
            _ => {}
        }
    }
    track
}

fn status(value: &Variant<'_>) -> String {
    text(value).trim().to_owned()
}

/// Seconds from a microsecond count, or `None` when unknown or invalid.
pub fn seconds(microseconds: Option<f64>) -> Option<f64> {
    microseconds
        .map(|value| value / 1_000_000.0)
        .filter(|value| value.is_finite() && *value >= 0.0)
}

/// Current position in seconds, read on demand (MPRIS does not signal it).
pub fn position(shared: &Shared, instance: &str) -> Option<f64> {
    let connection = shared.lock().unwrap().connection.clone()?;
    let destination = format!("{PREFIX}{instance}");
    let value = zbus::block_on(async {
        let proxy = PropertiesProxy::builder(&connection)
            .destination(destination.as_str())
            .path(PATH)
            .build()
            .await?;
        proxy
            .get(InterfaceName::from_static_str_unchecked(PLAYER), "Position")
            .await
    })
    .ok()?;
    seconds(number(&value))
}

/// Follow MPRIS players for the life of the process, reconnecting to the
/// session bus if it goes away.
pub fn follow(shared: Shared) {
    follow_at(shared, None);
}

/// `address`: a bus other than the session bus (tests).
fn follow_at(shared: Shared, address: Option<String>) {
    loop {
        if let Err(error) = zbus::block_on(session(&shared, address.as_deref())) {
            eprintln!("MPRIS: {error}; retrying");
        }
        {
            let mut state = shared.lock().unwrap();
            state.players.clear();
            state.connection = None;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

async fn next(stream: &mut MessageStream) -> Option<zbus::Result<Message>> {
    std::future::poll_fn(|cx| match std::pin::Pin::new(&mut *stream).poll_next(cx) {
        Poll::Ready(item) => Poll::Ready(item),
        Poll::Pending => Poll::Pending,
    })
    .await
}

async fn session(shared: &Shared, address: Option<&str>) -> zbus::Result<()> {
    let builder = match address {
        Some(address) => zbus::connection::Builder::address(address),
        None => zbus::connection::Builder::session(),
    };
    let connection = builder.method_timeout(TIMEOUT).build().await?;
    // Subscribe before listing, so no change between the two is missed.
    let mut stream = MessageStream::from(&connection);
    let bus = DBusProxy::new(&connection).await?;
    bus.add_match_rule(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .sender("org.freedesktop.DBus")
            .interface("org.freedesktop.DBus")
            .member("NameOwnerChanged")
            .build()?,
    )
    .await?;
    bus.add_match_rule(
        MatchRule::builder()
            .msg_type(Type::Signal)
            .interface("org.freedesktop.DBus.Properties")
            .member("PropertiesChanged")
            .path(PATH)
            .add_arg(PLAYER)
            .build()?,
    )
    .await?;
    for name in bus.list_names().await? {
        if let Some(instance) = name.as_str().strip_prefix(PREFIX)
            && let Ok(owner) = bus.get_name_owner(name.as_ref()).await
        {
            add(&connection, shared, instance, owner.as_str()).await;
        }
    }
    shared.lock().unwrap().connection = Some(connection.clone());
    while let Some(message) = next(&mut stream).await {
        let message = message?;
        if message.message_type() == Type::Signal {
            handle(&connection, shared, &message).await;
        }
    }
    Err(zbus::Error::Failure("session bus connection closed".into()))
}

async fn properties(connection: &Connection, instance: &str) -> zbus::Result<HashMap<String, OwnedVariant>> {
    let destination = format!("{PREFIX}{instance}");
    let proxy = PropertiesProxy::builder(connection)
        .destination(destination.as_str())
        .path(PATH)
        .build()
        .await?;
    Ok(proxy.get_all(InterfaceName::from_static_str_unchecked(PLAYER)).await?)
}

async fn add(connection: &Connection, shared: &Shared, instance: &str, owner: &str) {
    let mut player = Player {
        instance: instance.to_owned(),
        owner: owner.to_owned(),
        status: String::new(),
        track: Track::default(),
    };
    if let Ok(values) = properties(connection, instance).await {
        if let Some(value) = values.get("PlaybackStatus") {
            player.status = status(value);
        }
        if let Some(value) = values.get("Metadata") {
            player.track = track(value);
        }
    }
    shared.lock().unwrap().players.insert(instance.to_owned(), player);
}

async fn handle(connection: &Connection, shared: &Shared, message: &Message) {
    let header = message.header();
    let member = header.member().map(|m| m.as_str().to_owned()).unwrap_or_default();
    if member == "NameOwnerChanged" {
        let Ok((name, _old, new)) = message.body().deserialize::<(String, String, String)>() else {
            return;
        };
        let Some(instance) = name.strip_prefix(PREFIX) else {
            return;
        };
        if new.is_empty() {
            shared.lock().unwrap().players.remove(instance);
        } else {
            add(connection, shared, instance, &new).await;
        }
    } else if member == "PropertiesChanged" {
        let Some(sender) = header.sender().map(|s| s.as_str().to_owned()) else {
            return;
        };
        let Ok((interface, changed, invalidated)) = message
            .body()
            .deserialize::<(String, HashMap<String, OwnedVariant>, Vec<String>)>()
        else {
            return;
        };
        if interface != PLAYER {
            return;
        }
        let instances: Vec<String> = {
            let mut state = shared.lock().unwrap();
            let mut touched = Vec::new();
            for player in state.players.values_mut().filter(|player| player.owner == sender) {
                if let Some(value) = changed.get("PlaybackStatus") {
                    player.status = status(value);
                }
                if let Some(value) = changed.get("Metadata") {
                    player.track = track(value);
                }
                touched.push(player.instance.clone());
            }
            touched
        };
        if invalidated
            .iter()
            .any(|name| name == "PlaybackStatus" || name == "Metadata")
        {
            for instance in instances {
                add(connection, shared, &instance, &sender).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(instance: &str, status: &str) -> Player {
        Player {
            instance: instance.into(),
            owner: String::new(),
            status: status.into(),
            track: Track::default(),
        }
    }

    fn chosen(players: &[Player], preferred: &str) -> Option<String> {
        choose(players, preferred).map(|player| player.instance.clone())
    }

    #[test]
    fn active_player_wins_and_unknown_players_work() {
        let players = [player("chromium.instance1", "Paused"), player("mpv", "Playing")];
        assert_eq!(chosen(&players, "").as_deref(), Some("mpv"));
    }

    #[test]
    fn known_players_break_ties_then_names() {
        let players = [
            player("mpv", "Paused"),
            player("youtube-music", "Paused"),
            player("vlc", "Paused"),
            player("spotify", "Paused"),
            player("chromium.instance9", "Stopped"),
        ];
        assert_eq!(chosen(&players, "").as_deref(), Some("spotify"));
        let tied = [player("zeta", "Playing"), player("alpha", "Playing")];
        assert_eq!(chosen(&tied, "").as_deref(), Some("alpha"));
        let unknown_status = [player("a", ""), player("b", "Paused")];
        assert_eq!(chosen(&unknown_status, "").as_deref(), Some("b"));
        assert_eq!(chosen(&[], ""), None);
    }

    #[test]
    fn preferred_player_follows_playerctl_names() {
        let players = [
            player("chromium.instance42", "Playing"),
            player("spotify", "Paused"),
            player("vlc", "Stopped"),
        ];
        assert_eq!(chosen(&players, "spotify").as_deref(), Some("spotify"));
        assert_eq!(chosen(&players, "chromium").as_deref(), Some("chromium.instance42"));
        assert_eq!(
            chosen(&players, "chromium.instance42").as_deref(),
            Some("chromium.instance42")
        );
        assert_eq!(chosen(&players, "rhythmbox,vlc,spotify").as_deref(), Some("vlc"));
        assert_eq!(chosen(&players, "%any").as_deref(), Some("chromium.instance42"));
        assert_eq!(
            chosen(&players, "rhythmbox"),
            None,
            "a missing preferred player is not replaced"
        );
        assert_eq!(chosen(&players, "spot"), None, "names are not prefixes");
        // Checked against playerctl 2.4 with Celluloid.
        let celluloid = [player("io.github.celluloid_player.Celluloid.instance-1", "Playing")];
        for name in [
            "io",
            "io.github",
            "io.github.celluloid_player.Celluloid",
            "io.github.celluloid_player.Celluloid.instance-1",
            "%any",
            "vlc,io",
        ] {
            assert!(chosen(&celluloid, name).is_some(), "{name}");
        }
        for name in [
            "io.github.celluloid_player.Celluloid.instance",
            "celluloid",
            "IO",
            "io.git",
        ] {
            assert!(chosen(&celluloid, name).is_none(), "{name}");
        }
    }

    #[test]
    fn metadata_dictionary_becomes_a_track() {
        let metadata: HashMap<&str, Variant<'_>> = HashMap::from([
            ("xesam:title", Variant::from("  Zażółć 🎵 ")),
            ("xesam:artist", Variant::from(vec!["Artist", "Guest"])),
            ("xesam:album", Variant::from("Album")),
            ("mpris:artUrl", Variant::from("file:///tmp/cover.png")),
            ("mpris:length", Variant::from(240_000_000i64)),
            ("xesam:url", Variant::from("ignored")),
        ]);
        let track = track(&Variant::from(metadata));
        assert_eq!(
            track,
            Track {
                title: "Zażółć 🎵".into(),
                artist: "Artist, Guest".into(),
                album: "Album".into(),
                art_url: "file:///tmp/cover.png".into(),
                length: Some(240_000_000.0),
            }
        );
        assert_eq!(seconds(track.length), Some(240.0));
        let unsigned: HashMap<&str, Variant<'_>> = HashMap::from([("mpris:length", Variant::from(1_500_000u64))]);
        assert_eq!(seconds(super::track(&Variant::from(unsigned)).length), Some(1.5));
        assert_eq!(super::track(&Variant::from("not a dict")), Track::default());
    }

    #[test]
    fn unknown_and_invalid_times_are_null() {
        for value in [None, Some(f64::NAN), Some(f64::INFINITY), Some(-1.0)] {
            assert_eq!(seconds(value), None);
        }
        assert_eq!(seconds(Some(0.0)), Some(0.0));
        assert_eq!(seconds(Some(61_250_000.0)), Some(61.25));
        assert_eq!(number(&Variant::from("240000000")), Some(240_000_000.0));
        assert_eq!(number(&Variant::from("not a time")), None);
    }
}

/// Real D-Bus traffic: a private bus, a fake MPRIS player, the follower thread.
#[cfg(test)]
mod bus {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::time::Instant;

    struct Bus(Child, String);

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn private_bus() -> Bus {
        let dir = std::env::temp_dir().join(format!("amuse-bus-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .arg(format!("--address=unix:path={}", dir.join("bus").display()))
            .stdout(Stdio::piped())
            .spawn()
            .expect("dbus-daemon is installed");
        let mut address = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut address)
            .unwrap();
        Bus(child, address.trim().to_owned())
    }

    struct Fake {
        status: String,
        title: String,
        artist: Vec<String>,
        length: i64,
        position: i64,
    }

    #[zbus::interface(name = "org.mpris.MediaPlayer2.Player")]
    impl Fake {
        #[zbus(property)]
        async fn playback_status(&self) -> String {
            self.status.clone()
        }

        #[zbus(property)]
        async fn metadata(&self) -> HashMap<String, Variant<'static>> {
            HashMap::from([
                ("xesam:title".to_owned(), Variant::from(self.title.clone())),
                ("xesam:artist".to_owned(), Variant::from(self.artist.clone())),
                ("mpris:length".to_owned(), Variant::from(self.length)),
            ])
        }

        #[zbus(property)]
        async fn position(&self) -> i64 {
            self.position
        }
    }

    fn player(address: &str, name: &str, status: &str, title: &str) -> Connection {
        let fake = Fake {
            status: status.into(),
            title: title.into(),
            artist: vec!["Artist".into(), "Guest".into()],
            length: 240_000_000,
            position: 61_250_000,
        };
        zbus::block_on(async {
            zbus::connection::Builder::address(address)
                .name(format!("{PREFIX}{name}"))
                .serve_at(PATH, fake)
                .build()
                .await
        })
        .unwrap()
    }

    fn wait_for(shared: &Shared, what: &str, check: impl Fn(&Players) -> bool) {
        let start = Instant::now();
        while !check(&shared.lock().unwrap()) {
            assert!(start.elapsed() < Duration::from_secs(5), "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn players_follow_signals_and_position_is_read_on_demand() {
        let bus = private_bus();
        let first = player(&bus.1, "fake.instance1", "Paused", "First");
        let shared = Shared::default();
        let follower = Arc::clone(&shared);
        let address = bus.1.clone();
        std::thread::spawn(move || follow_at(follower, Some(address)));
        wait_for(&shared, "the existing player", |state| {
            state.connection.is_some() && state.players.len() == 1
        });
        {
            let state = shared.lock().unwrap();
            let player = &state.players["fake.instance1"];
            assert_eq!(
                (player.status.as_str(), player.track.title.as_str()),
                ("Paused", "First")
            );
            assert_eq!(player.track.artist, "Artist, Guest");
            assert_eq!(seconds(player.track.length), Some(240.0));
        }
        assert_eq!(position(&shared, "fake.instance1"), Some(61.25));

        // A new player that is playing wins; a changed title arrives as a signal.
        let second = player(&bus.1, "second", "Playing", "Second");
        wait_for(&shared, "the new player", |state| state.players.len() == 2);
        assert_eq!(
            choose(shared.lock().unwrap().players.values(), "").unwrap().instance,
            "second"
        );
        zbus::block_on(async {
            let iface = first.object_server().interface::<_, Fake>(PATH).await?;
            {
                let mut fake = iface.get_mut().await;
                fake.status = "Playing".into();
                fake.title = "First, track 2".into();
            }
            let fake = iface.get().await;
            fake.playback_status_changed(iface.signal_emitter()).await?;
            fake.metadata_changed(iface.signal_emitter()).await
        })
        .unwrap();
        wait_for(&shared, "the changed track", |state| {
            state.players["fake.instance1"].track.title == "First, track 2"
        });
        assert_eq!(shared.lock().unwrap().players["fake.instance1"].status, "Playing");
        assert_eq!(
            choose(shared.lock().unwrap().players.values(), "").unwrap().instance,
            "fake.instance1"
        );
        assert_eq!(
            choose(shared.lock().unwrap().players.values(), "second")
                .unwrap()
                .instance,
            "second"
        );

        // A player that quits disappears.
        drop(second);
        wait_for(&shared, "the closed player", |state| state.players.len() == 1);
        drop(first);
        wait_for(&shared, "no players", |state| state.players.is_empty());
        assert_eq!(position(&shared, "fake.instance1"), None);
    }
}
