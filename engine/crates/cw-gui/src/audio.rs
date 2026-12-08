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

// Public mixer/positional API is consumed by tests and future UI wiring.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Minimum interval between repeated plays of the same SFX name.
const SFX_DEBOUNCE: Duration = Duration::from_millis(60);
/// Maximum concurrent one-shot SFX child processes.
const MAX_CONCURRENT_SFX: usize = 8;
/// How long music stays ducked after an alert sound fires.
const ALERT_DUCK: Duration = Duration::from_millis(900);
/// Gain multiplier applied to music while an alert is ducking it.
const ALERT_DUCK_GAIN: f32 = 0.35;

/// Logical mixer channels. `Master` scales every other channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioChannel {
    Master,
    Music,
    Sfx,
    Ui,
    Ambient,
}

impl AudioChannel {
    /// Every channel in stable index order.
    pub const ALL: [AudioChannel; 5] = [
        AudioChannel::Master,
        AudioChannel::Music,
        AudioChannel::Sfx,
        AudioChannel::Ui,
        AudioChannel::Ambient,
    ];

    fn index(self) -> usize {
        match self {
            AudioChannel::Master => 0,
            AudioChannel::Music => 1,
            AudioChannel::Sfx => 2,
            AudioChannel::Ui => 3,
            AudioChannel::Ambient => 4,
        }
    }
}

/// Five-channel volume mixer (master / music / sfx / ui / ambient).
///
/// Every gain is clamped to `0.0..=1.0` (NaN becomes 0.0). The effective gain
/// of a channel is `master * channel`, so muting the master silences all.
#[derive(Debug, Clone, PartialEq)]
pub struct AudioMixer {
    gains: [f32; 5],
}

impl Default for AudioMixer {
    fn default() -> Self {
        Self { gains: [1.0; 5] }
    }
}

impl AudioMixer {
    /// Set one channel's gain, clamped to `0.0..=1.0` (NaN -> 0.0).
    pub fn set(&mut self, channel: AudioChannel, gain: f32) {
        let v = if gain.is_nan() { 0.0 } else { gain.clamp(0.0, 1.0) };
        self.gains[channel.index()] = v;
    }

    /// Raw gain of one channel (before master scaling).
    pub fn get(&self, channel: AudioChannel) -> f32 {
        self.gains[channel.index()]
    }

    /// Gain actually applied for `channel`: `master * channel`.
    pub fn effective(&self, channel: AudioChannel) -> f32 {
        let raw = self.get(channel);
        match channel {
            AudioChannel::Master => raw,
            _ => self.get(AudioChannel::Master) * raw,
        }
    }

    /// Map a shipped HOI4 sound-category name onto a mixer channel.
    pub fn channel_for_category(category: &str) -> AudioChannel {
        match category.to_ascii_lowercase().as_str() {
            "ui" | "interface" => AudioChannel::Ui,
            "atmosphere" | "ambient" | "weather" => AudioChannel::Ambient,
            "music" => AudioChannel::Music,
            // Battle, Effects, nonControllableEntities and unknown categories
            // all route through the general SFX bus.
            _ => AudioChannel::Sfx,
        }
    }
}

/// One `category = { … }` block from `sound/category.asset`.
#[derive(Debug, Clone, PartialEq)]
pub struct SoundCategory {
    /// Category name as shipped (`Effects`, `Battle`, `UI`, …).
    pub name: String,
    /// Mixer bus this category feeds.
    pub channel: AudioChannel,
    /// Logical sound-effect names listed under `soundeffects = { … }`.
    pub effects: Vec<String>,
    /// Compressor `postgain` in dB (0.0 when the category has no compressor).
    pub postgain_db: f32,
}

impl SoundCategory {
    /// Linear gain trim derived from the compressor `postgain` (clamped to
    /// `0.0..=1.0`, since mixer gains never amplify past unity).
    pub fn linear_gain(&self) -> f32 {
        let g = 10.0f32.powf(self.postgain_db / 20.0);
        if g.is_nan() {
            0.0
        } else {
            g.clamp(0.0, 1.0)
        }
    }
}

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
    /// Per-sound `volume = …` trims from `sound/*.asset` (default 1.0).
    pub volumes: HashMap<String, f32>,
    /// Parsed `category = { … }` blocks from `sound/category.asset`.
    pub categories: Vec<SoundCategory>,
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

    /// Per-sound volume trim, defaulting to `1.0` for unlisted sounds.
    pub fn volume_of(&self, name: &str) -> f32 {
        self.volumes
            .get(name)
            .copied()
            .filter(|v| !v.is_nan())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0)
    }

    /// Shipped category that lists `name` in its `soundeffects` block, if any.
    pub fn category_of(&self, name: &str) -> Option<&SoundCategory> {
        self.categories
            .iter()
            .find(|c| c.effects.iter().any(|e| e == name))
    }

    /// Mixer channel a sound routes to (SFX when uncategorized).
    pub fn channel_for(&self, name: &str) -> AudioChannel {
        self.category_of(name)
            .map(|c| c.channel)
            .unwrap_or(AudioChannel::Sfx)
    }

    /// Category gain trim for a sound (`1.0` when uncategorized).
    pub fn category_gain(&self, name: &str) -> f32 {
        self.category_of(name)
            .map(|c| c.linear_gain())
            .unwrap_or(1.0)
    }

    /// Whether a sound is a topbar/sidebar alert (`alert_*_sound`), which
    /// ducks music while it plays.
    pub fn is_alert(&self, name: &str) -> bool {
        name.starts_with("alert_")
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

/// Listener pose used for 3D positional SFX (world is Y-up).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Listener {
    pub position: [f32; 3],
    /// Unit forward vector the listener looks along.
    pub forward: [f32; 3],
    /// Unit up vector (usually world +Y).
    pub up: [f32; 3],
}

impl Listener {
    /// Listener at `position` looking along `forward`, with world +Y up.
    pub fn new(position: [f32; 3], forward: [f32; 3]) -> Self {
        Self {
            position,
            forward: normalize3(forward),
            up: [0.0, 1.0, 0.0],
        }
    }

    /// Right-hand vector = normalize(cross(up, forward)).
    pub fn right(&self) -> [f32; 3] {
        normalize3(cross3(self.up, self.forward))
    }
}

/// Computed gain for a positional one-shot sound.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpatialGain {
    /// Distance from listener to source in world units.
    pub distance: f32,
    /// Pan in `-1.0..=1.0` (negative = left, positive = right).
    pub pan: f32,
    /// Distance attenuation in `0.0..=1.0`.
    pub attenuation: f32,
    /// Equal-power left ear gain (already includes attenuation).
    pub left: f32,
    /// Equal-power right ear gain (already includes attenuation).
    pub right: f32,
}

impl SpatialGain {
    /// Overall mono gain (mean of the two ears); use when the backend has no
    /// pan control (e.g. `afplay`).
    pub fn mono_gain(&self) -> f32 {
        0.5 * (self.left + self.right)
    }
}

/// Positional gain from a source position relative to `listener`.
///
/// * Distance attenuation is linear between `min_distance` (full volume) and
///   `max_distance` (silent), matching HOI4's `falloff = { … }` shape.
/// * Pan projects the normalized source direction onto the listener's right
///   vector, then splits with an equal-power law so a centered source is
///   `sqrt(0.5)` on each ear and a hard-right source is fully right.
pub fn spatial_gain(
    source: [f32; 3],
    listener: Listener,
    min_distance: f32,
    max_distance: f32,
) -> SpatialGain {
    let delta = [
        source[0] - listener.position[0],
        source[1] - listener.position[1],
        source[2] - listener.position[2],
    ];
    let distance = (delta[0] * delta[0] + delta[1] * delta[1] + delta[2] * delta[2]).sqrt();
    let dir = normalize3(delta);
    let right = listener.right();
    let pan = dot3(dir, right).clamp(-1.0, 1.0);

    let min_d = min_distance.max(0.0);
    let max_d = max_distance.max(min_d + 1e-4);
    let attenuation = if distance <= min_d {
        1.0
    } else if distance >= max_d {
        0.0
    } else {
        (max_d - distance) / (max_d - min_d)
    }
    .clamp(0.0, 1.0);

    let angle = (pan + 1.0) * std::f32::consts::FRAC_PI_4;
    let left = angle.cos() * attenuation;
    let right_gain = angle.sin() * attenuation;
    SpatialGain {
        distance,
        pan,
        attenuation,
        left,
        right: right_gain,
    }
}

/// Current phase of a track fade/crossfade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FadePhase {
    Idle,
    FadingOut,
    FadingIn,
}

/// What a [`FadeState::tick`] step asks the engine to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FadeAction {
    /// Fade-out finished: stop the current child and start `pending_track`.
    Swap(usize),
    /// Fade-in finished: the new track is fully up.
    Finished,
}

/// Frame-rate independent fade/crossfade state machine.
///
/// Because the platform players (`afplay`/`ffplay`) only accept a volume at
/// launch time, the engine uses this envelope to decide *when* to stop the old
/// track and spawn the next one, and what gain to start it at. The state
/// machine itself is pure and fully unit-tested.
#[derive(Debug, Clone, PartialEq)]
pub struct FadeState {
    pub phase: FadePhase,
    elapsed: Duration,
    duration: Duration,
    pending_track: Option<usize>,
}

impl Default for FadeState {
    fn default() -> Self {
        Self {
            phase: FadePhase::Idle,
            elapsed: Duration::ZERO,
            duration: Duration::from_millis(400),
            pending_track: None,
        }
    }
}

impl FadeState {
    /// Begin a crossfade to `track`. Ignored while a fade is already running.
    pub fn start_crossfade(&mut self, track: usize, duration: Duration) {
        if self.phase != FadePhase::Idle {
            return;
        }
        self.phase = FadePhase::FadingOut;
        self.elapsed = Duration::ZERO;
        self.duration = duration.max(Duration::from_millis(1));
        self.pending_track = Some(track);
    }

    /// Current envelope gain in `0.0..=1.0` (1.0 when idle).
    pub fn gain(&self) -> f32 {
        let t = (self.elapsed.as_secs_f32() / self.duration.as_secs_f32().max(1e-6)).clamp(0.0, 1.0);
        match self.phase {
            FadePhase::Idle => 1.0,
            FadePhase::FadingOut => 1.0 - t,
            FadePhase::FadingIn => t,
        }
    }

    /// Advance the envelope by `dt`, returning an action when a phase ends.
    pub fn tick(&mut self, dt: Duration) -> Option<FadeAction> {
        if self.phase == FadePhase::Idle {
            return None;
        }
        self.elapsed += dt;
        if self.elapsed < self.duration {
            return None;
        }
        match self.phase {
            FadePhase::FadingOut => {
                self.phase = FadePhase::FadingIn;
                self.elapsed = Duration::ZERO;
                Some(FadeAction::Swap(self.pending_track.unwrap_or(0)))
            }
            FadePhase::FadingIn => {
                self.phase = FadePhase::Idle;
                self.elapsed = Duration::ZERO;
                self.pending_track = None;
                Some(FadeAction::Finished)
            }
            FadePhase::Idle => None,
        }
    }
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = dot3(v, v).sqrt();
    if len > 1e-6 {
        [v[0] / len, v[1] / len, v[2] / len]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Non-blocking, panic-free HOI4 music playlist & SFX manager.
pub struct AudioEngine {
    playlist: Vec<SongEntry>,
    current_index: usize,
    sfx: SfxCatalog,
    volume: f32,
    mixer: AudioMixer,
    fade: FadeState,
    fade_was_playing: bool,
    duck_remaining: Duration,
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
        let mut mixer = AudioMixer::default();
        mixer.set(AudioChannel::Master, 0.65);
        Self {
            playlist,
            current_index: 0,
            sfx,
            volume: 0.65,
            mixer,
            fade: FadeState::default(),
            fade_was_playing: false,
            duck_remaining: Duration::ZERO,
            playing: false,
            music_child: None,
            sfx_children: Vec::new(),
            last_sfx_played: HashMap::new(),
            afplay_path,
            ffplay_path,
        }
    }

    /// The five-channel mixer.
    #[allow(dead_code)]
    pub fn mixer(&self) -> &AudioMixer {
        &self.mixer
    }

    /// Set one mixer channel's gain.
    pub fn set_channel_volume(&mut self, channel: AudioChannel, gain: f32) {
        self.mixer.set(channel, gain);
    }

    /// Raw gain of one mixer channel.
    #[allow(dead_code)]
    pub fn channel_volume(&self, channel: AudioChannel) -> f32 {
        self.mixer.get(channel)
    }

    fn duck_gain(&self) -> f32 {
        if self.duck_remaining > Duration::ZERO {
            ALERT_DUCK_GAIN
        } else {
            1.0
        }
    }

    /// Steady-state music gain (master * music * duck), before any fade.
    pub fn music_target_gain(&self) -> f32 {
        (self.mixer.effective(AudioChannel::Music) * self.duck_gain()).clamp(0.0, 1.0)
    }

    /// Effective music gain including master, the duck envelope and the fade
    /// envelope. This is what gets handed to the player on spawn.
    pub fn music_gain(&self) -> f32 {
        (self.music_target_gain() * self.fade.gain()).clamp(0.0, 1.0)
    }

    /// Whether music is currently ducked by a recent alert.
    pub fn is_music_ducked(&self) -> bool {
        self.duck_remaining > Duration::ZERO
    }

    /// Advance fade and duck envelopes by `dt`; performs the track swap at the
    /// end of a fade-out. Call once per frame (or per UI tick).
    pub fn update(&mut self, dt: Duration) {
        self.duck_remaining = self.duck_remaining.saturating_sub(dt);
        if let Some(action) = self.fade.tick(dt) {
            match action {
                FadeAction::Swap(track) => {
                    self.stop_music_child();
                    if !self.playlist.is_empty() {
                        self.current_index = track % self.playlist.len();
                        if self.fade_was_playing {
                            let path = self.playlist[self.current_index].file.clone();
                            let gain = self.music_target_gain();
                            if let Some(child) = self.spawn_file(&path, gain) {
                                self.music_child = Some(child);
                                self.playing = true;
                            } else {
                                self.playing = false;
                            }
                        }
                    }
                }
                FadeAction::Finished => {}
            }
        }
    }

    /// Begin a crossfade to `index` over `duration` (clamped to the playlist).
    pub fn crossfade_to(&mut self, index: usize, duration: Duration) {
        if self.playlist.is_empty() {
            return;
        }
        if self.fade.phase == FadePhase::Idle {
            self.fade_was_playing = self.playing;
            self.fade
                .start_crossfade(index % self.playlist.len(), duration);
        }
    }

    /// Crossfade to the next track.
    #[allow(dead_code)]
    pub fn crossfade_next(&mut self, duration: Duration) {
        if self.playlist.is_empty() {
            return;
        }
        let next = (self.current_index + 1) % self.playlist.len();
        self.crossfade_to(next, duration);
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
        if let Some(child) = self.spawn_file(&path, self.music_gain()) {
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
        self.step_track(1);
    }

    /// Step back to the previous track (wrapping), preserving play state.
    #[allow(dead_code)]
    pub fn prev_track(&mut self) {
        self.step_track(-1);
    }

    fn step_track(&mut self, delta: isize) {
        if self.playlist.is_empty() {
            return;
        }
        let was_playing = self.playing;
        self.stop_music_child();
        let len = self.playlist.len() as isize;
        self.current_index = (self.current_index as isize + delta).rem_euclid(len) as usize;
        if was_playing {
            let path = self.playlist[self.current_index].file.clone();
            if let Some(child) = self.spawn_file(&path, self.music_gain()) {
                self.music_child = Some(child);
                self.playing = true;
            } else {
                self.playing = false;
            }
        }
    }

    /// Resume (or start) the selected track after a pause.
    #[allow(dead_code)]
    pub fn resume_music(&mut self) {
        self.play_music();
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
        self.mixer.set(AudioChannel::Master, v);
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
        self.play_sfx_scaled(sound_name, 1.0);
    }

    /// Play a named SFX at a world position, attenuating and panning relative
    /// to `listener`. Backends without pan support receive the mono gain.
    #[allow(dead_code)]
    pub fn play_sfx_at(
        &mut self,
        sound_name: &str,
        source: [f32; 3],
        listener: Listener,
        min_distance: f32,
        max_distance: f32,
    ) {
        let spatial = spatial_gain(source, listener, min_distance, max_distance);
        self.play_sfx_scaled(sound_name, spatial.mono_gain());
    }

    /// Shared SFX path: debounce, concurrency cap, category/mixer gain,
    /// per-sound trim and alert ducking.
    fn play_sfx_scaled(&mut self, sound_name: &str, extra_gain: f32) {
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

        if self.sfx.is_alert(sound_name) {
            self.duck_remaining = ALERT_DUCK;
        }
        let channel = self.sfx.channel_for(sound_name);
        let gain = (self.mixer.effective(channel)
            * self.sfx.category_gain(sound_name)
            * self.sfx.volume_of(sound_name)
            * extra_gain.clamp(0.0, 1.0))
        .clamp(0.0, 1.0);
        if gain <= 0.0 {
            return;
        }
        if let Some(child) = self.spawn_file(&path, gain) {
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
                if let Some(child) = self.spawn_file(&path, self.music_gain()) {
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
    let mut raw_volumes: HashMap<String, f32> = HashMap::new();
    let mut effects: Vec<(String, Vec<String>)> = Vec::new();
    let mut categories: Vec<SoundCategory> = Vec::new();

    for asset_path in collect_sorted_files(sound_dir, "asset") {
        let Ok(text) = std::fs::read_to_string(&asset_path) else {
            continue;
        };
        parse_sfx_asset_text(
            &text,
            sound_dir,
            &mut raw_sounds,
            &mut raw_volumes,
            &mut effects,
        );
        parse_sound_categories(&text, &mut categories);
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

    // Keep only trims that belong to resolved sounds.
    let volumes = raw_volumes
        .into_iter()
        .filter(|(n, _)| sounds.contains_key(n))
        .collect();

    SfxCatalog {
        sounds,
        volumes,
        categories,
    }
}

fn parse_sfx_asset_text(
    text: &str,
    sound_dir: &Path,
    raw_sounds: &mut HashMap<String, PathBuf>,
    raw_volumes: &mut HashMap<String, f32>,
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
                    let mut volume = None;
                    for (bk, bv) in parse_flat_kv(block) {
                        if bk == "name" {
                            name = Some(bv);
                        } else if bk == "file" {
                            file = Some(bv);
                        } else if bk == "volume" {
                            volume = bv.parse::<f32>().ok();
                        }
                    }
                    if let (Some(n), Some(f)) = (name, file) {
                        if !n.is_empty() && !f.is_empty() {
                            if let Some(v) = volume {
                                if !v.is_nan() {
                                    raw_volumes.insert(n.clone(), v.clamp(0.0, 1.0));
                                }
                            }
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

/// Parse `category = { name = … soundeffects = { … } compressor = { … } }`
/// blocks (from `sound/category.asset`) into [`SoundCategory`] entries.
fn parse_sound_categories(text: &str, out: &mut Vec<SoundCategory>) {
    let toks = tokenize_pdx(text);
    let mut i = 0;
    while i < toks.len() {
        if let Tok::Word(k) = &toks[i] {
            if k.eq_ignore_ascii_case("category")
                && toks.get(i + 1) == Some(&Tok::Eq)
                && toks.get(i + 2) == Some(&Tok::LBrace)
            {
                let (block, next) = take_block(&toks, i + 3);
                let mut name = None;
                let mut effects = Vec::new();
                let mut postgain_db = 0.0f32;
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
                            } else if bk.eq_ignore_ascii_case("soundeffects")
                                && block.get(j + 2) == Some(&Tok::LBrace)
                            {
                                let (sub, sub_next) = take_block(block, j + 3);
                                for t in sub {
                                    if let Tok::Word(w) = t {
                                        if !w.is_empty() {
                                            effects.push(w.clone());
                                        }
                                    }
                                }
                                j = sub_next;
                                continue;
                            } else if bk.eq_ignore_ascii_case("compressor")
                                && block.get(j + 2) == Some(&Tok::LBrace)
                            {
                                let (sub, sub_next) = take_block(block, j + 3);
                                for (ck, cv) in parse_flat_kv(sub) {
                                    if ck == "postgain" {
                                        if let Ok(v) = cv.parse::<f32>() {
                                            postgain_db = v;
                                        }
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
                    if !out.iter().any(|c| c.name == n) {
                        out.push(SoundCategory {
                            channel: AudioMixer::channel_for_category(&n),
                            name: n,
                            effects,
                            postgain_db,
                        });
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

        // Shipped category file drives mixer routing and per-category trims.
        let names: Vec<&str> = eng.sfx().categories.iter().map(|c| c.name.as_str()).collect();
        for expected in ["Effects", "Battle", "UI", "Atmosphere"] {
            assert!(
                names.contains(&expected),
                "missing shipped sound category {expected}; got {names:?}"
            );
        }
        assert_eq!(
            eng.sfx().channel_for("click_ok"),
            AudioChannel::Ui,
            "click_ok should route to the UI bus"
        );
        assert_eq!(
            eng.sfx().channel_for("amb_neutral_wind"),
            AudioChannel::Ambient,
            "amb_neutral_wind should route to the ambient bus"
        );
        assert_eq!(eng.sfx().channel_for("does_not_exist"), AudioChannel::Sfx);
        assert!(eng.sfx().is_alert("alert_war_sound"));
        assert!(!eng.sfx().is_alert("click_ok"));
    }

    #[test]
    fn mixer_master_scaling_clamping_and_channel_routing() {
        let mut m = AudioMixer::default();
        for ch in AudioChannel::ALL {
            assert_eq!(m.get(ch), 1.0);
            assert_eq!(m.effective(ch), 1.0);
        }
        m.set(AudioChannel::Master, 0.5);
        m.set(AudioChannel::Music, 0.4);
        m.set(AudioChannel::Ui, 0.8);
        assert!((m.effective(AudioChannel::Music) - 0.2).abs() < 1e-6);
        assert!((m.effective(AudioChannel::Ui) - 0.4).abs() < 1e-6);
        assert!((m.effective(AudioChannel::Master) - 0.5).abs() < 1e-6);

        // Out-of-range and NaN inputs clamp.
        m.set(AudioChannel::Sfx, -3.0);
        assert_eq!(m.get(AudioChannel::Sfx), 0.0);
        m.set(AudioChannel::Sfx, 9.0);
        assert_eq!(m.get(AudioChannel::Sfx), 1.0);
        m.set(AudioChannel::Sfx, f32::NAN);
        assert_eq!(m.get(AudioChannel::Sfx), 0.0);

        // A muted master silences every bus.
        m.set(AudioChannel::Master, 0.0);
        for ch in AudioChannel::ALL {
            assert_eq!(m.effective(ch), 0.0);
        }

        assert_eq!(AudioMixer::channel_for_category("UI"), AudioChannel::Ui);
        assert_eq!(
            AudioMixer::channel_for_category("atmosphere"),
            AudioChannel::Ambient
        );
        assert_eq!(AudioMixer::channel_for_category("Battle"), AudioChannel::Sfx);
        assert_eq!(AudioMixer::channel_for_category("Music"), AudioChannel::Music);
        assert_eq!(AudioMixer::channel_for_category("mystery"), AudioChannel::Sfx);
    }

    #[test]
    fn sound_categories_parse_from_asset_text() {
        let text = r#"
category = {
    name = "UI"
    soundeffects = {
        click_ok
        click_close
    }
    compressor = {
        enabled = yes
        postgain = 0.0
        ratio = 2.0
    }
}
category = {
    name = "Atmosphere"
    soundeffects = { amb_wind weather_rain }
    compressor = { postgain = 6.0 }
}
"#;
        let mut cats = Vec::new();
        parse_sound_categories(text, &mut cats);
        assert_eq!(cats.len(), 2);
        assert_eq!(cats[0].name, "UI");
        assert_eq!(cats[0].channel, AudioChannel::Ui);
        assert_eq!(cats[0].effects, vec!["click_ok", "click_close"]);
        assert!((cats[0].linear_gain() - 1.0).abs() < 1e-6);
        assert_eq!(cats[1].channel, AudioChannel::Ambient);
        // +6 dB clamps to unity (mixer never amplifies).
        assert!((cats[1].linear_gain() - 1.0).abs() < 1e-6);
        assert_eq!(cats[1].effects.len(), 2);
    }

    #[test]
    fn crossfade_state_machine_steps_out_then_in() {
        let mut f = FadeState::default();
        assert_eq!(f.phase, FadePhase::Idle);
        assert_eq!(f.gain(), 1.0);
        assert_eq!(f.tick(Duration::from_millis(100)), None);

        f.start_crossfade(3, Duration::from_millis(400));
        assert_eq!(f.phase, FadePhase::FadingOut);
        // Starting again while busy is ignored.
        f.start_crossfade(9, Duration::from_millis(400));
        assert_eq!(f.tick(Duration::from_millis(200)), None);
        assert!((f.gain() - 0.5).abs() < 1e-6);

        assert_eq!(f.tick(Duration::from_millis(200)), Some(FadeAction::Swap(3)));
        assert_eq!(f.phase, FadePhase::FadingIn);
        assert!((f.gain() - 0.0).abs() < 1e-6);
        assert_eq!(f.tick(Duration::from_millis(200)), None);
        assert!((f.gain() - 0.5).abs() < 1e-6);
        assert_eq!(
            f.tick(Duration::from_millis(200)),
            Some(FadeAction::Finished)
        );
        assert_eq!(f.phase, FadePhase::Idle);
        assert_eq!(f.gain(), 1.0);
    }

    #[test]
    fn engine_crossfade_swaps_track_and_duck_recovers() {
        let root = unique_temp_dir("xfade");
        let music_dir = root.join("music");
        std::fs::create_dir_all(&music_dir).unwrap();
        std::fs::write(music_dir.join("a.ogg"), b"").unwrap();
        std::fs::write(music_dir.join("b.ogg"), b"").unwrap();
        std::fs::write(
            music_dir.join("music.asset"),
            "music = { name = \"a\" file = \"a.ogg\" }\nmusic = { name = \"b\" file = \"b.ogg\" }\n",
        )
        .unwrap();
        let mut eng = AudioEngine::load(&root);
        assert_eq!(eng.playlist().len(), 2);
        assert_eq!(eng.current_track_name(), "A");
        assert!(!eng.is_music_ducked());

        eng.set_channel_volume(AudioChannel::Master, 0.5);
        eng.set_channel_volume(AudioChannel::Music, 0.5);
        assert!((eng.music_gain() - 0.25).abs() < 1e-6);

        eng.crossfade_to(1, Duration::from_millis(100));
        eng.update(Duration::from_millis(50));
        assert!((eng.music_gain() - 0.125).abs() < 1e-6);
        eng.update(Duration::from_millis(60));
        // Swap happened even though no backend can play the empty files.
        assert_eq!(eng.current_track_name(), "B");
        eng.update(Duration::from_millis(200));
        assert!((eng.music_gain() - 0.25).abs() < 1e-6);

        // Ducking lowers music and recovers after ALERT_DUCK.
        eng.set_channel_volume(AudioChannel::Master, 1.0);
        eng.set_channel_volume(AudioChannel::Music, 1.0);
        eng.duck_remaining = ALERT_DUCK;
        assert!(eng.is_music_ducked());
        assert!((eng.music_gain() - ALERT_DUCK_GAIN).abs() < 1e-6);
        eng.update(ALERT_DUCK);
        assert!(!eng.is_music_ducked());
        assert!((eng.music_gain() - 1.0).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn positional_panning_and_distance_attenuation() {
        // Listener at origin looking down +Z; +X is to its right.
        let l = Listener::new([0.0, 0.0, 0.0], [0.0, 0.0, 1.0]);
        let r = l.right();
        assert!((r[0] - 1.0).abs() < 1e-6, "right should be +X, got {r:?}");

        let center = spatial_gain([0.0, 0.0, 10.0], l, 10.0, 100.0);
        assert!(center.pan.abs() < 1e-6);
        assert!((center.left - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!((center.right - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-5);
        assert!((center.attenuation - 1.0).abs() < 1e-6);

        let right = spatial_gain([10.0, 0.0, 0.0], l, 10.0, 100.0);
        assert!((right.pan - 1.0).abs() < 1e-6);
        assert!(right.right > 0.99 && right.left < 0.01);
        let left = spatial_gain([-10.0, 0.0, 0.0], l, 10.0, 100.0);
        assert!((left.pan + 1.0).abs() < 1e-6);
        assert!(left.left > 0.99 && left.right < 0.01);

        // Linear falloff: halfway between min and max is 0.5.
        let mid = spatial_gain([0.0, 0.0, 52.5], l, 5.0, 100.0);
        assert!((mid.attenuation - 0.5).abs() < 1e-5);
        assert!((mid.distance - 52.5).abs() < 1e-4);
        // Beyond max: silent.
        let far = spatial_gain([0.0, 0.0, 500.0], l, 5.0, 100.0);
        assert_eq!(far.attenuation, 0.0);
        assert_eq!(far.mono_gain(), 0.0);
        // Inside min: full.
        let near = spatial_gain([1.0, 0.0, 1.0], l, 5.0, 100.0);
        assert_eq!(near.attenuation, 1.0);
    }
}



