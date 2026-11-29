//! HOI4 music & SFX audio manager.
//!
//! Zero external crates: parses the shipped Clausewitz music definitions
//! (`music/*.asset`, `music/*/*.asset`, `music/*songs*.txt`, `music/*/*.txt`),
//! localised track titles (`localisation/english/*music*_l_english.yml`), and
//! SFX definitions (`sound/*.asset`), and drives non-blocking background
//! playback via native platform tools (`afplay` on macOS, `ffplay` fallback).
//!
//! All spawned child processes are tracked and reaped, and [`Drop`] kills any
//! running playback so no orphan audio survives process exit.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Minimum interval between repeated plays of the same SFX name.
const SFX_DEBOUNCE: Duration = Duration::from_millis(60);
/// Maximum concurrent one-shot SFX child processes.
const MAX_CONCURRENT_SFX: usize = 8;

/// One playable soundtrack entry resolved from `music/*.asset`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongEntry {
    /// Internal asset key (e.g. `"maintheme"`, `"general_peace_1"`).
    pub name: String,
    /// Full path to the audio file on disk (e.g. `…/music/hoi4mainthemeallies.ogg`).
    pub file: PathBuf,
    /// Display title from localisation or humanized from `name`.
    pub title: String,
}

/// Resolved map of HOI4 SFX names (`click_ok`, `declare_war`, …) to audio files.
#[derive(Debug, Clone, Default)]
pub struct SfxCatalog {
    pub sounds: HashMap<String, PathBuf>,
}

impl SfxCatalog {
    /// Load all `sound/*.asset` definitions relative to `game_dir/sound`.
    pub fn load(game_dir: &Path) -> Self {
        let sound_dir = game_dir.join("sound");
        if !sound_dir.is_dir() {
            return Self::default();
        }
        parse_sfx_dir(&sound_dir)
    }

    /// Look up a sound effect file path by logical name.
    #[allow(dead_code)]
    pub fn get(&self, name: &str) -> Option<&PathBuf> {
        self.sounds.get(name)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AudioBackend {
    /// macOS built-in `/usr/bin/afplay` (supports `.wav`, `.mp3`, `.aac`, `.caf`,
    /// and `.ogg` on modern macOS CoreAudio).
    Afplay,
    /// `ffplay -nodisp -autoexit -loglevel quiet` fallback.
    Ffplay,
    /// No supported playback binary detected; engine stays silent without panicking.
    None,
}

/// Non-blocking, panic-free HOI4 music playlist & SFX manager.
pub struct AudioEngine {
    playlist: Vec<SongEntry>,
    current_index: usize,
    sfx: SfxCatalog,
    volume: f32,
    playing: bool,
    music_child: Option<Child>,
    sfx_children: Vec<Child>,
    last_sfx_played: HashMap<String, Instant>,
    afplay_path: Option<PathBuf>,
    ffplay_path: Option<PathBuf>,
}

impl AudioEngine {
    /// Parse `music/` and `sound/` from `game_dir`. Missing or unreadable
    /// directories yield an empty, silent engine rather than panicking.
    pub fn load(game_dir: &Path) -> Self {
        let playlist = load_music_playlist(game_dir);
        let sfx = SfxCatalog::load(game_dir);
        let (afplay_path, ffplay_path) = detect_backends();
        Self {
            playlist,
            current_index: 0,
            sfx,
            volume: 0.65,
            playing: false,
            music_child: None,
            sfx_children: Vec::new(),
            last_sfx_played: HashMap::new(),
            afplay_path,
            ffplay_path,
        }
    }

    /// Start (or resume from the current track) playlist playback.
    pub fn play_music(&mut self) {
        if self.playlist.is_empty() {
            self.playing = false;
            return;
        }
        if self.playing && self.is_music_child_alive() {
            return;
        }
        self.stop_music_child();
        let path = self.playlist[self.current_index].file.clone();
        if let Some(child) = self.spawn_file(&path, self.volume) {
            self.music_child = Some(child);
            self.playing = true;
        } else {
            self.playing = false;
        }
    }

    /// Stop the currently playing music track.
    pub fn pause_music(&mut self) {
        self.stop_music_child();
        self.playing = false;
    }

    /// Toggle music playback between playing and paused.
    pub fn toggle_music(&mut self) {
        if self.is_playing() {
            self.pause_music();
        } else {
            self.play_music();
        }
    }

    /// Advance to the next track in the playlist; starts playing it if music
    /// was active, otherwise updates the selected track while staying paused.
    pub fn next_track(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        let was_playing = self.playing;
        self.stop_music_child();
        self.current_index = (self.current_index + 1) % self.playlist.len();
        if was_playing {
            let path = self.playlist[self.current_index].file.clone();
            if let Some(child) = self.spawn_file(&path, self.volume) {
                self.music_child = Some(child);
                self.playing = true;
            } else {
                self.playing = false;
            }
        }
    }

    /// Display title of the currently selected track, or `""` when empty.
    #[allow(dead_code)]
    pub fn current_track_name(&self) -> &str {
        self.playlist
            .get(self.current_index)
            .map(|s| s.title.as_str())
            .unwrap_or("")
    }

    /// Whether music playback is currently active.
    #[allow(dead_code)]
    pub fn is_playing(&self) -> bool {
        self.playing
    }

    /// Set master volume clamped to `0.0..=1.0`.
    #[allow(dead_code)]
    pub fn set_volume(&mut self, volume: f32) {
        let v = if volume.is_nan() { 0.0 } else { volume.clamp(0.0, 1.0) };
        self.volume = v;
    }

    /// Current master volume in `0.0..=1.0`.
    #[allow(dead_code)]
    pub fn volume(&self) -> f32 {
        self.volume
    }

    /// All loaded playlist entries.
    #[allow(dead_code)]
    pub fn playlist(&self) -> &[SongEntry] {
        &self.playlist
    }

    /// Loaded sound-effect catalog.
    #[allow(dead_code)]
    pub fn sfx(&self) -> &SfxCatalog {
        &self.sfx
    }

    /// Play a named UI or gameplay sound effect without blocking.
    ///
    /// Unknown names, unsupported formats, missing binaries, and calls within
    /// the debounce window are silently ignored.
    pub fn play_sfx(&mut self, sound_name: &str) {
        self.reap_finished_sfx();
        let Some(path) = self.sfx.sounds.get(sound_name).cloned() else {
            return;
        };
        let now = Instant::now();
        if let Some(&prev) = self.last_sfx_played.get(sound_name) {
            if now.saturating_duration_since(prev) < SFX_DEBOUNCE {
                return;
            }
        }
        if self.sfx_children.len() >= MAX_CONCURRENT_SFX {
            return;
        }
        self.last_sfx_played.insert(sound_name.to_string(), now);
        if let Some(child) = self.spawn_file(&path, self.volume) {
            self.sfx_children.push(child);
        }
    }

    /// Poll whether the current music track has finished and, if so, advance
    /// automatically to the next track.
    pub fn poll_next_track(&mut self) {
        self.reap_finished_sfx();
        if !self.playing || self.playlist.is_empty() {
            return;
        }
        let finished_ok = match self.music_child.as_mut() {
            Some(child) => match child.try_wait() {
                Ok(Some(status)) => {
                    self.music_child = None;
                    Some(status.success())
                }
                Ok(None) => None,
                Err(_) => {
                    self.music_child = None;
                    Some(false)
                }
            },
            None => Some(false),
        };
        match finished_ok {
            Some(true) => {
                self.current_index = (self.current_index + 1) % self.playlist.len();
                let path = self.playlist[self.current_index].file.clone();
                if let Some(child) = self.spawn_file(&path, self.volume) {
                    self.music_child = Some(child);
                } else {
                    self.playing = false;
                }
            }
            Some(false) => {
                // Subprocess failed (e.g. unsupported codec); don't spin-loop.
                self.playing = false;
            }
            None => {}
        }
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        self.stop_music_child();
        for mut child in self.sfx_children.drain(..) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl AudioEngine {
    fn is_music_child_alive(&mut self) -> bool {
        match self.music_child.as_mut() {
            Some(child) => matches!(child.try_wait(), Ok(None)),
            None => false,
        }
    }

    fn stop_music_child(&mut self) {
        if let Some(mut child) = self.music_child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn reap_finished_sfx(&mut self) {
        self.sfx_children
            .retain_mut(|child| matches!(child.try_wait(), Ok(None)));
    }

    fn spawn_file(&self, path: &Path, volume: f32) -> Option<Child> {
        if !path.is_file() {
            return None;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        match choose_backend(&ext, self.afplay_path.as_deref(), self.ffplay_path.as_deref()) {
            AudioBackend::Afplay => {
                let bin = self.afplay_path.as_ref()?;
                let vol_arg = format!("{:.3}", volume.clamp(0.0, 1.0));
                Command::new(bin)
                    .arg("-v")
                    .arg(vol_arg)
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
            }
            AudioBackend::Ffplay => {
                let bin = self.ffplay_path.as_ref()?;
                let vol_pct = (volume.clamp(0.0, 1.0) * 100.0).round() as u32;
                Command::new(bin)
                    .args([
                        "-nodisp",
                        "-autoexit",
                        "-loglevel",
                        "quiet",
                        "-volume",
                    ])
                    .arg(vol_pct.to_string())
                    .arg(path)
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .ok()
            }
            AudioBackend::None => None,
        }
    }
}

fn choose_backend(
    ext: &str,
    afplay: Option<&Path>,
    ffplay: Option<&Path>,
) -> AudioBackend {
    let afplay_native = matches!(
        ext,
        "wav" | "mp3" | "aac" | "caf" | "aiff" | "aif" | "m4a" | "flac" | "ogg"
    );
    if cfg!(target_os = "macos") && afplay_native && afplay.is_some() {
        return AudioBackend::Afplay;
    }
    if ffplay.is_some()
        && matches!(
            ext,
            "ogg" | "wav" | "mp3" | "aac" | "caf" | "aiff" | "aif" | "m4a" | "flac"
        )
    {
        return AudioBackend::Ffplay;
    }
    AudioBackend::None
}

fn detect_backends() -> (Option<PathBuf>, Option<PathBuf>) {
    let afplay = if cfg!(target_os = "macos") {
        let p = PathBuf::from("/usr/bin/afplay");
        if p.is_file() {
            Some(p)
        } else {
            find_in_path("afplay")
        }
    } else {
        None
    };
    let ffplay = find_in_path("ffplay").or_else(|| {
        ["/opt/homebrew/bin/ffplay", "/usr/local/bin/ffplay"]
            .iter()
            .map(PathBuf::from)
            .find(|p| p.is_file())
    });
    (afplay, ffplay)
}

fn find_in_path(exe: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let cand = dir.join(exe);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Paradox .asset & songs.txt parsing (zero external dependencies)
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum Tok {
    Word(String),
    Eq,
    LBrace,
    RBrace,
}

fn tokenize_pdx(text: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    // Strip UTF-8 BOM if present.
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        i = 3;
    }
    while i < bytes.len() {
        match bytes[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'#' => {
                while i < bytes.len() && bytes[i] != b'\n' {
                    i += 1;
                }
            }
            b'=' => {
                out.push(Tok::Eq);
                i += 1;
            }
            b'{' => {
                out.push(Tok::LBrace);
                i += 1;
            }
            b'}' => {
                out.push(Tok::RBrace);
                i += 1;
            }
            b'"' => {
                i += 1;
                let start = i;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += 1;
                }
                let s = String::from_utf8_lossy(&bytes[start..i]).into_owned();
                out.push(Tok::Word(s));
                if i < bytes.len() {
                    i += 1;
                }
            }
            _ => {
                let start = i;
                while i < bytes.len()
                    && !matches!(
                        bytes[i],
                        b' ' | b'\t' | b'\r' | b'\n' | b'=' | b'{' | b'}' | b'#' | b'"'
                    )
                {
                    i += 1;
                }
                let s = String::from_utf8_lossy(&bytes[start..i]).into_owned();
                out.push(Tok::Word(s));
            }
        }
    }
    out
}

/// Consume tokens starting just after an opening `{` until its matching `}`.
/// Returns the slice of tokens strictly inside the block and the next index.
fn take_block(toks: &[Tok], mut idx: usize) -> (&[Tok], usize) {
    let start = idx;
    let mut depth = 1usize;
    while idx < toks.len() && depth > 0 {
        match toks[idx] {
            Tok::LBrace => depth += 1,
            Tok::RBrace => depth -= 1,
            _ => {}
        }
        idx += 1;
    }
    let end = if depth == 0 { idx - 1 } else { idx };
    (&toks[start..end], idx)
}

/// Extract top-level `key = value` scalar pairs inside a block (ignoring nested
/// `{ ... }` sub-blocks).
fn parse_flat_kv(block: &[Tok]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < block.len() {
        if let Tok::Word(key) = &block[i] {
            if block.get(i + 1) == Some(&Tok::Eq) {
                match block.get(i + 2) {
                    Some(Tok::Word(val)) => {
                        out.push((key.to_ascii_lowercase(), val.clone()));
                        i += 3;
                        continue;
                    }
                    Some(Tok::LBrace) => {
                        let (_, next) = take_block(block, i + 3);
                        i = next;
                        continue;
                    }
                    _ => {}
                }
            }
        }
        i += 1;
    }
    out
}

fn collect_sorted_files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.eq_ignore_ascii_case(ext))
                    .unwrap_or(false)
        })
        .collect();
    files.sort();
    files
}

fn load_music_playlist(game_dir: &Path) -> Vec<SongEntry> {
    let music_root = game_dir.join("music");
    if !music_root.is_dir() {
        return Vec::new();
    }

    // Collect music root plus immediate subdirectories (e.g. music/hoi2, music/hoi3).
    let mut dirs = vec![music_root.clone()];
    if let Ok(rd) = std::fs::read_dir(&music_root) {
        let mut subdirs: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        subdirs.sort();
        dirs.extend(subdirs);
    }

    let titles = parse_music_titles(game_dir);
    let mut assets: HashMap<String, PathBuf> = HashMap::new();
    let mut asset_order: Vec<String> = Vec::new();
    let mut song_order: Vec<String> = Vec::new();

    for dir in &dirs {
        for asset_path in collect_sorted_files(dir, "asset") {
            let Ok(text) = std::fs::read_to_string(&asset_path) else {
                continue;
            };
            parse_music_asset_text(&text, dir, &mut assets, &mut asset_order);
        }
        for txt_path in collect_sorted_files(dir, "txt") {
            let Ok(text) = std::fs::read_to_string(&txt_path) else {
                continue;
            };
            parse_songs_txt_text(&text, &mut song_order);
        }
    }

    let mut seen: HashSet<String> = HashSet::new();
    let mut playlist = Vec::new();

    for name in song_order.into_iter().chain(asset_order.into_iter()) {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some(file) = assets.get(&name) else {
            continue;
        };
        if !file.is_file() {
            continue;
        }
        let title = titles
            .get(&name)
            .cloned()
            .unwrap_or_else(|| humanize_title(&name));
        playlist.push(SongEntry {
            name,
            file: file.clone(),
            title,
        });
    }

    playlist
}

fn parse_music_asset_text(
    text: &str,
    base_dir: &Path,
    assets: &mut HashMap<String, PathBuf>,
    order: &mut Vec<String>,
) {
    let toks = tokenize_pdx(text);
    let mut i = 0;
    while i < toks.len() {
        if let Tok::Word(k) = &toks[i] {
            if k.eq_ignore_ascii_case("music")
                && toks.get(i + 1) == Some(&Tok::Eq)
                && toks.get(i + 2) == Some(&Tok::LBrace)
            {
                let (block, next) = take_block(&toks, i + 3);
                let mut name = None;
                let mut file = None;
                for (bk, bv) in parse_flat_kv(block) {
                    if bk == "name" {
                        name = Some(bv);
                    } else if bk == "file" {
                        file = Some(bv);
                    }
                }
                if let (Some(n), Some(f)) = (name, file) {
                    if !n.is_empty() && !f.is_empty() {
                        if !assets.contains_key(&n) {
                            order.push(n.clone());
                        }
                        assets.insert(n, base_dir.join(f));
                    }
                }
                i = next;
                continue;
            }
        }
        i += 1;
    }
}

fn parse_songs_txt_text(text: &str, song_order: &mut Vec<String>) {
    let toks = tokenize_pdx(text);
    let mut i = 0;
    while i < toks.len() {
        if let Tok::Word(k) = &toks[i] {
            if k.eq_ignore_ascii_case("music")
                && toks.get(i + 1) == Some(&Tok::Eq)
                && toks.get(i + 2) == Some(&Tok::LBrace)
            {
                let (block, next) = take_block(&toks, i + 3);
                for (bk, bv) in parse_flat_kv(block) {
                    if bk == "song" && !bv.is_empty() {
                        song_order.push(bv);
                    }
                }
                i = next;
                continue;
            }
        }
        i += 1;
    }
}

fn parse_music_titles(game_dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let loc_dir = game_dir.join("localisation").join("english");
    for path in collect_sorted_files(&loc_dir, "yml") {
        let fname = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !fname.contains("music") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for raw in text.lines() {
            let line = raw.trim().trim_start_matches('\u{feff}');
            if line.is_empty() || line.starts_with('#') || line.starts_with("l_english") {
                continue;
            }
            let Some((key_part, rest)) = line.split_once(':') else {
                continue;
            };
            let key = key_part.trim();
            if key.is_empty() {
                continue;
            }
            if let Some(q1) = rest.find('"') {
                let after = &rest[q1 + 1..];
                if let Some(q2) = after.rfind('"') {
                    let title = after[..q2].trim();
                    if !title.is_empty() {
                        map.entry(key.to_string()).or_insert_with(|| title.to_string());
                    }
                }
            }
        }
    }
    map
}

fn parse_sfx_dir(sound_dir: &Path) -> SfxCatalog {
    let mut raw_sounds: HashMap<String, PathBuf> = HashMap::new();
    let mut effects: Vec<(String, Vec<String>)> = Vec::new();

    for asset_path in collect_sorted_files(sound_dir, "asset") {
        let Ok(text) = std::fs::read_to_string(&asset_path) else {
            continue;
        };
        parse_sfx_asset_text(&text, sound_dir, &mut raw_sounds, &mut effects);
    }

    // Retain raw sound entries whose target file exists on disk.
    let mut sounds: HashMap<String, PathBuf> = raw_sounds
        .into_iter()
        .filter(|(_, p)| p.is_file())
        .collect();

    // Resolve `soundeffect` logical names via their first existing sound member.
    for (effect_name, refs) in effects {
        if sounds.contains_key(&effect_name) {
            continue;
        }
        for r in refs {
            if let Some(path) = sounds.get(&r).cloned() {
                sounds.insert(effect_name, path);
                break;
            }
        }
    }

    // Register base-name aliases for `_01`-numbered variants (e.g. `peace_conference_01`
    // -> `peace_conference`, `player_declare_war_01` -> `player_declare_war`).
    let aliases: Vec<(String, PathBuf)> = sounds
        .iter()
        .filter_map(|(name, path)| {
            name.strip_suffix("_01")
                .filter(|base| !base.is_empty() && !sounds.contains_key(*base))
                .map(|base| (base.to_string(), path.clone()))
        })
        .collect();
    for (alias, path) in aliases {
        sounds.entry(alias).or_insert(path);
    }

    // Convenience alias: `declare_war` -> `player_declare_war` (or `enemy_declare_war`).
    if !sounds.contains_key("declare_war") {
        if let Some(p) = sounds
            .get("player_declare_war")
            .or_else(|| sounds.get("enemy_declare_war"))
            .cloned()
        {
            sounds.insert("declare_war".to_string(), p);
        }
    }

    SfxCatalog { sounds }
}

fn parse_sfx_asset_text(
    text: &str,
    sound_dir: &Path,
    raw_sounds: &mut HashMap<String, PathBuf>,
    effects: &mut Vec<(String, Vec<String>)>,
) {
    let toks = tokenize_pdx(text);
    let mut i = 0;
    while i < toks.len() {
        if let Tok::Word(k) = &toks[i] {
            if toks.get(i + 1) == Some(&Tok::Eq) && toks.get(i + 2) == Some(&Tok::LBrace) {
                let (block, next) = take_block(&toks, i + 3);
                if k.eq_ignore_ascii_case("sound") {
                    let mut name = None;
                    let mut file = None;
                    for (bk, bv) in parse_flat_kv(block) {
                        if bk == "name" {
                            name = Some(bv);
                        } else if bk == "file" {
                            file = Some(bv);
                        }
                    }
                    if let (Some(n), Some(f)) = (name, file) {
                        if !n.is_empty() && !f.is_empty() {
                            raw_sounds.insert(n, sound_dir.join(f));
                        }
                    }
                } else if k.eq_ignore_ascii_case("soundeffect") {
                    let mut name = None;
                    let mut refs = Vec::new();
                    let mut j = 0;
                    while j < block.len() {
                        if let Tok::Word(bk) = &block[j] {
                            if block.get(j + 1) == Some(&Tok::Eq) {
                                if bk.eq_ignore_ascii_case("name") {
                                    if let Some(Tok::Word(v)) = block.get(j + 2) {
                                        name = Some(v.clone());
                                        j += 3;
                                        continue;
                                    }
                                } else if bk.eq_ignore_ascii_case("sounds")
                                    && block.get(j + 2) == Some(&Tok::LBrace)
                                {
                                    let (sub, sub_next) = take_block(block, j + 3);
                                    for (sk, sv) in parse_flat_kv(sub) {
                                        if sk == "sound" && !sv.is_empty() {
                                            refs.push(sv);
                                        }
                                    }
                                    j = sub_next;
                                    continue;
                                } else if block.get(j + 2) == Some(&Tok::LBrace) {
                                    let (_, sub_next) = take_block(block, j + 3);
                                    j = sub_next;
                                    continue;
                                }
                            }
                        }
                        j += 1;
                    }
                    if let Some(n) = name {
                        if !n.is_empty() && !refs.is_empty() {
                            effects.push((n, refs));
                        }
                    }
                }
                i = next;
                continue;
            }
        }
        i += 1;
    }
}

fn humanize_title(key: &str) -> String {
    key.split('_')
        .filter(|s| !s.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => {
                    let mut s = first.to_uppercase().to_string();
                    s.push_str(chars.as_str());
                    s
                }
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_temp_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "cw_audio_test_{}_{}_{}",
            tag,
            std::process::id(),
            nanos
        ));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn missing_dir_is_graceful_and_silent() {
        let missing = PathBuf::from("/nonexistent/cw_gui_audio_dir_404");
        let mut eng = AudioEngine::load(&missing);
        assert!(eng.playlist().is_empty());
        assert!(eng.sfx().sounds.is_empty());
        assert_eq!(eng.current_track_name(), "");
        assert!(!eng.is_playing());
        eng.play_music();
        assert!(!eng.is_playing());
        eng.next_track();
        eng.toggle_music();
        eng.pause_music();
        eng.play_sfx("click_ok");
        eng.poll_next_track();
    }

    #[test]
    fn volume_clamps_including_nan_and_bounds() {
        let mut eng = AudioEngine::load(Path::new("/nonexistent/cw_gui_vol"));
        eng.set_volume(-0.5);
        assert_eq!(eng.volume(), 0.0);
        eng.set_volume(2.75);
        assert_eq!(eng.volume(), 1.0);
        eng.set_volume(0.42);
        assert!((eng.volume() - 0.42).abs() < 1e-6);
        eng.set_volume(f32::NAN);
        assert_eq!(eng.volume(), 0.0);
    }

    #[test]
    fn synthetic_music_and_sfx_parsing_and_cycling() {
        let root = unique_temp_dir("synth");
        let music_dir = root.join("music");
        let sound_dir = root.join("sound");
        let menu_dir = sound_dir.join("menu");
        let loc_dir = root.join("localisation").join("english");
        std::fs::create_dir_all(&music_dir).unwrap();
        std::fs::create_dir_all(&menu_dir).unwrap();
        std::fs::create_dir_all(&loc_dir).unwrap();

        // Create dummy audio files.
        std::fs::write(music_dir.join("theme.ogg"), b"").unwrap();
        std::fs::write(music_dir.join("march.ogg"), b"").unwrap();
        std::fs::write(music_dir.join("bonus.ogg"), b"").unwrap();
        std::fs::write(menu_dir.join("click_ok.wav"), b"").unwrap();
        std::fs::write(menu_dir.join("war_01.wav"), b"").unwrap();
        std::fs::write(menu_dir.join("peace_01.wav"), b"").unwrap();

        std::fs::write(
            music_dir.join("music.asset"),
            r#"
# Comment
music = {
    name = "bonus_track"
    file = "bonus.ogg"
    volume = 0.65
}
music = {
    name = "maintheme"
    file = "theme.ogg"
}
music = {
    name = "march_song"
    file = "march.ogg"
}
music = {
    name = "missing_file_song"
    file = "does_not_exist.ogg"
}
"#,
        )
        .unwrap();

        std::fs::write(
            music_dir.join("songs.txt"),
            r#"
music_station = "base_music"
music = {
    song = "maintheme"
    chance = { modifier = { factor = 1 } }
}
music = {
    song = "march_song"
}
"#,
        )
        .unwrap();

        std::fs::write(
            loc_dir.join("music_l_english.yml"),
            "l_english:\n maintheme:0 \"Main Theme - Test\"\n",
        )
        .unwrap();

        std::fs::write(
            sound_dir.join("sound.asset"),
            r#"
sound =
{
    name = "click_ok"
    file = "menu/click_ok.wav"
}
sound = {
    name = "player_declare_war_01"
    file = "menu/war_01.wav"
}
sound = {
    name = "peace_conference_01"
    file = "menu/peace_01.wav"
}
"#,
        )
        .unwrap();

        std::fs::write(
            sound_dir.join("soundeffects.asset"),
            r#"
soundeffect = {
    name = "ui_confirm_fx"
    sounds = {
        sound = "click_ok"
    }
}
"#,
        )
        .unwrap();

        let mut eng = AudioEngine::load(&root);
        // Playlist preserves songs.txt order first, then remaining assets, skipping missing file.
        assert_eq!(eng.playlist().len(), 3);
        assert_eq!(eng.playlist()[0].name, "maintheme");
        assert_eq!(eng.playlist()[0].title, "Main Theme - Test");
        assert_eq!(eng.playlist()[1].name, "march_song");
        assert_eq!(eng.playlist()[1].title, "March Song");
        assert_eq!(eng.playlist()[2].name, "bonus_track");
        assert_eq!(eng.playlist()[2].title, "Bonus Track");

        // Track cycling while paused wraps cleanly without spawning processes.
        assert_eq!(eng.current_track_name(), "Main Theme - Test");
        eng.next_track();
        assert_eq!(eng.current_track_name(), "March Song");
        eng.next_track();
        assert_eq!(eng.current_track_name(), "Bonus Track");
        eng.next_track();
        assert_eq!(eng.current_track_name(), "Main Theme - Test");
        assert!(!eng.is_playing());

        // SFX direct entries, soundeffect indirection, _01 base alias, and declare_war alias.
        assert!(eng.sfx().get("click_ok").is_some());
        assert!(eng.sfx().get("ui_confirm_fx").is_some());
        assert!(eng.sfx().get("peace_conference").is_some());
        assert!(eng.sfx().get("player_declare_war").is_some());
        assert!(eng.sfx().get("declare_war").is_some());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn backend_selection_handles_formats_and_fallbacks() {
        let af = PathBuf::from("/usr/bin/afplay");
        let ff = PathBuf::from("/opt/homebrew/bin/ffplay");
        assert_eq!(choose_backend("wav", None, Some(&ff)), AudioBackend::Ffplay);
        assert_eq!(choose_backend("ogg", None, Some(&ff)), AudioBackend::Ffplay);
        assert_eq!(choose_backend("txt", Some(&af), Some(&ff)), AudioBackend::None);
        assert_eq!(choose_backend("wav", None, None), AudioBackend::None);
        if cfg!(target_os = "macos") {
            assert_eq!(choose_backend("wav", Some(&af), None), AudioBackend::Afplay);
            assert_eq!(choose_backend("ogg", Some(&af), None), AudioBackend::Afplay);
        }
    }

    #[test]
    fn real_hoi4_music_and_sfx_resolve() {
        let game_dir = std::env::var("HOI4_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                PathBuf::from("/Volumes/ADATA ELITE SE880/Applications/hoi4.app/Contents/Game")
            });
        if !game_dir.is_dir() {
            return;
        }

        let eng = AudioEngine::load(&game_dir);
        assert!(
            eng.playlist().len() >= 20,
            "expected >= 20 real HOI4 tracks, got {}",
            eng.playlist().len()
        );
        assert_eq!(eng.playlist()[0].name, "maintheme");
        assert_eq!(eng.current_track_name(), "Main Theme - Allies");
        for song in eng.playlist() {
            assert!(
                song.file.is_file(),
                "missing track file: {}",
                song.file.display()
            );
        }

        for required in [
            "click_ok",
            "click_close",
            "ui_menu_over",
            "menu_open_window",
            "declare_war",
            "peace_conference",
        ] {
            let p = eng
                .sfx()
                .get(required)
                .unwrap_or_else(|| panic!("expected real SFX `{required}` to resolve"));
            assert!(p.is_file(), "SFX `{required}` file missing: {}", p.display());
        }
        assert!(
            eng.sfx().sounds.len() >= 500,
            "expected >= 500 resolved SFX entries, got {}",
            eng.sfx().sounds.len()
        );
    }
}



