//! Model Context Protocol server (JSON-RPC 2.0 over stdio).
//!
//! Run with `rustyamp mcp`. Library tools work directly on the SQLite database (the player
//! doesn't need to be open); playback tools drive the running player through the local
//! control socket and launch it on demand.

use crate::control;
use crate::library::{Library, Query, TagUpdate, DEFAULT_PATTERN};
use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::path::PathBuf;

const PROTOCOL_VERSION: &str = "2025-06-18";

pub fn run() -> Result<()> {
    let mut server = Server { lib: None };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let err = json!({"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":format!("parse error: {e}")}});
                writeln!(stdout, "{err}")?;
                stdout.flush()?;
                continue;
            }
        };
        // Batches are allowed by older protocol revisions.
        let replies: Vec<Value> = if let Some(arr) = msg.as_array() {
            arr.iter().filter_map(|m| server.handle(m)).collect()
        } else {
            server.handle(&msg).into_iter().collect()
        };
        for r in replies {
            writeln!(stdout, "{r}")?;
        }
        stdout.flush()?;
    }
    Ok(())
}

struct Server {
    lib: Option<Library>,
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
    })
}

fn tools() -> Vec<Value> {
    let query_props = json!({
        "query": {"type": "string", "description": "Free text; every word must match title, artist, album, genre or path"},
        "artist": {"type": "string", "description": "Exact artist or album artist (case-insensitive)"},
        "album": {"type": "string", "description": "Exact album name (case-insensitive)"},
        "genre": {"type": "string", "description": "Exact genre (case-insensitive)"},
        "year": {"type": "integer"},
        "video": {"type": "boolean", "description": "true = only videos, false = only audio"},
        "min_rating": {"type": "integer", "minimum": 0, "maximum": 5},
        "sort": {"type": "string", "enum": ["artist", "title", "album", "year", "added", "played", "plays", "rating", "duration", "random", "path"]},
        "limit": {"type": "integer", "minimum": 1, "maximum": 5000, "default": 50},
        "offset": {"type": "integer", "minimum": 0},
    });
    let mut from_query = query_props.clone();
    from_query["replace"] = json!({"type": "boolean", "description": "Clear the queue first (default true)"});
    from_query["play_now"] = json!({"type": "boolean", "description": "Start playing the first added track (default true)"});
    from_query["shuffle"] = json!({"type": "boolean", "description": "Shuffle the selection before queueing"});

    vec![
        // ---- player ----
        tool("player_status", "Current playback state: track, position/duration, volume, EQ, shuffle/repeat, format details and active visualization.", json!({}), &[]),
        tool("player_control", "Transport control for the RustyAmp player (launches the player if needed).",
            json!({"action": {"type": "string", "enum": ["play", "pause", "resume", "toggle", "stop", "next", "previous"]}}), &["action"]),
        tool("player_seek", "Seek within the current track.",
            json!({"seconds": {"type": "number"}, "percent": {"type": "number", "minimum": 0, "maximum": 100}, "relative": {"type": "boolean", "description": "Treat 'seconds' as an offset from the current position"}}), &[]),
        tool("player_volume", "Set volume (0-100) and/or balance (-100 left .. 100 right).",
            json!({"volume": {"type": "number", "minimum": 0, "maximum": 100}, "balance": {"type": "number", "minimum": -100, "maximum": 100}}), &[]),
        tool("player_mode", "Set shuffle and/or repeat mode, and closed captions/subtitles for video and live TV.",
            json!({"shuffle": {"type": "boolean"}, "repeat": {"type": "string", "enum": ["off", "all", "one"]},
                   "captions": {"type": "boolean", "description": "Show closed captions or subtitles"},
                   "caption_track": {"type": "string", "description": "Caption track label from player_status captions.tracks (e.g. CC1, en (SRT file)); turns captions on"}}), &[]),
        tool("equalizer", "Get or change the 10-band equalizer (60,170,310,600,1k,3k,6k,12k,14k,16k Hz). Call with no arguments to read it.",
            json!({
                "enabled": {"type": "boolean"},
                "preset": {"type": "string", "description": "Flat, Rock, Pop, Jazz, Classical, Dance, Bass Boost, Treble Boost, Vocal, Loudness, Headphones, Live, Soft"},
                "preamp": {"type": "number", "minimum": -12, "maximum": 12},
                "bands": {"type": "array", "items": {"type": "number", "minimum": -12, "maximum": 12}, "maxItems": 10, "description": "Gains in dB, lowest band first"},
            }), &[]),
        tool("visualization", "Get or change the visualizer: full-size preset (by name or index), auto-cycling, and the mini display mode in the player window.",
            json!({
                "preset": {"description": "Preset name (partial match) or index", "anyOf": [{"type": "string"}, {"type": "integer"}]},
                "auto_cycle": {"type": "boolean"},
                "cycle_seconds": {"type": "number", "minimum": 3, "maximum": 600},
                "mini_mode": {"type": "string", "enum": ["spectrum", "oscilloscope", "off"]},
            }), &[]),
        tool("player_show", "Bring a view to the front in the player window.",
            json!({"tab": {"type": "string", "enum": ["visualizer", "video", "library", "tv", "network"]},
                   "server": {"type": "string", "description": "network tab: open this media server (name or id)"},
                   "folder": {"type": "string", "description": "network tab: folder id to open on that server (default: top level)"}}), &["tab"]),
        // ---- queue ----
        tool("queue_get", "List the play queue (current playlist).",
            json!({"offset": {"type": "integer", "minimum": 0}, "limit": {"type": "integer", "minimum": 1, "maximum": 2000}}), &[]),
        tool("queue_add", "Add library tracks (by id) and/or files, folders or .m3u playlists (by path) to the queue.",
            json!({
                "track_ids": {"type": "array", "items": {"type": "integer"}},
                "paths": {"type": "array", "items": {"type": "string"}},
                "replace": {"type": "boolean", "description": "Clear the queue first"},
                "next": {"type": "boolean", "description": "Insert right after the current track instead of at the end"},
                "play_now": {"type": "boolean", "description": "Start playing the first added item"},
            }), &[]),
        tool("queue_from_library", "Build the queue from a library query (e.g. an artist, album, genre, or top-rated tracks) and optionally start playing.", from_query, &[]),
        tool("queue_play_index", "Play the queue entry at the given index.", json!({"index": {"type": "integer", "minimum": 0}}), &["index"]),
        tool("queue_remove", "Remove entries from the queue by index.", json!({"indices": {"type": "array", "items": {"type": "integer"}}}), &["indices"]),
        tool("queue_move", "Move a queue entry to a new position.", json!({"from": {"type": "integer"}, "to": {"type": "integer"}}), &["from", "to"]),
        tool("queue_arrange", "Clear, shuffle or sort the queue.",
            json!({"action": {"type": "string", "enum": ["clear", "shuffle", "sort"]}, "by": {"type": "string", "enum": ["artist", "title", "path", "reverse"]}}), &["action"]),
        // ---- library ----
        tool("library_search", "Search the music/video library. Returns tracks with ids usable by other tools.", query_props, &[]),
        tool("library_browse", "Browse the library by artists, albums (optionally for one artist) or genres, with counts.",
            json!({"level": {"type": "string", "enum": ["artists", "albums", "genres"]}, "artist": {"type": "string"}, "genre": {"type": "string"}}), &["level"]),
        tool("library_track", "Full details for one track by id.", json!({"id": {"type": "integer"}}), &["id"]),
        tool("library_stats", "Library overview: counts, total duration/size, top genres, watched folders.", json!({}), &[]),
        tool("library_folders", "List, add or remove watched library folders.",
            json!({"action": {"type": "string", "enum": ["list", "add", "remove"]}, "path": {"type": "string"}, "forget_tracks": {"type": "boolean", "description": "When removing, also drop its tracks from the library"}}), &["action"]),
        tool("library_scan", "Scan watched folders (or add and scan a new folder) for new, changed and deleted media. Can take a while for large collections.",
            json!({"path": {"type": "string", "description": "Optional folder to add before scanning"}, "only_path": {"type": "boolean", "description": "Scan only 'path' rather than all folders"}}), &[]),
        tool("library_update_tags", "Edit a track's metadata. Writes tags into the file itself and updates the library. Empty string clears a field.",
            json!({
                "id": {"type": "integer"}, "title": {"type": "string"}, "artist": {"type": "string"}, "album": {"type": "string"},
                "album_artist": {"type": "string"}, "genre": {"type": "string"}, "year": {"type": "integer"},
                "track": {"type": "integer"}, "disc": {"type": "integer"},
            }), &["id"]),
        tool("library_bulk_update_tags", "Apply the same metadata change to many tracks at once (e.g. fix an album name or set a genre).",
            json!({
                "ids": {"type": "array", "items": {"type": "integer"}},
                "artist": {"type": "string"}, "album": {"type": "string"}, "album_artist": {"type": "string"},
                "genre": {"type": "string"}, "year": {"type": "integer"},
            }), &["ids"]),
        tool("library_rate", "Rate a track from 0 (unrated) to 5 stars.", json!({"id": {"type": "integer"}, "rating": {"type": "integer", "minimum": 0, "maximum": 5}}), &["id", "rating"]),
        tool("library_organize", "Move or copy media files into a folder structure built from tags. ALWAYS preview with dry_run=true (the default) and confirm with the user before running with dry_run=false. Pattern tokens: {album_artist} {artist} {album} {title} {track} {disc} {year} {genre}.",
            json!({
                "destination": {"type": "string", "description": "Root folder for the organized library"},
                "pattern": {"type": "string", "default": DEFAULT_PATTERN},
                "mode": {"type": "string", "enum": ["move", "copy"], "default": "move"},
                "dry_run": {"type": "boolean", "default": true},
                "track_ids": {"type": "array", "items": {"type": "integer"}, "description": "Limit to these tracks (default: whole library)"},
                "preview_limit": {"type": "integer", "default": 100},
            }), &["destination"]),
        tool("library_duplicates", "Find probable duplicate tracks (same title + artist, durations within 3 s).", json!({"limit": {"type": "integer", "default": 100}}), &[]),
        tool("library_missing_metadata", "Tracks missing title, artist, album or genre — candidates for tag cleanup.", json!({"limit": {"type": "integer", "default": 100}}), &[]),
        tool("library_cleanup", "Remove library entries whose files no longer exist on disk.", json!({}), &[]),
        // ---- live TV / streams ----
        tool("tv_discover", "Search the local network for HDHomeRun TV tuners (optionally also trying specific IPs).",
            json!({"ips": {"type": "array", "items": {"type": "string"}}}), &[]),
        tool("tv_channels", "List live TV channels from HDHomeRun tuners.",
            json!({"query": {"type": "string", "description": "Filter by name or number prefix"}, "favorites": {"type": "boolean"}, "hd": {"type": "boolean"}}), &[]),
        tool("tv_watch", "Tune to a live TV channel in the player (by number like '5.1' or by name).",
            json!({"channel": {"type": "string"}}), &["channel"]),
        tool("net_discover", "Search the local network for media shared by other devices: DLNA/UPnP media servers (NAS, Plex, Jellyfin, TVs) and SMB/NFS/AFP file shares announced over Bonjour.",
            json!({}), &[]),
        tool("net_browse", "List a folder on a DLNA/UPnP media server. Returns sub-folders and media items with their ids.",
            json!({"server": {"type": "string", "description": "Server name (or part of it) or id from net_discover"}, "id": {"type": "string", "description": "Folder id; omit for the server's top level", "default": "0"}, "query": {"type": "string", "description": "Only entries whose title, artist or album contains this"}, "limit": {"type": "integer", "default": 500}}), &["server"]),
        tool("net_play", "Play or queue a media server item or a whole folder (with its sub-folders) in the player.",
            json!({"server": {"type": "string"}, "id": {"type": "string", "description": "Item or folder id from net_browse"}, "replace": {"type": "boolean", "default": false, "description": "Replace the queue"}, "play": {"type": "boolean", "default": true, "description": "Start playing the first item"}}), &["server", "id"]),
        tool("stream_play", "Play a network audio stream URL (internet radio, Icecast/Shoutcast, HLS) in the player.",
            json!({"url": {"type": "string"}, "title": {"type": "string"}, "video": {"type": "boolean", "description": "true if the stream has video"}}), &["url"]),
        tool("web_remote", "Turn the LAN web remote/streaming server on or off, or get its URL (with access key) to open on a phone or TV.",
            json!({"enabled": {"type": "boolean"}}), &[]),
        tool("skin", "List classic (.wsz) skins, switch skin ('native' for RustyAmp's own look), or install one from a URL or file path and switch to it.",
            json!({"name": {"type": "string", "description": "Skin to use; omit to just list"}, "install_url": {"type": "string", "description": "https URL of a .wsz file"}, "install_path": {"type": "string", "description": "Local .wsz file"}}), &[]),
        // ---- saved playlists ----
        tool("playlist_list", "List saved playlists.", json!({}), &[]),
        tool("playlist_save", "Save a playlist from the current queue or from library track ids.",
            json!({"name": {"type": "string"}, "track_ids": {"type": "array", "items": {"type": "integer"}, "description": "Omit to save the current queue"}}), &["name"]),
        tool("playlist_load", "Load a saved playlist into the queue.",
            json!({"name": {"type": "string"}, "replace": {"type": "boolean", "default": true}, "play_now": {"type": "boolean", "default": true}}), &["name"]),
        tool("playlist_delete", "Delete a saved playlist.", json!({"name": {"type": "string"}}), &["name"]),
        tool("playlist_export_m3u", "Export a saved playlist (or the current queue if name is omitted) to an .m3u file.",
            json!({"name": {"type": "string"}, "path": {"type": "string"}}), &["path"]),
    ]
}

fn compact_track(t: &crate::library::Track) -> Value {
    json!({
        "id": t.id, "title": t.display_title(), "artist": t.artist, "album": t.album,
        "album_artist": t.album_artist, "genre": t.genre, "year": t.year, "track": t.track_no,
        "duration": t.duration.map(|d| d.round()), "rating": t.rating, "plays": t.play_count,
        "is_video": t.is_video, "path": t.path,
    })
}

fn query_from(args: &Value) -> Query {
    Query {
        text: args["query"].as_str().map(String::from),
        artist: args["artist"].as_str().map(String::from),
        album: args["album"].as_str().map(String::from),
        genre: args["genre"].as_str().map(String::from),
        year: args["year"].as_i64(),
        video: args["video"].as_bool(),
        min_rating: args["min_rating"].as_i64(),
        limit: Some(args["limit"].as_i64().unwrap_or(50)),
        offset: args["offset"].as_i64(),
        sort: args["sort"].as_str().map(String::from),
    }
}

fn player(cmd: &str, args: Value) -> Result<Value> {
    match control::call(cmd, args.clone()) {
        Ok(v) => Ok(v),
        Err(_) => {
            control::launch_player()?;
            control::call(cmd, args)
        }
    }
}

fn notify_library_changed() {
    let _ = control::call("library_changed", json!({}));
}

impl Server {
    fn lib(&mut self) -> Result<&mut Library> {
        if self.lib.is_none() {
            self.lib = Some(Library::open_default()?);
        }
        Ok(self.lib.as_mut().unwrap())
    }

    fn handle(&mut self, msg: &Value) -> Option<Value> {
        let method = msg.get("method").and_then(|m| m.as_str())?;
        let id = msg.get("id").cloned();
        let params = msg.get("params").cloned().unwrap_or(json!({}));
        let id = id?; // notifications get no reply
        let result: std::result::Result<Value, (i64, String)> = match method {
            "initialize" => {
                let requested = params["protocolVersion"].as_str().unwrap_or(PROTOCOL_VERSION);
                let version = if ["2024-11-05", "2025-03-26", "2025-06-18"].contains(&requested) { requested } else { PROTOCOL_VERSION };
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}, "resources": {"listChanged": false}, "prompts": {"listChanged": false}},
                    "serverInfo": {"name": "rustyamp", "title": "RustyAmp media player", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "RustyAmp is a local music/video player with a SQLite-backed library. Use library_search/library_browse to find track ids, then queue_add/queue_from_library to play them. player_* tools control playback (the player window launches automatically). library_organize moves files on disk: always run it with dry_run=true first and get the user's confirmation."
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("").to_string();
                let args = params.get("arguments").cloned().unwrap_or(json!({}));
                let args = if args.is_null() { json!({}) } else { args };
                match self.call_tool(&name, &args) {
                    Ok(v) => Ok(json!({"content": [{"type": "text", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}], "isError": false})),
                    Err(e) => Ok(json!({"content": [{"type": "text", "text": format!("Error: {e}")}], "isError": true})),
                }
            }
            "resources/list" => Ok(json!({"resources": [
                {"uri": "rustyamp://player/status", "name": "Player status", "mimeType": "application/json"},
                {"uri": "rustyamp://player/queue", "name": "Play queue", "mimeType": "application/json"},
                {"uri": "rustyamp://library/stats", "name": "Library statistics", "mimeType": "application/json"},
                {"uri": "rustyamp://library/artists", "name": "All artists", "mimeType": "application/json"},
                {"uri": "rustyamp://library/genres", "name": "All genres", "mimeType": "application/json"},
            ]})),
            "resources/templates/list" => Ok(json!({"resourceTemplates": [
                {"uriTemplate": "rustyamp://library/track/{id}", "name": "Track details", "mimeType": "application/json"},
                {"uriTemplate": "rustyamp://library/artist/{name}/albums", "name": "Albums by artist", "mimeType": "application/json"},
            ]})),
            "resources/read" => {
                let uri = params["uri"].as_str().unwrap_or("").to_string();
                match self.read_resource(&uri) {
                    Ok(v) => Ok(json!({"contents": [{"uri": uri, "mimeType": "application/json", "text": serde_json::to_string_pretty(&v).unwrap_or_default()}]})),
                    Err(e) => Err((-32002, e.to_string())),
                }
            }
            "prompts/list" => Ok(json!({"prompts": [
                {"name": "dj_set", "description": "Build and start a queue for a mood or activity from the local library",
                 "arguments": [{"name": "mood", "description": "e.g. 'late night coding', 'upbeat 90s'", "required": true}, {"name": "minutes", "description": "Approximate length", "required": false}]},
                {"name": "clean_library", "description": "Audit the library for missing tags and duplicates and propose fixes", "arguments": []},
                {"name": "organize_library", "description": "Plan reorganizing files into Artist/Album folders (dry run first)",
                 "arguments": [{"name": "destination", "description": "Target root folder", "required": true}]},
            ]})),
            "prompts/get" => {
                let name = params["name"].as_str().unwrap_or("");
                let a = &params["arguments"];
                let text = match name {
                    "dj_set" => Some(format!(
                        "Act as a DJ using my local RustyAmp library. Mood/activity: \"{}\". Target length: about {} minutes. \
                         Use library_stats and library_browse (genres, artists) to understand what I have, library_search to pick tracks, \
                         then queue_add with replace=true and play_now=true. Pick a fitting visualization preset and EQ preset too. \
                         Finish with a short track list.",
                        a["mood"].as_str().unwrap_or("anything good"),
                        a["minutes"].as_str().unwrap_or("60")
                    )),
                    "clean_library" => Some(
                        "Audit my RustyAmp library: call library_stats, library_missing_metadata and library_duplicates. \
                         Summarize the problems, propose concrete tag fixes (inferring from file paths/folder names where obvious), \
                         and ask me before applying changes with library_update_tags / library_bulk_update_tags."
                            .to_string(),
                    ),
                    "organize_library" => Some(format!(
                        "Plan reorganizing my RustyAmp library into \"{}\" using library_organize with dry_run=true. \
                         Show me a sample of the planned moves and any collisions or 'Unknown' folders, suggest tag fixes first if needed, \
                         and only run with dry_run=false after I confirm.",
                        a["destination"].as_str().unwrap_or("~/Music/Organized")
                    )),
                    _ => None,
                };
                match text {
                    Some(t) => Ok(json!({"messages": [{"role": "user", "content": {"type": "text", "text": t}}]})),
                    None => Err((-32602, format!("unknown prompt '{name}'"))),
                }
            }
            "logging/setLevel" => Ok(json!({})),
            "completion/complete" => Ok(json!({"completion": {"values": [], "hasMore": false}})),
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
        })
    }

    fn read_resource(&mut self, uri: &str) -> Result<Value> {
        if uri == "rustyamp://player/status" {
            return control::call("status", json!({})).or_else(|_| Ok(json!({"running": false})));
        }
        if uri == "rustyamp://player/queue" {
            return control::call("queue_get", json!({"limit": 2000})).or_else(|_| Ok(json!({"running": false})));
        }
        let lib = self.lib()?;
        if uri == "rustyamp://library/stats" {
            return Ok(lib.stats());
        }
        if uri == "rustyamp://library/artists" {
            return Ok(json!(lib.artists(None).into_iter().map(|(a, c)| json!({"artist": a, "tracks": c})).collect::<Vec<_>>()));
        }
        if uri == "rustyamp://library/genres" {
            return Ok(json!(lib.genres().into_iter().map(|(g, c)| json!({"genre": g, "tracks": c})).collect::<Vec<_>>()));
        }
        if let Some(id) = uri.strip_prefix("rustyamp://library/track/") {
            let id: i64 = id.parse()?;
            return lib.track(id).map(|t| json!(t)).ok_or_else(|| anyhow!("no track {id}"));
        }
        if let Some(rest) = uri.strip_prefix("rustyamp://library/artist/") {
            if let Some(name) = rest.strip_suffix("/albums") {
                let name = percent_decode(name);
                return Ok(json!(lib.albums(Some(&name))));
            }
        }
        Err(anyhow!("unknown resource {uri}"))
    }

    fn ids_to_paths(&mut self, ids: &Value) -> Result<Vec<String>> {
        let ids: Vec<i64> = ids.as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default();
        let lib = self.lib()?;
        let tracks = lib.tracks_by_ids(&ids);
        if tracks.len() != ids.len() {
            let found: std::collections::HashSet<i64> = tracks.iter().map(|t| t.id).collect();
            let missing: Vec<i64> = ids.iter().filter(|i| !found.contains(i)).cloned().collect();
            return Err(anyhow!("unknown track ids: {missing:?}"));
        }
        Ok(tracks.into_iter().map(|t| t.path).collect())
    }

    fn call_tool(&mut self, name: &str, args: &Value) -> Result<Value> {
        match name {
            "player_status" => match control::call("status", json!({})) {
                Ok(v) => Ok(v),
                Err(_) => Ok(json!({"running": false, "note": "The player is not open. Any playback tool will launch it."})),
            },
            "player_control" => {
                let action = args["action"].as_str().ok_or_else(|| anyhow!("missing action"))?;
                player(action, json!({}))
            }
            "player_seek" => player("seek", args.clone()),
            "player_volume" => player("volume", args.clone()),
            "player_mode" => player("mode", args.clone()),
            "equalizer" => player("eq", args.clone()),
            "visualization" => player("viz", args.clone()),
            "player_show" => player("show", args.clone()),
            "queue_get" => player("queue_get", args.clone()),
            "queue_add" => {
                let mut paths: Vec<String> = Vec::new();
                if args.get("track_ids").is_some() {
                    paths.extend(self.ids_to_paths(&args["track_ids"])?);
                }
                if let Some(p) = args["paths"].as_array() {
                    for s in p.iter().filter_map(|x| x.as_str()) {
                        paths.push(expand_tilde(s));
                    }
                }
                if paths.is_empty() {
                    return Err(anyhow!("give track_ids and/or paths"));
                }
                player(
                    "queue_add",
                    json!({"paths": paths, "replace": args["replace"], "next": args["next"], "play_now": args["play_now"]}),
                )
            }
            "queue_from_library" => {
                let mut q = query_from(args);
                if args["limit"].is_null() {
                    q.limit = Some(500);
                }
                let mut tracks = self.lib()?.search(&q)?;
                if tracks.is_empty() {
                    return Err(anyhow!("no tracks match that query"));
                }
                if args["shuffle"].as_bool().unwrap_or(false) {
                    crate::util::Rng::new().shuffle(&mut tracks);
                }
                let paths: Vec<String> = tracks.iter().map(|t| t.path.clone()).collect();
                let res = player(
                    "queue_add",
                    json!({
                        "paths": paths,
                        "replace": args["replace"].as_bool().unwrap_or(true),
                        "play_now": args["play_now"].as_bool().unwrap_or(true),
                    }),
                )?;
                Ok(json!({"queued": tracks.len(), "first": tracks.first().map(compact_track), "player": res}))
            }
            "queue_play_index" => player("play", json!({"index": args["index"]})),
            "queue_remove" => player("queue_remove", args.clone()),
            "queue_move" => player("queue_move", args.clone()),
            "queue_arrange" => match args["action"].as_str() {
                Some("clear") => player("queue_clear", json!({})),
                Some("shuffle") => player("queue_shuffle", json!({})),
                Some("sort") => player("queue_sort", json!({"by": args["by"]})),
                _ => Err(anyhow!("action must be clear, shuffle or sort")),
            },
            "library_search" => {
                let q = query_from(args);
                let tracks = self.lib()?.search(&q)?;
                Ok(json!({"count": tracks.len(), "tracks": tracks.iter().map(compact_track).collect::<Vec<_>>()}))
            }
            "library_browse" => {
                let lib = self.lib()?;
                match args["level"].as_str() {
                    Some("artists") => Ok(json!(lib
                        .artists(args["genre"].as_str())
                        .into_iter()
                        .map(|(a, c)| json!({"artist": a, "tracks": c}))
                        .collect::<Vec<_>>())),
                    Some("albums") => Ok(json!(lib.albums(args["artist"].as_str()))),
                    Some("genres") => Ok(json!(lib.genres().into_iter().map(|(g, c)| json!({"genre": g, "tracks": c})).collect::<Vec<_>>())),
                    _ => Err(anyhow!("level must be artists, albums or genres")),
                }
            }
            "library_track" => {
                let id = args["id"].as_i64().ok_or_else(|| anyhow!("missing id"))?;
                self.lib()?.track(id).map(|t| json!(t)).ok_or_else(|| anyhow!("no track with id {id}"))
            }
            "library_stats" => Ok(self.lib()?.stats()),
            "library_folders" => {
                let lib = self.lib()?;
                match args["action"].as_str() {
                    Some("list") => Ok(json!({"folders": lib.folders()})),
                    Some("add") => {
                        let p = args["path"].as_str().ok_or_else(|| anyhow!("missing path"))?;
                        let added = lib.add_folder(&PathBuf::from(expand_tilde(p)))?;
                        Ok(json!({"added": added, "folders": lib.folders(), "hint": "run library_scan to import its files"}))
                    }
                    Some("remove") => {
                        let p = args["path"].as_str().ok_or_else(|| anyhow!("missing path"))?;
                        let n = lib.remove_folder(&expand_tilde(p), args["forget_tracks"].as_bool().unwrap_or(false))?;
                        notify_library_changed();
                        Ok(json!({"removed_tracks": n, "folders": lib.folders()}))
                    }
                    _ => Err(anyhow!("action must be list, add or remove")),
                }
            }
            "library_scan" => {
                let lib = self.lib()?;
                let mut roots: Vec<PathBuf> = Vec::new();
                if let Some(p) = args["path"].as_str() {
                    let added = lib.add_folder(&PathBuf::from(expand_tilde(p)))?;
                    roots.push(PathBuf::from(added));
                }
                if !args["only_path"].as_bool().unwrap_or(false) || roots.is_empty() {
                    roots = lib.folders().into_iter().map(PathBuf::from).collect();
                }
                if roots.is_empty() {
                    return Err(anyhow!("no library folders yet; pass 'path' to add one"));
                }
                let report = lib.scan(&roots, &mut |_, _| {})?;
                notify_library_changed();
                let mut v = json!(report);
                if let Some(errs) = v["errors"].as_array_mut() {
                    errs.truncate(20);
                }
                v["stats"] = lib.stats();
                Ok(v)
            }
            "library_update_tags" => {
                let id = args["id"].as_i64().ok_or_else(|| anyhow!("missing id"))?;
                let u: TagUpdate = serde_json::from_value(strip(args, &["id"]))?;
                let t = self.lib()?.update_tags(id, &u)?;
                notify_library_changed();
                Ok(compact_track(&t))
            }
            "library_bulk_update_tags" => {
                let ids: Vec<i64> = args["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect()).unwrap_or_default();
                let u: TagUpdate = serde_json::from_value(strip(args, &["ids"]))?;
                let lib = self.lib()?;
                let mut ok = 0;
                let mut errors = Vec::new();
                for id in ids {
                    match lib.update_tags(id, &u) {
                        Ok(_) => ok += 1,
                        Err(e) => errors.push(format!("{id}: {e}")),
                    }
                }
                notify_library_changed();
                Ok(json!({"updated": ok, "errors": errors}))
            }
            "library_rate" => {
                let id = args["id"].as_i64().ok_or_else(|| anyhow!("missing id"))?;
                let r = args["rating"].as_i64().ok_or_else(|| anyhow!("missing rating"))?;
                self.lib()?.set_rating(id, r)?;
                notify_library_changed();
                Ok(json!({"id": id, "rating": r.clamp(0, 5)}))
            }
            "library_organize" => {
                let dest = PathBuf::from(expand_tilde(args["destination"].as_str().ok_or_else(|| anyhow!("missing destination"))?));
                let pattern = args["pattern"].as_str().unwrap_or(DEFAULT_PATTERN).to_string();
                let copy = args["mode"].as_str() == Some("copy");
                let dry = args["dry_run"].as_bool().unwrap_or(true);
                let ids: Option<Vec<i64>> = args["track_ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_i64()).collect());
                let items = self.lib()?.organize(&dest, &pattern, copy, dry, ids.as_deref())?;
                let limit = args["preview_limit"].as_u64().unwrap_or(100) as usize;
                let mut counts = std::collections::BTreeMap::<String, usize>::new();
                for i in &items {
                    let key = if i.status.starts_with("error") { "error".to_string() } else { i.status.clone() };
                    *counts.entry(key).or_default() += 1;
                }
                if !dry {
                    notify_library_changed();
                }
                Ok(json!({
                    "dry_run": dry, "mode": if copy { "copy" } else { "move" }, "pattern": pattern,
                    "summary": counts, "total": items.len(),
                    "items": items.iter().filter(|i| i.status != "unchanged").take(limit).collect::<Vec<_>>(),
                    "errors": items.iter().filter(|i| i.status.starts_with("error")).take(50).collect::<Vec<_>>(),
                }))
            }
            "library_duplicates" => {
                let limit = args["limit"].as_u64().unwrap_or(100) as usize;
                let groups = self.lib()?.duplicates()?;
                Ok(json!({
                    "groups": groups.len(),
                    "duplicates": groups.iter().take(limit).map(|g| g.iter().map(compact_track).collect::<Vec<_>>()).collect::<Vec<_>>(),
                }))
            }
            "library_missing_metadata" => {
                let limit = args["limit"].as_i64().unwrap_or(100);
                let t = self.lib()?.missing_metadata(limit)?;
                Ok(json!({"count": t.len(), "tracks": t.iter().map(compact_track).collect::<Vec<_>>()}))
            }
            "library_cleanup" => {
                let n = self.lib()?.remove_missing()?;
                notify_library_changed();
                Ok(json!({"removed": n}))
            }
            "tv_discover" => {
                let ips: Vec<String> = args["ips"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                let d = crate::tv::discover(&ips);
                Ok(json!({"devices": d}))
            }
            "tv_channels" => {
                let q = args["query"].as_str().unwrap_or("").to_lowercase();
                let chans: Vec<_> = crate::tv::all_channels()?
                    .into_iter()
                    .filter(|c| q.is_empty() || c.name.to_lowercase().contains(&q) || c.number.starts_with(&q))
                    .filter(|c| !args["favorites"].as_bool().unwrap_or(false) || c.favorite)
                    .filter(|c| !args["hd"].as_bool().unwrap_or(false) || c.hd)
                    .collect();
                Ok(json!({"count": chans.len(), "channels": chans.iter().map(|c| json!({"number": c.number, "name": c.name, "hd": c.hd, "favorite": c.favorite})).collect::<Vec<_>>()}))
            }
            "tv_watch" => {
                let q = args["channel"].as_str().ok_or_else(|| anyhow!("missing channel"))?;
                let chans = crate::tv::all_channels()?;
                let c = crate::tv::find_channel(&chans, q).ok_or_else(|| anyhow!("no channel matching '{q}'"))?.clone();
                player("play_url", json!({"url": c.url, "title": c.title(), "video": true}))?;
                Ok(json!({"watching": {"number": c.number, "name": c.name}}))
            }
            "net_discover" => {
                let (servers, shares) = std::thread::scope(|sc| {
                    let a = sc.spawn(|| crate::dlna::discover(std::time::Duration::from_millis(2500)));
                    let b = sc.spawn(|| crate::dlna::discover_shares(std::time::Duration::from_millis(2500)));
                    (a.join().unwrap_or_default(), b.join().unwrap_or_default())
                });
                Ok(json!({
                    "media_servers": servers.iter().map(|s| json!({"name": s.name, "id": s.id, "manufacturer": s.manufacturer, "model": s.model})).collect::<Vec<_>>(),
                    "file_shares": shares,
                    "note": "Browse media servers with net_browse. File shares must be mounted by the OS before their folders can be added with library_folders or library_scan."
                }))
            }
            "net_browse" => {
                let server = crate::dlna::find_server(args["server"].as_str().ok_or_else(|| anyhow!("missing server"))?)?;
                let id = args["id"].as_str().unwrap_or("0");
                let limit = args["limit"].as_u64().unwrap_or(500).clamp(1, 5000) as usize;
                let q = args["query"].as_str().unwrap_or("").to_lowercase();
                let items: Vec<_> = crate::dlna::browse(&server, id, 5000)?
                    .into_iter()
                    .filter(|i| q.is_empty() || [&i.title, &i.artist, &i.album].iter().any(|t| t.to_lowercase().contains(&q)))
                    .take(limit)
                    .collect();
                Ok(json!({"server": server.name, "folder": id, "count": items.len(), "entries": items}))
            }
            "net_play" => {
                let server = crate::dlna::find_server(args["server"].as_str().ok_or_else(|| anyhow!("missing server"))?)?;
                let id = args["id"].as_str().ok_or_else(|| anyhow!("missing id"))?;
                let obj = crate::dlna::metadata(&server, id)?;
                let items = if obj.kind == crate::dlna::Kind::Folder { crate::dlna::collect(&server, id, 4, 5000)? } else { vec![obj] };
                player("net_add", json!({"items": items, "replace": args["replace"].as_bool().unwrap_or(false), "play": args["play"].as_bool().unwrap_or(true)}))
            }
            "stream_play" => player("play_url", args.clone()),
            "web_remote" => player("remote", args.clone()),
            "skin" => {
                let mut name = args.get("name").and_then(|v| v.as_str()).map(|s| s.to_string());
                if let Some(u) = args.get("install_url").and_then(|v| v.as_str()) {
                    name = Some(crate::skin::install_url(u)?);
                } else if let Some(p) = args.get("install_path").and_then(|v| v.as_str()) {
                    name = Some(crate::skin::install_file(std::path::Path::new(p))?);
                }
                match name {
                    Some(n) => player("skin", json!({"name": n})),
                    None => match control::call("skin", json!({})) {
                        Ok(v) => Ok(v),
                        Err(_) => Ok(json!({"skins": crate::skin::list().iter().map(|e| e.name.clone()).collect::<Vec<_>>(), "note": "player not running"})),
                    },
                }
            }
            "playlist_list" => Ok(json!({"playlists": self.lib()?.playlists()})),
            "playlist_save" => {
                let name = args["name"].as_str().ok_or_else(|| anyhow!("missing name"))?.to_string();
                let paths: Vec<PathBuf> = if args.get("track_ids").map(|v| !v.is_null()).unwrap_or(false) {
                    self.ids_to_paths(&args["track_ids"])?.into_iter().map(PathBuf::from).collect()
                } else {
                    let q = control::call("queue_get", json!({"limit": 100000}))?;
                    q["items"].as_array().map(|a| a.iter().filter_map(|i| i["path"].as_str()).map(PathBuf::from).collect()).unwrap_or_default()
                };
                if paths.is_empty() {
                    return Err(anyhow!("nothing to save"));
                }
                self.lib()?.save_playlist(&name, &paths)?;
                Ok(json!({"saved": name, "items": paths.len()}))
            }
            "playlist_load" => {
                let name = args["name"].as_str().ok_or_else(|| anyhow!("missing name"))?;
                let paths = self.lib()?.load_playlist(name)?;
                player(
                    "queue_add",
                    json!({
                        "paths": paths,
                        "replace": args["replace"].as_bool().unwrap_or(true),
                        "play_now": args["play_now"].as_bool().unwrap_or(true),
                    }),
                )
            }
            "playlist_delete" => {
                let name = args["name"].as_str().ok_or_else(|| anyhow!("missing name"))?;
                self.lib()?.delete_playlist(name)?;
                Ok(json!({"deleted": name}))
            }
            "playlist_export_m3u" => {
                let out = PathBuf::from(expand_tilde(args["path"].as_str().ok_or_else(|| anyhow!("missing path"))?));
                let paths: Vec<PathBuf> = match args["name"].as_str() {
                    Some(n) => self.lib()?.load_playlist(n)?,
                    None => {
                        let q = control::call("queue_get", json!({"limit": 100000}))?;
                        q["items"].as_array().map(|a| a.iter().filter_map(|i| i["path"].as_str()).map(PathBuf::from).collect()).unwrap_or_default()
                    }
                };
                let lib = self.lib()?;
                let entries: Vec<_> = paths.iter().map(|p| crate::playlist::entry_for(p, Some(lib))).collect();
                crate::playlist::save_m3u(&out, &entries)?;
                Ok(json!({"written": out, "items": entries.len()}))
            }
            other => Err(anyhow!("unknown tool '{other}'")),
        }
    }
}

fn strip(v: &Value, keys: &[&str]) -> Value {
    let mut v = v.clone();
    if let Some(o) = v.as_object_mut() {
        for k in keys {
            o.remove(*k);
        }
    }
    v
}

fn expand_tilde(p: &str) -> String {
    if let Some(rest) = p.strip_prefix("~/") {
        if let Some(home) = dirs::home_dir() {
            return home.join(rest).to_string_lossy().to_string();
        }
    }
    p.to_string()
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).to_string()
}
