//! The library as a batch of decisions reads it (a search, an RSS sync, a
//! pushed release): read from the database once per batch, in a few
//! short calls, and decided on outside the database thread.
//!
//! `StoreMusicLookup` reads on the database thread, as the specifications
//! ask: the albums of an artist for each release, the files, the missing
//! tracks and the history of an album for each specification that looks
//! at them. A search of a few hundred releases then asked thousands of
//! queries and held the thread, and every other request, for the whole of
//! it (issue #140). Here each artist's albums, with their files, missing
//! tracks and history, and its blocklist and pending releases, are read
//! once, at the first release that maps to the artist, in one call; the
//! mapping and the specifications run between the calls, while the
//! thread serves other requests. The database is read as the original
//! reads it within one search: what another request writes meanwhile may
//! or may not be seen, as with Lidarr's own connection pool.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use crate::sql::Connection;
use chrono::{DateTime, Utc};

use crate::db::Db;
use crate::music::decision::{
    albums_missing_tracks, library_albums, parse_date, parse_protocol, quality_of, BlocklistFacts, FileFacts,
    HistoryFacts, LibraryAlbum, MusicCatalog, MusicLookup, MusicSearch,
};
use crate::music::store::{self, Artist};

/// What the specifications read of an album.
#[derive(Debug, Clone, Default)]
struct AlbumFacts {
    files: Vec<FileFacts>,
    missing: bool,
    history: Vec<HistoryFacts>,
}

/// What they read of an artist.
#[derive(Debug, Clone, Default)]
struct ArtistFacts {
    blocklist: Vec<BlocklistFacts>,
    /// The pending releases: their albums and their publish date.
    pending: Vec<(Vec<i64>, DateTime<Utc>)>,
}

/// An artist's albums with what is read of them, as one call reads it.
struct ArtistLoad {
    albums: Arc<[LibraryAlbum]>,
    album_facts: HashMap<i64, AlbumFacts>,
    facts: ArtistFacts,
}

/// The lookup of a batch. It reads through `Db::call_blocking`, so it is
/// used off the database thread (in `spawn_blocking`, or a thread of a
/// test), never inside a `Db::call`: there it would wait for itself.
pub struct BatchLookup {
    db: Db,
    artists: Arc<[Artist]>,
    aliases: HashMap<i64, Vec<String>>,
    /// By the artist's metadata id, as `albums_of` reads them.
    albums: RefCell<HashMap<i64, Arc<[LibraryAlbum]>>>,
    album_facts: RefCell<HashMap<i64, AlbumFacts>>,
    artist_facts: RefCell<HashMap<i64, ArtistFacts>>,
}

impl BatchLookup {
    /// The catalogue and the lookup of a batch, in one call: the artists,
    /// their aliases and, for a search, the searched artist's albums and
    /// what is read of them, which most of its releases ask for.
    pub fn load(
        db: &Db,
        now: DateTime<Utc>,
        search: Option<&MusicSearch>,
    ) -> anyhow::Result<(MusicCatalog, BatchLookup)> {
        let searched = search.map(|s| Artist::clone(&s.artist));
        let (catalog, artists, aliases, first) = db.call_blocking(move |conn| {
            let catalog = MusicCatalog::load(conn, now)?;
            let artists: Arc<[Artist]> = store::list_artists(conn)?.into();
            // As `StoreMusicLookup`: without the aliases, by the names alone.
            let aliases = all_aliases(conn).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "unable to read the artists' aliases");
                HashMap::new()
            });
            let first = searched
                .map(|a| load_artist(conn, &a).map(|l| (a, l)))
                .transpose()?;
            Ok((catalog, artists, aliases, first))
        })?;
        let lookup = BatchLookup {
            db: db.clone(),
            artists,
            aliases,
            albums: RefCell::default(),
            album_facts: RefCell::default(),
            artist_facts: RefCell::default(),
        };
        if let Some((artist, load)) = first {
            lookup.keep(&artist, load);
        }
        Ok((catalog, lookup))
    }

    fn keep(&self, artist: &Artist, load: ArtistLoad) {
        self.albums.borrow_mut().insert(artist.metadata.id, load.albums);
        self.album_facts.borrow_mut().extend(load.album_facts);
        self.artist_facts.borrow_mut().insert(artist.id, load.facts);
    }

    /// `read` of what is known of an album: from the artist's albums, or
    /// read now for one they did not bring (one of a search's albums,
    /// credited to another artist). Only what `read` takes is copied: the
    /// specifications ask for an album's files or history several times
    /// per release.
    fn album<T>(&self, album_id: i64, read: impl FnOnce(&AlbumFacts) -> T) -> anyhow::Result<T> {
        if let Some(f) = self.album_facts.borrow().get(&album_id) {
            return Ok(read(f));
        }
        let mut loaded = self
            .db
            .call_blocking(move |conn| album_facts(conn, &[album_id]))?;
        let facts = loaded.remove(&album_id).unwrap_or_default();
        let out = read(&facts);
        self.album_facts.borrow_mut().insert(album_id, facts);
        Ok(out)
    }

    fn artist(&self, artist_id: i64) -> anyhow::Result<ArtistFacts> {
        if let Some(f) = self.artist_facts.borrow().get(&artist_id) {
            return Ok(f.clone());
        }
        let facts = self.db.call_blocking(move |conn| artist_facts(conn, artist_id))?;
        self.artist_facts.borrow_mut().insert(artist_id, facts.clone());
        Ok(facts)
    }
}

impl MusicLookup for BatchLookup {
    fn artists(&self) -> anyhow::Result<Arc<[Artist]>> {
        Ok(self.artists.clone())
    }

    fn aliases(&self, artist_metadata_id: i64) -> Vec<String> {
        self.aliases.get(&artist_metadata_id).cloned().unwrap_or_default()
    }

    fn albums_of(&self, artist: &Artist) -> anyhow::Result<Arc<[LibraryAlbum]>> {
        if let Some(albums) = self.albums.borrow().get(&artist.metadata.id) {
            return Ok(albums.clone());
        }
        let wanted = artist.clone();
        let load = self.db.call_blocking(move |conn| load_artist(conn, &wanted))?;
        let albums = load.albums.clone();
        self.keep(artist, load);
        Ok(albums)
    }

    fn track_files(&self, album_id: i64) -> anyhow::Result<Vec<FileFacts>> {
        self.album(album_id, |f| f.files.clone())
    }

    fn tracks_missing(&self, album_id: i64) -> anyhow::Result<bool> {
        self.album(album_id, |f| f.missing)
    }

    fn history(&self, album_id: i64) -> anyhow::Result<Vec<HistoryFacts>> {
        self.album(album_id, |f| f.history.clone())
    }

    fn blocklist(&self, artist_id: i64) -> anyhow::Result<Vec<BlocklistFacts>> {
        Ok(self.artist(artist_id)?.blocklist)
    }

    fn oldest_pending(&self, artist_id: i64, album_ids: &[i64]) -> anyhow::Result<Option<DateTime<Utc>>> {
        Ok(self
            .artist(artist_id)?
            .pending
            .into_iter()
            .filter(|(albums, _)| albums.iter().any(|id| album_ids.contains(id)))
            .map(|(_, published)| published)
            .min())
    }
}

/// Every artist's aliases, by metadata id.
pub(super) fn all_aliases(conn: &Connection) -> anyhow::Result<HashMap<i64, Vec<String>>> {
    let mut stmt = conn.prepare("SELECT id, aliases FROM artist_metadata")?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?)))?;
    let mut out = HashMap::new();
    for row in rows {
        let (id, aliases) = row?;
        let aliases: Vec<String> = aliases
            .and_then(|a| serde_json::from_str(&a).ok())
            .unwrap_or_default();
        out.insert(id, aliases);
    }
    Ok(out)
}

/// An artist's albums (`albums_of`), what is read of each, and of it.
fn load_artist(conn: &Connection, artist: &Artist) -> anyhow::Result<ArtistLoad> {
    let albums: Arc<[LibraryAlbum]> =
        library_albums(conn, store::albums_of_metadata(conn, artist.metadata.id)?)?.into();
    let ids: Vec<i64> = albums.iter().map(|a| a.album.id).collect();
    Ok(ArtistLoad {
        album_facts: album_facts(conn, &ids)?,
        facts: artist_facts(conn, artist.id)?,
        albums,
    })
}

/// The files, missing tracks and history of these albums, every one of
/// them in the map, by a few queries for all.
fn album_facts(conn: &Connection, album_ids: &[i64]) -> anyhow::Result<HashMap<i64, AlbumFacts>> {
    let mut out: HashMap<i64, AlbumFacts> = album_ids.iter().map(|id| (*id, AlbumFacts::default())).collect();
    for id in albums_missing_tracks(conn, album_ids)? {
        out.entry(id).or_default().missing = true;
    }
    for (id, files) in files_of(conn, album_ids)? {
        out.entry(id).or_default().files = files;
    }
    for (id, history) in history_of(conn, album_ids)? {
        out.entry(id).or_default().history = history;
    }
    Ok(out)
}

/// The track files of these albums, by album, each album's by id.
pub(super) fn files_of(conn: &Connection, album_ids: &[i64]) -> anyhow::Result<HashMap<i64, Vec<FileFacts>>> {
    let mut out: HashMap<i64, Vec<FileFacts>> = HashMap::new();
    for chunk in album_ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let files = store::track_files_where(
            conn,
            &format!("WHERE f.album_id IN ({marks}) ORDER BY f.id"),
            crate::sql::params_from_iter(chunk),
        )?;
        for f in files {
            out.entry(f.album_id).or_default().push(FileFacts {
                id: f.id,
                quality: quality_of(&f.quality),
                release_group: f.release_group,
                date_added: parse_date(&f.date_added),
                path: f.path,
            });
        }
    }
    Ok(out)
}

/// The history of these albums, by album, each album's newest first.
pub(super) fn history_of(
    conn: &Connection,
    album_ids: &[i64],
) -> anyhow::Result<HashMap<i64, Vec<HistoryFacts>>> {
    let mut out: HashMap<i64, Vec<HistoryFacts>> = HashMap::new();
    for chunk in album_ids.chunks(500) {
        let marks = vec!["?"; chunk.len()].join(", ");
        let mut stmt = conn.prepare_cached(&format!(
            "SELECT album_id, event_type, date, quality, download_id, source_title FROM history
              WHERE album_id IN ({marks}) ORDER BY date DESC, id DESC"
        ))?;
        let rows = stmt.query_map(crate::sql::params_from_iter(chunk), |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Option<i64>>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
            ))
        })?;
        for row in rows {
            let (album_id, event, date, quality, download_id, source_title) = row?;
            out.entry(album_id).or_default().push(HistoryFacts {
                event_type: event.unwrap_or(0),
                date: parse_date(&date).unwrap_or_default(),
                quality: quality_of(&serde_json::from_str(&quality).unwrap_or_default()),
                download_id,
                source_title,
            });
        }
    }
    Ok(out)
}

/// An artist's blocklist.
pub(super) fn blocklist_of(conn: &Connection, artist_id: i64) -> anyhow::Result<Vec<BlocklistFacts>> {
    let mut stmt = conn.prepare_cached(
        "SELECT source_title, protocol, published_date, size, indexer, torrent_info_hash
           FROM blocklist WHERE artist_id = ?1",
    )?;
    let rows = stmt.query_map([artist_id], |r| {
        Ok(BlocklistFacts {
            source_title: r.get(0)?,
            protocol: parse_protocol(&r.get::<_, Option<String>>(1)?.unwrap_or_default()),
            published_date: r.get::<_, Option<String>>(2)?.as_deref().and_then(parse_date),
            size: r.get(3)?,
            indexer: r.get(4)?,
            torrent_info_hash: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// An artist's blocklist and pending releases.
fn artist_facts(conn: &Connection, artist_id: i64) -> anyhow::Result<ArtistFacts> {
    let pending = crate::music::downloads::pending::pending_of_artist(conn, artist_id)?
        .into_iter()
        .map(|p| (p.album_ids, p.release.publish_date))
        .collect();
    Ok(ArtistFacts {
        blocklist: blocklist_of(conn, artist_id)?,
        pending,
    })
}
