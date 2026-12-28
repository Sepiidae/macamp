//! Music library: SQLite database, folder scanning, tag reading/writing, organizing,
//! duplicate detection, saved playlists and statistics.

use crate::util::{is_media_path, is_video_path, now_unix, sanitize_component};
use anyhow::{anyhow, Context, Result};
use rusqlite::types::Value as SqlValue;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use lofty::prelude::*;
use lofty::tag::{ItemKey, Tag};

#[derive(Clone, Debug, Serialize, Default)]
pub struct Track {
    pub id: i64,
    pub path: String,
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track_no: Option<i64>,
    pub disc_no: Option<i64>,
    pub duration: Option<f64>,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
    pub format: String,
    pub size: i64,
    pub is_video: bool,
    pub rating: i64,
    pub play_count: i64,
    pub last_played: Option<i64>,
    pub added_at: i64,
}

impl Track {
    pub fn display_title(&self) -> String {
        self.title
            .clone()
            .filter(|t| !t.trim().is_empty())
            .unwrap_or_else(|| {
                Path::new(&self.path)
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default()
            })
    }

    fn from_row(r: &Row) -> rusqlite::Result<Track> {
        Ok(Track {
            id: r.get("id")?,
            path: r.get("path")?,
            title: r.get("title")?,
            artist: r.get("artist")?,
            album: r.get("album")?,
            album_artist: r.get("album_artist")?,
            genre: r.get("genre")?,
            year: r.get("year")?,
            track_no: r.get("track_no")?,
            disc_no: r.get("disc_no")?,
            duration: r.get("duration")?,
            bitrate: r.get("bitrate")?,
            sample_rate: r.get("sample_rate")?,
            channels: r.get("channels")?,
            format: r.get::<_, Option<String>>("format")?.unwrap_or_default(),
            size: r.get::<_, Option<i64>>("size")?.unwrap_or(0),
            is_video: r.get::<_, i64>("is_video")? != 0,
            rating: r.get::<_, Option<i64>>("rating")?.unwrap_or(0),
            play_count: r.get::<_, Option<i64>>("play_count")?.unwrap_or(0),
            last_played: r.get("last_played")?,
            added_at: r.get::<_, Option<i64>>("added_at")?.unwrap_or(0),
        })
    }
}

/// Tag data read from a file.
#[derive(Clone, Debug, Default)]
pub struct TagMeta {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track: Option<i64>,
    pub disc: Option<i64>,
    pub duration: Option<f64>,
    pub bitrate: Option<i64>,
    pub sample_rate: Option<i64>,
    pub channels: Option<i64>,
}

fn clean(s: Option<String>) -> Option<String> {
    s.map(|s| s.trim().trim_matches('\0').to_string()).filter(|s| !s.is_empty())
}

fn parse_year(s: &str) -> Option<i64> {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.get(..4).and_then(|d| d.parse().ok())
}

pub fn read_tags(path: &Path) -> Option<TagMeta> {
    if let Ok(tagged) = lofty::read_from_path(path) {
        let props = tagged.properties();
        let mut m = TagMeta {
            duration: Some(props.duration().as_secs_f64()).filter(|d| *d > 0.0),
            bitrate: props.audio_bitrate().or(props.overall_bitrate()).map(|b| b as i64),
            sample_rate: props.sample_rate().map(|s| s as i64),
            channels: props.channels().map(|c| c as i64),
            ..Default::default()
        };
        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            m.title = clean(tag.title().map(|s| s.to_string()));
            m.artist = clean(tag.artist().map(|s| s.to_string()));
            m.album = clean(tag.album().map(|s| s.to_string()));
            m.genre = clean(tag.genre().map(|s| s.to_string()));
            m.album_artist = clean(tag.get_string(&ItemKey::AlbumArtist).map(|s| s.to_string()));
            m.track = tag.track().map(|t| t as i64);
            m.disc = tag.disk().map(|t| t as i64);
            m.year = tag
                .get_string(&ItemKey::Year)
                .and_then(parse_year)
                .or_else(|| tag.get_string(&ItemKey::RecordingDate).and_then(parse_year))
                .or_else(|| tag.get_string(&ItemKey::OriginalReleaseDate).and_then(parse_year));
        }
        return Some(m);
    }
    // Fallback (mostly video containers): ffprobe.
    let p = crate::probe::ffprobe(path)?;
    Some(TagMeta {
        title: clean(p.title),
        artist: clean(p.artist),
        album: clean(p.album),
        duration: p.duration,
        bitrate: p.bitrate.map(|b| (b / 1000) as i64),
        sample_rate: p.sample_rate.map(|s| s as i64),
        channels: p.channels.map(|c| c as i64),
        ..Default::default()
    })
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Query {
    pub text: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub video: Option<bool>,
    pub min_rating: Option<i64>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub sort: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct TagUpdate {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub track: Option<i64>,
    pub disc: Option<i64>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct ScanReport {
    pub scanned: usize,
    pub added: usize,
    pub updated: usize,
    pub unchanged: usize,
    pub removed: usize,
    pub errors: Vec<String>,
}

#[derive(Clone, Debug, Serialize)]
pub struct AlbumInfo {
    pub album: String,
    pub artist: String,
    pub year: Option<i64>,
    pub tracks: i64,
    pub duration: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct OrganizeItem {
    pub id: i64,
    pub from: String,
    pub to: String,
    pub status: String,
}

pub const DEFAULT_PATTERN: &str = "{album_artist}/{album}/{track} - {title}";

pub struct Library {
    conn: Connection,
}

impl Library {
    pub fn default_path() -> PathBuf {
        crate::util::data_dir().join("library.db")
    }

    pub fn open_default() -> Result<Self> {
        Self::open(&Self::default_path())
    }

    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path).with_context(|| format!("opening {}", path.display()))?;
        conn.busy_timeout(std::time::Duration::from_secs(10))?;
        conn.execute_batch(
            r#"
            PRAGMA journal_mode=WAL;
            PRAGMA synchronous=NORMAL;
            PRAGMA foreign_keys=ON;
            CREATE TABLE IF NOT EXISTS tracks(
                id INTEGER PRIMARY KEY,
                path TEXT UNIQUE NOT NULL,
                title TEXT, artist TEXT, album TEXT, album_artist TEXT, genre TEXT,
                year INTEGER, track_no INTEGER, disc_no INTEGER,
                duration REAL, bitrate INTEGER, sample_rate INTEGER, channels INTEGER,
                format TEXT, size INTEGER, mtime INTEGER,
                is_video INTEGER NOT NULL DEFAULT 0,
                rating INTEGER NOT NULL DEFAULT 0,
                play_count INTEGER NOT NULL DEFAULT 0,
                last_played INTEGER,
                added_at INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_tracks_artist ON tracks(artist COLLATE NOCASE);
            CREATE INDEX IF NOT EXISTS idx_tracks_album ON tracks(album COLLATE NOCASE);
            CREATE INDEX IF NOT EXISTS idx_tracks_genre ON tracks(genre COLLATE NOCASE);
            CREATE TABLE IF NOT EXISTS folders(path TEXT PRIMARY KEY);
            CREATE TABLE IF NOT EXISTS playlists(
                id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, created_at INTEGER, updated_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS playlist_items(
                playlist_id INTEGER NOT NULL REFERENCES playlists(id) ON DELETE CASCADE,
                position INTEGER NOT NULL,
                path TEXT NOT NULL
            );
            "#,
        )?;
        Ok(Library { conn })
    }

    // ---- folders -----------------------------------------------------------------------------

    pub fn folders(&self) -> Vec<String> {
        let mut st = match self.conn.prepare("SELECT path FROM folders ORDER BY path") {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        st.query_map([], |r| r.get(0))
            .map(|rows| rows.filter_map(|r| r.ok()).collect())
            .unwrap_or_default()
    }

    pub fn add_folder(&self, path: &Path) -> Result<String> {
        let p = std::fs::canonicalize(path).with_context(|| format!("folder {}", path.display()))?;
        if !p.is_dir() {
            return Err(anyhow!("not a directory: {}", p.display()));
        }
        let s = p.to_string_lossy().to_string();
        self.conn.execute("INSERT OR IGNORE INTO folders(path) VALUES(?1)", [&s])?;
        Ok(s)
    }

    /// Remove a watched folder and (optionally) forget its tracks.
    pub fn remove_folder(&self, path: &str, forget_tracks: bool) -> Result<usize> {
        self.conn.execute("DELETE FROM folders WHERE path = ?1", [path])?;
        if forget_tracks {
            let like = format!("{}/%", path.trim_end_matches('/'));
            return Ok(self.conn.execute("DELETE FROM tracks WHERE path LIKE ?1", [like])?);
        }
        Ok(0)
    }

    // ---- scanning ----------------------------------------------------------------------------

    pub fn scan_all(&mut self, progress: &mut dyn FnMut(usize, &Path)) -> Result<ScanReport> {
        let roots: Vec<PathBuf> = self.folders().into_iter().map(PathBuf::from).collect();
        self.scan(&roots, progress)
    }

    pub fn scan(&mut self, roots: &[PathBuf], progress: &mut dyn FnMut(usize, &Path)) -> Result<ScanReport> {
        let mut report = ScanReport::default();
        let mut existing: HashMap<String, (i64, i64)> = HashMap::new();
        {
            let mut st = self.conn.prepare("SELECT path, COALESCE(size,0), COALESCE(mtime,0) FROM tracks")?;
            let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)))?;
            for r in rows.flatten() {
                existing.insert(r.0, (r.1, r.2));
            }
        }
        let mut seen: HashSet<String> = HashSet::new();
        let now = now_unix();
        let mut batch = 0usize;
        let mut tx = self.conn.transaction()?;
        for root in roots {
            for entry in walkdir::WalkDir::new(root).follow_links(true).into_iter().filter_map(|e| e.ok()) {
                if !entry.file_type().is_file() || !is_media_path(entry.path()) {
                    continue;
                }
                let name = entry.file_name().to_string_lossy();
                if name.starts_with("._") {
                    continue; // macOS resource forks
                }
                let path = entry.path();
                let ps = path.to_string_lossy().to_string();
                report.scanned += 1;
                progress(report.scanned, path);
                seen.insert(ps.clone());
                let md = match entry.metadata() {
                    Ok(m) => m,
                    Err(e) => {
                        report.errors.push(format!("{ps}: {e}"));
                        continue;
                    }
                };
                let size = md.len() as i64;
                let mtime = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                if let Some((s, m)) = existing.get(&ps) {
                    if *s == size && *m == mtime {
                        report.unchanged += 1;
                        continue;
                    }
                }
                let meta = read_tags(path).unwrap_or_default();
                let is_new = !existing.contains_key(&ps);
                upsert(&tx, &ps, &meta, size, mtime, now)?;
                if is_new {
                    report.added += 1;
                } else {
                    report.updated += 1;
                }
                batch += 1;
                if batch >= 250 {
                    tx.commit()?;
                    tx = self.conn.transaction()?;
                    batch = 0;
                }
            }
        }
        // Forget files under the scanned roots that no longer exist.
        for (p, _) in existing.iter() {
            if seen.contains(p) {
                continue;
            }
            let under_root = roots.iter().any(|r| Path::new(p).starts_with(r));
            if under_root && !Path::new(p).exists() {
                tx.execute("DELETE FROM tracks WHERE path = ?1", [p])?;
                report.removed += 1;
            }
        }
        tx.commit()?;
        Ok(report)
    }

    /// Add or refresh specific files (e.g. files dropped on the player).
    pub fn import_files(&self, files: &[PathBuf]) -> Result<usize> {
        let now = now_unix();
        let mut n = 0;
        for f in files {
            if !is_media_path(f) {
                continue;
            }
            let Ok(md) = std::fs::metadata(f) else { continue };
            let mtime = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let meta = read_tags(f).unwrap_or_default();
            upsert(&self.conn, &f.to_string_lossy(), &meta, md.len() as i64, mtime, now)?;
            n += 1;
        }
        Ok(n)
    }

    pub fn remove_missing(&self) -> Result<usize> {
        let paths: Vec<String> = {
            let mut st = self.conn.prepare("SELECT path FROM tracks")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.flatten().collect()
        };
        let mut n = 0;
        for p in paths {
            if !Path::new(&p).exists() {
                n += self.conn.execute("DELETE FROM tracks WHERE path = ?1", [&p])?;
            }
        }
        Ok(n)
    }

    // ---- queries -----------------------------------------------------------------------------

    pub fn search(&self, q: &Query) -> Result<Vec<Track>> {
        let mut sql = String::from("SELECT * FROM tracks WHERE 1=1");
        let mut args: Vec<SqlValue> = Vec::new();
        if let Some(text) = q.text.as_deref() {
            for term in text.split_whitespace() {
                sql.push_str(
                    " AND (title LIKE ? OR artist LIKE ? OR album LIKE ? OR album_artist LIKE ? OR genre LIKE ? OR path LIKE ?)",
                );
                let like = format!("%{}%", term);
                for _ in 0..6 {
                    args.push(SqlValue::Text(like.clone()));
                }
            }
        }
        if let Some(a) = q.artist.as_deref() {
            sql.push_str(" AND (artist = ? COLLATE NOCASE OR album_artist = ? COLLATE NOCASE)");
            args.push(SqlValue::Text(a.into()));
            args.push(SqlValue::Text(a.into()));
        }
        if let Some(a) = q.album.as_deref() {
            sql.push_str(" AND album = ? COLLATE NOCASE");
            args.push(SqlValue::Text(a.into()));
        }
        if let Some(g) = q.genre.as_deref() {
            sql.push_str(" AND genre = ? COLLATE NOCASE");
            args.push(SqlValue::Text(g.into()));
        }
        if let Some(y) = q.year {
            sql.push_str(" AND year = ?");
            args.push(SqlValue::Integer(y));
        }
        if let Some(v) = q.video {
            sql.push_str(" AND is_video = ?");
            args.push(SqlValue::Integer(v as i64));
        }
        if let Some(r) = q.min_rating {
            sql.push_str(" AND rating >= ?");
            args.push(SqlValue::Integer(r));
        }
        let order = match q.sort.as_deref().unwrap_or("artist") {
            "title" => "title COLLATE NOCASE, artist COLLATE NOCASE",
            "album" => "album COLLATE NOCASE, disc_no, track_no",
            "year" => "year DESC, album COLLATE NOCASE, disc_no, track_no",
            "added" | "recent" => "added_at DESC, id DESC",
            "played" | "last_played" => "last_played DESC NULLS LAST",
            "plays" | "play_count" => "play_count DESC, last_played DESC",
            "rating" => "rating DESC, play_count DESC",
            "duration" => "duration DESC",
            "random" => "RANDOM()",
            "path" => "path",
            _ => "COALESCE(album_artist, artist) COLLATE NOCASE, year, album COLLATE NOCASE, disc_no, track_no, path",
        };
        sql.push_str(&format!(" ORDER BY {order} LIMIT ? OFFSET ?"));
        args.push(SqlValue::Integer(q.limit.unwrap_or(200).clamp(1, 100_000)));
        args.push(SqlValue::Integer(q.offset.unwrap_or(0).max(0)));
        let mut st = self.conn.prepare(&sql)?;
        let rows = st.query_map(params_from_iter(args.iter()), Track::from_row)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }

    pub fn track(&self, id: i64) -> Option<Track> {
        self.conn
            .query_row("SELECT * FROM tracks WHERE id = ?1", [id], Track::from_row)
            .optional()
            .ok()
            .flatten()
    }

    pub fn tracks_by_ids(&self, ids: &[i64]) -> Vec<Track> {
        ids.iter().filter_map(|id| self.track(*id)).collect()
    }

    pub fn track_by_path(&self, path: &Path) -> Option<Track> {
        self.conn
            .query_row("SELECT * FROM tracks WHERE path = ?1", [path.to_string_lossy()], Track::from_row)
            .optional()
            .ok()
            .flatten()
    }

    pub fn artists(&self, genre: Option<&str>) -> Vec<(String, i64)> {
        let (sql, arg) = match genre {
            Some(g) => (
                "SELECT COALESCE(NULLIF(album_artist,''), artist, 'Unknown Artist') a, COUNT(*) FROM tracks WHERE genre = ?1 COLLATE NOCASE GROUP BY a COLLATE NOCASE ORDER BY a COLLATE NOCASE",
                Some(g),
            ),
            None => (
                "SELECT COALESCE(NULLIF(album_artist,''), artist, 'Unknown Artist') a, COUNT(*) FROM tracks GROUP BY a COLLATE NOCASE ORDER BY a COLLATE NOCASE",
                None,
            ),
        };
        let Ok(mut st) = self.conn.prepare(sql) else { return vec![] };
        let map = |r: &Row| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?));
        let res = match arg {
            Some(g) => st.query_map([g], map).map(|r| r.flatten().collect()),
            None => st.query_map([], map).map(|r| r.flatten().collect()),
        };
        res.unwrap_or_default()
    }

    pub fn albums(&self, artist: Option<&str>) -> Vec<AlbumInfo> {
        let base = "SELECT COALESCE(album,'Unknown Album') al, COALESCE(NULLIF(album_artist,''), artist, 'Unknown Artist') ar, MAX(year), COUNT(*), COALESCE(SUM(duration),0) FROM tracks";
        let map = |r: &Row| {
            Ok(AlbumInfo {
                album: r.get(0)?,
                artist: r.get(1)?,
                year: r.get(2)?,
                tracks: r.get(3)?,
                duration: r.get(4)?,
            })
        };
        let res = match artist {
            Some(a) => {
                let sql = format!("{base} WHERE (artist = ?1 COLLATE NOCASE OR album_artist = ?1 COLLATE NOCASE) GROUP BY al COLLATE NOCASE ORDER BY MAX(year), al COLLATE NOCASE");
                self.conn.prepare(&sql).and_then(|mut st| st.query_map([a], map).map(|r| r.flatten().collect()))
            }
            None => {
                let sql = format!("{base} GROUP BY al COLLATE NOCASE, ar COLLATE NOCASE ORDER BY ar COLLATE NOCASE, MAX(year)");
                self.conn.prepare(&sql).and_then(|mut st| st.query_map([], map).map(|r| r.flatten().collect()))
            }
        };
        res.unwrap_or_default()
    }

    pub fn genres(&self) -> Vec<(String, i64)> {
        let Ok(mut st) = self.conn.prepare(
            "SELECT COALESCE(genre,'Unknown') g, COUNT(*) FROM tracks GROUP BY g COLLATE NOCASE ORDER BY COUNT(*) DESC",
        ) else {
            return vec![];
        };
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map(|r| r.flatten().collect())
            .unwrap_or_default()
    }

    pub fn stats(&self) -> Value {
        let one = |sql: &str| -> i64 { self.conn.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
        let total_dur: f64 = self
            .conn
            .query_row("SELECT COALESCE(SUM(duration),0) FROM tracks", [], |r| r.get(0))
            .unwrap_or(0.0);
        json!({
            "tracks": one("SELECT COUNT(*) FROM tracks WHERE is_video = 0"),
            "videos": one("SELECT COUNT(*) FROM tracks WHERE is_video = 1"),
            "artists": one("SELECT COUNT(DISTINCT COALESCE(NULLIF(album_artist,''), artist)) FROM tracks"),
            "albums": one("SELECT COUNT(DISTINCT album) FROM tracks"),
            "genres": one("SELECT COUNT(DISTINCT genre) FROM tracks"),
            "total_duration_seconds": total_dur.round(),
            "total_duration": crate::util::fmt_time(total_dur),
            "total_size_mb": one("SELECT COALESCE(SUM(size),0) FROM tracks") / (1024 * 1024),
            "missing_metadata": one("SELECT COUNT(*) FROM tracks WHERE title IS NULL OR artist IS NULL OR album IS NULL"),
            "rated": one("SELECT COUNT(*) FROM tracks WHERE rating > 0"),
            "total_plays": one("SELECT COALESCE(SUM(play_count),0) FROM tracks"),
            "top_genres": self.genres().into_iter().take(10).map(|(g, c)| json!({"genre": g, "tracks": c})).collect::<Vec<_>>(),
            "folders": self.folders(),
        })
    }

    pub fn duplicates(&self) -> Result<Vec<Vec<Track>>> {
        let mut st = self.conn.prepare(
            "SELECT * FROM tracks t WHERE title IS NOT NULL AND EXISTS (
                SELECT 1 FROM tracks u WHERE u.id != t.id
                  AND lower(u.title) = lower(t.title)
                  AND lower(COALESCE(u.artist,'')) = lower(COALESCE(t.artist,''))
                  AND abs(COALESCE(u.duration,0) - COALESCE(t.duration,0)) < 3)
             ORDER BY lower(artist), lower(title), duration",
        )?;
        let rows: Vec<Track> = st.query_map([], Track::from_row)?.flatten().collect();
        let mut groups: Vec<Vec<Track>> = Vec::new();
        for t in rows {
            let key = |x: &Track| {
                (
                    x.title.clone().unwrap_or_default().to_lowercase(),
                    x.artist.clone().unwrap_or_default().to_lowercase(),
                )
            };
            match groups.last_mut() {
                Some(g) if key(&g[0]) == key(&t) && (g[0].duration.unwrap_or(0.0) - t.duration.unwrap_or(0.0)).abs() < 3.0 => g.push(t),
                _ => groups.push(vec![t]),
            }
        }
        groups.retain(|g| g.len() > 1);
        Ok(groups)
    }

    pub fn missing_metadata(&self, limit: i64) -> Result<Vec<Track>> {
        let mut st = self.conn.prepare(
            "SELECT * FROM tracks WHERE title IS NULL OR artist IS NULL OR album IS NULL OR genre IS NULL ORDER BY path LIMIT ?1",
        )?;
        let rows = st.query_map([limit], Track::from_row)?.flatten().collect();
        Ok(rows)
    }

    // ---- edits -------------------------------------------------------------------------------

    pub fn record_play(&self, path: &Path) {
        let _ = self.conn.execute(
            "UPDATE tracks SET play_count = play_count + 1, last_played = ?1 WHERE path = ?2",
            params![now_unix(), path.to_string_lossy()],
        );
    }

    pub fn set_rating(&self, id: i64, rating: i64) -> Result<()> {
        let n = self.conn.execute("UPDATE tracks SET rating = ?1 WHERE id = ?2", params![rating.clamp(0, 5), id])?;
        if n == 0 {
            return Err(anyhow!("no track with id {id}"));
        }
        Ok(())
    }

    pub fn forget_track(&self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM tracks WHERE id = ?1", [id])?;
        Ok(())
    }

    /// Write tags to the file itself and update the database.
    pub fn update_tags(&self, id: i64, u: &TagUpdate) -> Result<Track> {
        let t = self.track(id).ok_or_else(|| anyhow!("no track with id {id}"))?;
        let path = PathBuf::from(&t.path);
        let mut file_written = true;
        if let Err(e) = write_tags(&path, u) {
            // Still keep the DB edit so the library reflects the user's intent.
            eprintln!("rustyamp: could not write tags to {}: {e}", path.display());
            file_written = false;
        }
        let set = |col: &str, v: &Option<String>| -> Result<()> {
            if let Some(v) = v {
                let v = v.trim();
                let val: Option<&str> = if v.is_empty() { None } else { Some(v) };
                self.conn.execute(&format!("UPDATE tracks SET {col} = ?1 WHERE id = ?2"), params![val, id])?;
            }
            Ok(())
        };
        set("title", &u.title)?;
        set("artist", &u.artist)?;
        set("album", &u.album)?;
        set("album_artist", &u.album_artist)?;
        set("genre", &u.genre)?;
        for (col, v) in [("year", u.year), ("track_no", u.track), ("disc_no", u.disc)] {
            if let Some(v) = v {
                let val: Option<i64> = if v <= 0 { None } else { Some(v) };
                self.conn.execute(&format!("UPDATE tracks SET {col} = ?1 WHERE id = ?2"), params![val, id])?;
            }
        }
        if file_written {
            // Keep size/mtime in sync so the next scan doesn't re-read needlessly.
            if let Ok(md) = std::fs::metadata(&path) {
                let mtime = md
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| d.as_secs() as i64)
                    .unwrap_or(0);
                self.conn.execute(
                    "UPDATE tracks SET size = ?1, mtime = ?2 WHERE id = ?3",
                    params![md.len() as i64, mtime, id],
                )?;
            }
        }
        self.track(id).ok_or_else(|| anyhow!("track vanished"))
    }

    /// Plan (dry run) or perform moving/copying files into a tidy folder structure.
    pub fn organize(
        &self,
        dest: &Path,
        pattern: &str,
        copy: bool,
        dry_run: bool,
        ids: Option<&[i64]>,
    ) -> Result<Vec<OrganizeItem>> {
        let tracks = match ids {
            Some(ids) => self.tracks_by_ids(ids),
            None => self.search(&Query { limit: Some(1_000_000), sort: Some("path".into()), ..Default::default() })?,
        };
        let mut planned: HashSet<PathBuf> = HashSet::new();
        let mut out = Vec::new();
        if !dry_run {
            std::fs::create_dir_all(dest)?;
        }
        for t in tracks {
            let from = PathBuf::from(&t.path);
            let ext = crate::util::ext_of(&from);
            let rel = render_pattern(pattern, &t);
            let mut to = dest.join(format!("{rel}.{ext}"));
            if to == from {
                out.push(OrganizeItem { id: t.id, from: t.path.clone(), to: to.to_string_lossy().into(), status: "unchanged".into() });
                continue;
            }
            let mut k = 2;
            while (to.exists() && to != from) || planned.contains(&to) {
                to = dest.join(format!("{rel} ({k}).{ext}"));
                k += 1;
            }
            planned.insert(to.clone());
            let mut item = OrganizeItem { id: t.id, from: t.path.clone(), to: to.to_string_lossy().into(), status: "planned".into() };
            if !dry_run {
                item.status = match transfer(&from, &to, copy) {
                    Ok(()) => {
                        if !copy {
                            self.conn.execute(
                                "UPDATE tracks SET path = ?1 WHERE id = ?2",
                                params![to.to_string_lossy(), t.id],
                            )?;
                            // Tidy up now-empty source folders.
                            let mut dir = from.parent();
                            for _ in 0..2 {
                                match dir {
                                    Some(d) if std::fs::remove_dir(d).is_ok() => dir = d.parent(),
                                    _ => break,
                                }
                            }
                        }
                        if copy { "copied".into() } else { "moved".into() }
                    }
                    Err(e) => format!("error: {e}"),
                };
            }
            out.push(item);
        }
        if !dry_run && !copy {
            let covered = self.folders().iter().any(|f| dest.starts_with(f));
            if !covered {
                let _ = self.add_folder(dest);
            }
        }
        Ok(out)
    }

    // ---- saved playlists ---------------------------------------------------------------------

    pub fn playlists(&self) -> Vec<Value> {
        let Ok(mut st) = self.conn.prepare(
            "SELECT p.name, COUNT(i.path), p.updated_at FROM playlists p LEFT JOIN playlist_items i ON i.playlist_id = p.id GROUP BY p.id ORDER BY p.name COLLATE NOCASE",
        ) else {
            return vec![];
        };
        st.query_map([], |r| {
            Ok(json!({"name": r.get::<_, String>(0)?, "items": r.get::<_, i64>(1)?, "updated_at": r.get::<_, Option<i64>>(2)?}))
        })
        .map(|r| r.flatten().collect())
        .unwrap_or_default()
    }

    pub fn save_playlist(&mut self, name: &str, paths: &[PathBuf]) -> Result<()> {
        let now = now_unix();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO playlists(name, created_at, updated_at) VALUES(?1, ?2, ?2) ON CONFLICT(name) DO UPDATE SET updated_at = ?2",
            params![name, now],
        )?;
        let id: i64 = tx.query_row("SELECT id FROM playlists WHERE name = ?1", [name], |r| r.get(0))?;
        tx.execute("DELETE FROM playlist_items WHERE playlist_id = ?1", [id])?;
        for (i, p) in paths.iter().enumerate() {
            tx.execute(
                "INSERT INTO playlist_items(playlist_id, position, path) VALUES(?1, ?2, ?3)",
                params![id, i as i64, p.to_string_lossy()],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn load_playlist(&self, name: &str) -> Result<Vec<PathBuf>> {
        let id: i64 = self
            .conn
            .query_row("SELECT id FROM playlists WHERE name = ?1 COLLATE NOCASE", [name], |r| r.get(0))
            .optional()?
            .ok_or_else(|| anyhow!("no playlist named '{name}'"))?;
        let mut st = self.conn.prepare("SELECT path FROM playlist_items WHERE playlist_id = ?1 ORDER BY position")?;
        let rows = st.query_map([id], |r| r.get::<_, String>(0))?;
        Ok(rows.flatten().map(PathBuf::from).collect())
    }

    pub fn delete_playlist(&self, name: &str) -> Result<()> {
        let n = self.conn.execute("DELETE FROM playlists WHERE name = ?1 COLLATE NOCASE", [name])?;
        if n == 0 {
            return Err(anyhow!("no playlist named '{name}'"));
        }
        Ok(())
    }
}

fn upsert(conn: &Connection, path: &str, m: &TagMeta, size: i64, mtime: i64, now: i64) -> Result<()> {
    let p = Path::new(path);
    conn.execute(
        "INSERT INTO tracks(path, title, artist, album, album_artist, genre, year, track_no, disc_no,
                duration, bitrate, sample_rate, channels, format, size, mtime, is_video, added_at)
         VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18)
         ON CONFLICT(path) DO UPDATE SET title=excluded.title, artist=excluded.artist, album=excluded.album,
                album_artist=excluded.album_artist, genre=excluded.genre, year=excluded.year,
                track_no=excluded.track_no, disc_no=excluded.disc_no, duration=excluded.duration,
                bitrate=excluded.bitrate, sample_rate=excluded.sample_rate, channels=excluded.channels,
                format=excluded.format, size=excluded.size, mtime=excluded.mtime, is_video=excluded.is_video",
        params![
            path,
            m.title,
            m.artist,
            m.album,
            m.album_artist,
            m.genre,
            m.year,
            m.track,
            m.disc,
            m.duration,
            m.bitrate,
            m.sample_rate,
            m.channels,
            crate::util::ext_of(p),
            size,
            mtime,
            is_video_path(p) as i64,
            now
        ],
    )?;
    Ok(())
}

fn write_tags(path: &Path, u: &TagUpdate) -> Result<()> {
    let mut tagged = lofty::read_from_path(path)?;
    if tagged.primary_tag().is_none() {
        let tt = tagged.primary_tag_type();
        tagged.insert_tag(Tag::new(tt));
    }
    let tag = tagged.primary_tag_mut().ok_or_else(|| anyhow!("file cannot hold tags"))?;
    let text = |tag: &mut Tag, key: ItemKey, v: &Option<String>| {
        if let Some(v) = v {
            if v.trim().is_empty() {
                tag.remove_key(&key);
            } else {
                tag.insert_text(key, v.trim().to_string());
            }
        }
    };
    text(tag, ItemKey::TrackTitle, &u.title);
    text(tag, ItemKey::TrackArtist, &u.artist);
    text(tag, ItemKey::AlbumTitle, &u.album);
    text(tag, ItemKey::AlbumArtist, &u.album_artist);
    text(tag, ItemKey::Genre, &u.genre);
    if let Some(y) = u.year {
        text(tag, ItemKey::Year, &Some(if y > 0 { y.to_string() } else { String::new() }));
    }
    if let Some(t) = u.track {
        if t > 0 {
            tag.set_track(t as u32);
        } else {
            tag.remove_track();
        }
    }
    if let Some(d) = u.disc {
        if d > 0 {
            tag.set_disk(d as u32);
        } else {
            tag.remove_disk();
        }
    }
    tag.save_to_path(path, lofty::config::WriteOptions::default())?;
    Ok(())
}

pub fn render_pattern(pattern: &str, t: &Track) -> String {
    let artist = t.artist.clone().unwrap_or_else(|| "Unknown Artist".into());
    let fields: [(&str, String); 9] = [
        ("{album_artist}", t.album_artist.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| artist.clone())),
        ("{artist}", artist.clone()),
        ("{album}", t.album.clone().unwrap_or_else(|| "Unknown Album".into())),
        ("{title}", t.display_title()),
        ("{track}", t.track_no.map(|n| format!("{n:02}")).unwrap_or_else(|| "00".into())),
        ("{disc}", t.disc_no.map(|n| n.to_string()).unwrap_or_else(|| "1".into())),
        ("{year}", t.year.map(|y| y.to_string()).unwrap_or_else(|| "0000".into())),
        ("{genre}", t.genre.clone().unwrap_or_else(|| "Unknown Genre".into())),
        ("{ext}", crate::util::ext_of(Path::new(&t.path))),
    ];
    // Substitute per path component so values can't introduce extra folders.
    pattern
        .split('/')
        .filter(|c| !c.is_empty())
        .map(|comp| {
            let mut s = comp.to_string();
            for (k, v) in fields.iter() {
                s = s.replace(k, v);
            }
            sanitize_component(&s)
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn transfer(from: &Path, to: &Path, copy: bool) -> Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if copy {
        std::fs::copy(from, to)?;
        return Ok(());
    }
    if std::fs::rename(from, to).is_err() {
        // Cross-device: copy then delete.
        std::fs::copy(from, to)?;
        std::fs::remove_file(from)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_pattern() {
        let t = Track {
            path: "/x/song.flac".into(),
            title: Some("Hey/You".into()),
            artist: Some("Band".into()),
            album: Some("Wall".into()),
            track_no: Some(3),
            ..Default::default()
        };
        assert_eq!(render_pattern(DEFAULT_PATTERN, &t), "Band/Wall/03 - Hey_You");
        assert_eq!(render_pattern("{genre}/{year}/{title}", &t), "Unknown Genre/0000/Hey_You");
    }

    #[test]
    fn database_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rustyamp-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut lib = Library::open(&dir.join("t.db")).unwrap();
        let meta = TagMeta { title: Some("One".into()), artist: Some("A".into()), album: Some("X".into()), ..Default::default() };
        upsert(&lib.conn, "/m/one.mp3", &meta, 10, 1, 1).unwrap();
        upsert(&lib.conn, "/m/two.mp3", &TagMeta { title: Some("Two".into()), ..meta.clone() }, 10, 1, 1).unwrap();
        let found = lib.search(&Query { text: Some("two".into()), ..Default::default() }).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(lib.artists(None), vec![("A".to_string(), 2)]);
        lib.save_playlist("mix", &[PathBuf::from("/m/two.mp3")]).unwrap();
        assert_eq!(lib.load_playlist("MIX").unwrap(), vec![PathBuf::from("/m/two.mp3")]);
        let plan = lib.organize(Path::new("/dest"), DEFAULT_PATTERN, false, true, None).unwrap();
        let want = Path::new("/dest").join("A/X/00 - One.mp3").to_string_lossy().to_string();
        assert!(plan.iter().any(|p| p.to == want));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
