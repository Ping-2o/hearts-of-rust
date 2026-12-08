//! cw-gui — the M4 Clausewitz shell on **wgpu + winit**:
//! parallel startup, single-pass 6-plane frustum-culled 3D terrain/water/rivers,
//! hardware-instanced unit markers, retained GPU UI screen meshes with live
//! 1936 game-state bindings, and on-demand rendering (0% idle GPU).
//!
//! Run: `HOI4_DIR=<game dir> cargo run -p cw-gui --release`
//! `CWGUI_SHOT=<path.bmp>` renders one frame, saves it, and exits.

mod audio;
mod camera;
mod daynight;
mod gpu_init;
mod m1_ui;
mod m2_ui;
mod m3_ui;
mod map_units;
mod mapview;
mod models_3d;
mod panel_air;
mod panel_army;
mod panel_combat;
mod panel_deployment;
mod panel_diplomacy;
mod panel_economy;
mod panel_events;
mod panel_focus;
mod panel_lobby;
mod panel_naval;
mod panel_politics;
mod panel_tech;
mod panel_trade_peace;
mod render;
mod save_ui;
mod screens;
mod shot;
mod sim_loop;
mod terrain;
mod ui_bind;
mod ui_gpu;
mod ui_state;
mod ui_widgets;

use camera::Camera;
use gpu_init::{Gpu, PreloadedMapDds};
use render::{MarkerInstance, MarkerUniforms, TerrainUniforms};
use screens::Screen;
use std::path::PathBuf;
use ui_gpu::{GpuScreenMesh, GpuTextureCache};
use ui_state::{DebugFlags, UiAction};
use winit::{
    application::ApplicationHandler,
    event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent},
    event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
    keyboard::{KeyCode, ModifiersState, PhysicalKey},
    window::Window,
};

fn default_steam_game_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = std::env::var_os("HOME") {
        let home = PathBuf::from(home);
        // macOS Steam default
        dirs.push(home.join(
            "Library/Application Support/Steam/steamapps/common/Hearts of Iron IV/hoi4.app/Contents/Game",
        ));
        // Linux Steam default
        dirs.push(home.join(".local/share/Steam/steamapps/common/Hearts of Iron IV"));
    }
    // Windows Steam default
    dirs.push(PathBuf::from(
        r"C:\Program Files (x86)\Steam\steamapps\common\Hearts of Iron IV",
    ));
    dirs
}

fn resolve_game_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("HOI4_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    for dir in default_steam_game_dirs() {
        if dir.is_dir() {
            eprintln!("HOI4_DIR not set — using detected Steam install: {}", dir.display());
            return Some(dir);
        }
    }
    None
}

struct PendingInit {
    preloaded: PreloadedMapDds,
    terrain_mesh: terrain::TerrainMesh,
    river_mesh: (Vec<f32>, Vec<u32>),
    markers: Vec<MarkerInstance>,
}

fn main() {
    let flags = DebugFlags::from_env();
    let Some(dir) = resolve_game_dir() else {
        eprintln!(
            "error: Hearts of Iron IV game directory not found.\n\
             Set HOI4_DIR=/path/to/Hearts of Iron IV (the directory containing `common/` and `map/`)."
        );
        std::process::exit(1);
    };

    // Phase 1: load map, terrain, UI DBs, map DDS textures, and sim DBs in parallel.
    let (view_res, terr_res, ui_res, dds_res, sim_res) = std::thread::scope(|s| {
        let h_view = s.spawn(|| mapview::MapView::load(&dir));
        let h_terr = s.spawn(|| terrain::TerrainData::load(&dir, &[], 0, 0));
        let h_dds = s.spawn(|| gpu_init::preload_map_dds(&dir));
        let h_sim = s.spawn(|| cw_world::World::load_sim_dbs(&dir));
        let ui_res = screens::Ui::load(&dir);
        (
            h_view.join().expect("MapView loader panicked"),
            h_terr.join().expect("TerrainData loader panicked"),
            ui_res,
            h_dds.join().expect("DDS preloader panicked"),
            h_sim.join().expect("SimDbs loader panicked"),
        )
    });

    let mut view = match view_res {
        Ok(v) => v,
        Err(e) => return eprintln!("map load failed: {e}"),
    };
    let mut terr = match terr_res {
        Ok(t) => t,
        Err(e) => return eprintln!("terrain load failed: {e}"),
    };
    let ui = match ui_res {
        Ok(u) => u,
        Err(e) => return eprintln!("interface load failed: {e}"),
    };
    let preloaded = match dds_res {
        Ok(p) => p,
        Err(e) => return eprintln!("map DDS preload failed: {e}"),
    };

    // Share centroids computed in MapView::load so TerrainData skips duplicate scan.
    terr.centroids = std::mem::take(&mut view.centroids);

    // Attach preloaded SimDbs and run 1936 start-state so frame 1 has real stats.
    match sim_res {
        Ok(dbs) => {
            view.apply_sim_dbs(dbs);
            if let Err(e) = view.ensure_start_state() {
                eprintln!("start state init failed: {e}");
            }
        }
        Err(e) => eprintln!("sim db load failed: {e}"),
    }

    // Phase 2: build terrain chunks, river ribbons, and unit marker instances in parallel.
    let (terrain_mesh, river_res, markers) = std::thread::scope(|s| {
        let h_mesh = s.spawn(|| terrain::TerrainMesh::build(&terr, 2));
        let h_rivers = s.spawn(|| mapview::build_river_mesh(&dir));
        let raw_markers = terrain::unit_markers(&view.world, &terr, &|tag| {
            view.tag_colors.get(tag).copied().unwrap_or([200, 60, 60])
        });
        let markers: Vec<MarkerInstance> = raw_markers
            .into_iter()
            .map(|m| MarkerInstance {
                pos: [m.pos.0, m.pos.1, m.pos.2],
                color: m.color,
            })
            .collect();
        (
            h_mesh.join().expect("TerrainMesh builder panicked"),
            h_rivers.join().expect("river mesh builder panicked"),
            markers,
        )
    });
    let river_mesh = match river_res {
        Ok(r) => r,
        Err(e) => {
            eprintln!("river mesh failed: {e}");
            (Vec::new(), Vec::new())
        }
    };

    eprintln!(
        "loaded: {} countries · {} states · {} provinces · map {}×{} · {} chunks · {} markers",
        view.world.countries.len(),
        view.world.states.len(),
        view.defs.provinces.len(),
        view.width,
        view.height,
        terrain_mesh.chunks.len(),
        markers.len(),
    );

    let map_mode = flags.mode.unwrap_or(0).min(2);
    let hour_offset = flags.hour.unwrap_or(0).clamp(0, 23);
    view.hour = hour_offset as u8;
    let start_hours =
        daynight::days_from_civil(view.date.y, view.date.m, view.date.d) * 24 + hour_offset;
    let cam = Camera::new(view.width as f32, view.height as f32);
    let bookmarks = panel_lobby::load_bookmarks(&dir);
    let mut lobby = panel_lobby::LobbyState::new(bookmarks);
    lobby.active = flags.lobby;
    lobby.selected_tag = view.player_tag().to_string();
    let audio = audio::AudioEngine::load(&dir);

    let event_loop = EventLoop::new().expect("event loop");
    event_loop.set_control_flow(ControlFlow::Wait);
    let mut app = App {
        game_dir: dir,
        view,
        terr,
        ui,
        flags,
        pending_init: Some(PendingInit {
            preloaded,
            terrain_mesh,
            river_mesh,
            markers,
        }),
        window: None,
        gpu: None,
        tex_cache: None,
        models_3d: None,
        models_3d_dirty: true,
        audio,
        cam,
        cam_gliding: false,
        daynight: daynight::DayNight::new(start_hours),
        clock: sim_loop::SimClock::new(),
        last_sim_tick: std::time::Instant::now(),
        hour_offset,
        last_frame: None,
        elapsed: 0.0,
        map_mode,
        music_open: false,
        army_tab: 0,
        selected_pid: 0,
        modifiers: ModifiersState::empty(),
        cursor: (0.0, 0.0),
        drag: None,
        focus_drag: None,
        rotate: None,
        topbar: None,
        mapmodes: None,
        active_panel: None,
        modal: None,
        save_menu: None,
        save_screen: None,
        event_modal: None,
        peace_modal: None,
        lobby,
        lobby_screen: None,
        tooltip: None,
        focus_panel: panel_focus::FocusPanelState::new(),
        tech_panel: panel_tech::TechPanelState::new(),
        prod_panel: panel_economy::ProductionPanelState::default(),
        const_panel: panel_economy::ConstructionPanelState::default(),
        pol_panel: panel_politics::PoliticsPanelState::default(),
        dec_panel: panel_politics::DecisionsPanelState::default(),
        deploy_panel: panel_deployment::DeploymentPanelState::default(),
        diplo_panel: panel_diplomacy::DiplomacyPanelState::default(),
        m3_panels: m3_ui::M3PanelStates::default(),
        unit_sel: map_units::UnitSelection::default(),
        selected_battle: None,
        map_units_screen: None,
        map_divs_cache: Vec::new(),
        map_battles_cache: Vec::new(),
        map_units_dirty: true,
        right_click_start: None,
        menu_prev_paused: None,
        hovered: None,
        tooltip_hover: None,
        pressed: None,
    };
    event_loop.run_app(&mut app).expect("run_app");
}

struct App {
    game_dir: PathBuf,
    view: mapview::MapView,
    terr: terrain::TerrainData,
    ui: screens::Ui,
    flags: DebugFlags,
    pending_init: Option<PendingInit>,
    window: Option<&'static Window>,
    gpu: Option<Gpu>,
    tex_cache: Option<GpuTextureCache>,
    models_3d: Option<models_3d::InstancedModelRenderer>,
    models_3d_dirty: bool,
    audio: audio::AudioEngine,
    cam: Camera,
    cam_gliding: bool,
    daynight: daynight::DayNight,
    clock: sim_loop::SimClock,
    last_sim_tick: std::time::Instant,
    hour_offset: i64,
    last_frame: Option<std::time::Instant>,
    elapsed: f32,
    map_mode: u32,
    music_open: bool,
    army_tab: u8,
    selected_pid: u32,
    modifiers: ModifiersState,
    cursor: (f64, f64),
    drag: Option<(f64, f64, f64, f64)>,
    focus_drag: Option<(f64, f64)>,
    rotate: Option<(f64, f64, f32, f32)>,
    topbar: Option<(Screen, GpuScreenMesh)>,
    mapmodes: Option<(Screen, GpuScreenMesh)>,
    active_panel: Option<(String, Screen, GpuScreenMesh)>,
    modal: Option<(String, Screen, GpuScreenMesh)>,
    save_menu: Option<save_ui::SaveMenuState>,
    save_screen: Option<(Screen, GpuScreenMesh)>,
    event_modal: Option<(Screen, GpuScreenMesh)>,
    peace_modal: Option<(Screen, GpuScreenMesh)>,
    lobby: panel_lobby::LobbyState,
    lobby_screen: Option<(Screen, GpuScreenMesh)>,
    tooltip: Option<(Screen, GpuScreenMesh)>,
    focus_panel: panel_focus::FocusPanelState,
    tech_panel: panel_tech::TechPanelState,
    prod_panel: panel_economy::ProductionPanelState,
    const_panel: panel_economy::ConstructionPanelState,
    pol_panel: panel_politics::PoliticsPanelState,
    dec_panel: panel_politics::DecisionsPanelState,
    deploy_panel: panel_deployment::DeploymentPanelState,
    diplo_panel: panel_diplomacy::DiplomacyPanelState,
    m3_panels: m3_ui::M3PanelStates,
    unit_sel: map_units::UnitSelection,
    selected_battle: Option<u32>,
    map_units_screen: Option<(Screen, GpuScreenMesh)>,
    map_divs_cache: Vec<map_units::MapDivisionDisplay>,
    map_battles_cache: Vec<map_units::MapBattleDisplay>,
    map_units_dirty: bool,
    /// Right-button press anchor `(x, y, yaw0, pitch0)`; rotation only begins
    /// once the pointer moves past the click threshold, so a right-click that
    /// issues an order never rotates the camera.
    right_click_start: Option<(f64, f64, f32, f32)>,
    /// Clock pause state before the in-game menu was opened, restored on close.
    menu_prev_paused: Option<bool>,
    hovered: Option<(u8, usize)>,
    /// Identity `(slot, widget name)` of the widget the current tooltip was
    /// built for; the tooltip is rebuilt only when this changes.
    tooltip_hover: Option<(u8, String)>,
    pressed: Option<(u8, usize)>,
}

impl App {
    fn viewport(&self) -> (f32, f32, f32, f32) {
        self.window
            .map(|w| {
                let s = w.inner_size();
                (0.0, 0.0, s.width as f32, s.height as f32)
            })
            .unwrap_or((0.0, 0.0, 1280.0, 720.0))
    }

    fn ui_view_state(&self) -> screens::UiViewState {
        ui_state::build_ui_view_state(
            &self.view,
            self.hour_offset,
            self.clock.is_paused(),
            self.clock.speed(),
            self.music_open,
            self.map_mode,
            self.army_tab,
            self.selected_pid,
        )
    }

    fn date_slug(&self) -> String {
        format!(
            "{:04}_{:02}_{:02}",
            self.view.date.y, self.view.date.m, self.view.date.d
        )
    }

    fn build_slot(&mut self, name: &str) -> Option<(Screen, GpuScreenMesh)> {
        let vp = self.viewport();
        let state = self.ui_view_state();
        let cache = self.tex_cache.as_mut()?;
        let panels = m1_ui::PanelStates {
            focus: &mut self.focus_panel,
            tech: &mut self.tech_panel,
            prod: &mut self.prod_panel,
            constr: &mut self.const_panel,
            pol: &mut self.pol_panel,
            dec: &mut self.dec_panel,
            deploy: &mut self.deploy_panel,
            diplo: &mut self.diplo_panel,
            m3: &mut self.m3_panels,
            army_tab: self.army_tab,
            selected_battle: self.selected_battle,
        };
        match m1_ui::build_panel_screen(name, &self.ui, &self.view, &state, vp, &panels, cache) {
            Ok(screen) => Some((screen, GpuScreenMesh::new())),
            Err(e) => {
                eprintln!("screen '{name}' load failed: {e}");
                None
            }
        }
    }

    fn rebuild_peace_modal(&mut self) {
        self.clear_slot_focus(8);
        if self.view.war.active_peace.is_none() {
            self.peace_modal = None;
            return;
        }
        let vp = self.viewport();
        let state = self.ui_view_state();
        let Some(cache) = self.tex_cache.as_mut() else {
            return;
        };
        self.peace_modal = m3_ui::build_peace_modal(
            &self.ui,
            &self.view,
            &state,
            &self.m3_panels.peace,
            vp,
            cache,
        )
        .map(|s| (s, GpuScreenMesh::new()));
    }

    fn rebuild_save_screen(&mut self) {
        self.clear_slot_focus(4);
        let (_, _, vw, vh) = self.viewport();
        let tag = self.view.player_tag().to_string();
        let slug = self.date_slug();
        let Some(menu) = self.save_menu.as_ref() else {
            self.save_screen = None;
            return;
        };
        let Some(cache) = self.tex_cache.as_mut() else {
            return;
        };
        let screen = save_ui::build_save_menu_screen(&self.ui, menu, &tag, &slug, (vw, vh), cache);
        self.save_screen = Some((screen, GpuScreenMesh::new()));
    }

    fn rebuild_event_modal(&mut self) {
        self.clear_slot_focus(5);
        let Some(pe) = self.view.pending_events().first() else {
            self.event_modal = None;
            return;
        };
        let data = m1_ui::event_popup_data(0, pe);
        let (_, _, vw, vh) = self.viewport();
        let Some(cache) = self.tex_cache.as_mut() else {
            return;
        };
        let screen = panel_events::build_event_popup(&self.ui, &data, (vw, vh), cache);
        self.event_modal = Some((screen, GpuScreenMesh::new()));
    }

    fn rebuild_lobby_screen(&mut self) {
        self.clear_slot_focus(6);
        if !self.lobby.active {
            self.lobby_screen = None;
            return;
        }
        let (_, _, vw, vh) = self.viewport();
        let Some(cache) = self.tex_cache.as_mut() else {
            return;
        };
        let screen = panel_lobby::build_lobby_screen(&self.ui, &self.lobby, (vw, vh), cache);
        self.lobby_screen = Some((screen, GpuScreenMesh::new()));
    }

    fn update_tooltip(&mut self) -> bool {
        let cursor = (self.cursor.0 as f32, self.cursor.1 as f32);
        let (_, _, vw, vh) = self.viewport();

        // 1. Check per-widget `GuiBindings.tooltips` on the topmost visible screen.
        // Slot 7 (map units) sits at the bottom of the draw order, so it is checked last.
        let mut dynamic_content: Option<ui_widgets::TooltipContent> = None;
        for slot in [8u8, 5, 4, 6, 3, 2, 1, 0, 7] {
            if let Some(screen) = self.screen_ref(slot) {
                if let Some((title, body)) = screen.hovered_tooltip(cursor.0, cursor.1) {
                    dynamic_content = Some(ui_widgets::TooltipContent::new(
                        title.clone(),
                        body.clone(),
                    ));
                    break;
                }
                if screen.widget_at(cursor.0, cursor.1).is_some() {
                    break;
                }
            }
        }

        let content = if let Some(c) = dynamic_content {
            c
        } else {
            if self.peace_modal.is_some()
                || self.event_modal.is_some()
                || self.save_screen.is_some()
                || self.lobby.active
                || self.modal.is_some()
            {
                return self.tooltip.take().is_some();
            }
            let active_ref = self
                .active_panel
                .as_ref()
                .map(|(n, s, _)| (n.as_str(), s));
            let topbar_ref = self.topbar.as_ref().map(|(s, _)| s);
            let Some((_key, c)) = m1_ui::build_hover_tooltip_content(
                cursor,
                &self.ui,
                &self.view,
                active_ref,
                topbar_ref,
            ) else {
                return self.tooltip.take().is_some();
            };
            c
        };

        let Some(cache) = self.tex_cache.as_mut() else {
            return false;
        };
        let screen = ui_widgets::build_tooltip_screen(&self.ui, &content, cursor, (vw, vh), cache);
        self.tooltip = Some((screen, GpuScreenMesh::new()));
        true
    }

    fn clear_slot_focus(&mut self, slot: u8) {
        if self.hovered.map(|(s, _)| s) == Some(slot) {
            self.hovered = None;
        }
        if self.tooltip_hover.as_ref().map(|(s, _)| *s) == Some(slot) {
            self.tooltip_hover = None;
        }
        if self.pressed.map(|(s, _)| s) == Some(slot) {
            self.pressed = None;
        }
    }

    /// Pause the simulation for the in-game menu, remembering the prior state.
    fn pause_for_menu(&mut self) {
        if self.menu_prev_paused.is_none() {
            self.menu_prev_paused = Some(self.clock.is_paused());
            self.clock.set_paused(true);
        }
    }

    /// Restore the pause state saved when the in-game menu was opened.
    fn resume_after_menu(&mut self) {
        if let Some(prev) = self.menu_prev_paused.take() {
            self.clock.set_paused(prev);
        }
    }

    fn open_ingame_menu(&mut self) {
        if let Some((s, m)) = self.build_slot("ingamemenu") {
            self.clear_slot_focus(3);
            self.pause_for_menu();
            self.modal = Some(("ingamemenu".to_string(), s, m));
        }
    }

    /// Escape priority: save menu → lobby → event modal → peace modal →
    /// in-game menu / other modal → active panel → unit selection → open menu.
    fn handle_escape(&mut self) -> bool {
        if self.save_menu.is_some() {
            self.clear_slot_focus(4);
            self.save_menu = None;
            self.save_screen = None;
            true
        } else if self.lobby.active {
            self.clear_slot_focus(6);
            self.lobby.active = false;
            self.lobby_screen = None;
            self.map_units_dirty = true;
            true
        } else if self.event_modal.is_some() {
            // A pending event demands a choice: consume Esc instead of
            // opening the in-game menu behind it.
            true
        } else if self.peace_modal.is_some() {
            // Peace conference modal: same, do not stack the menu on top.
            true
        } else if self.modal.is_some() {
            let was_menu = self
                .modal
                .as_ref()
                .map(|(n, _, _)| n == "ingamemenu")
                .unwrap_or(false);
            self.clear_slot_focus(3);
            self.modal = None;
            if was_menu {
                self.resume_after_menu();
            }
            true
        } else if self.active_panel.is_some() {
            self.clear_slot_focus(2);
            self.active_panel = None;
            true
        } else if !self.unit_sel.selected_ids.is_empty() {
            self.unit_sel.selected_ids.clear();
            self.map_units_dirty = true;
            true
        } else {
            self.open_ingame_menu();
            true
        }
    }

    /// Keyboard pan (`Camera::pan`) with a terrain-aware clamp.
    fn pan_camera(&mut self, dx: f32, dz: f32) -> bool {
        self.cam.pan(dx, dz, 0.05);
        let gh = self
            .terr
            .height_at(self.cam.pos[0] as u32, self.cam.pos[2] as u32);
        self.cam.clamp_to_map(gh);
        self.map_units_dirty = true;
        true
    }

    /// Keyboard zoom (`Camera::key_zoom`) with a terrain-aware clamp.
    fn key_zoom_camera(&mut self, dir: f32) -> bool {
        self.cam.key_zoom(dir);
        let gh = self
            .terr
            .height_at(self.cam.pos[0] as u32, self.cam.pos[2] as u32);
        self.cam.clamp_to_map(gh);
        self.map_units_dirty = true;
        true
    }

    fn rebuild_topbar(&mut self) {
        self.clear_slot_focus(0);
        self.topbar = self.build_slot("topbar");
    }

    fn rebuild_mapmodes(&mut self) {
        self.clear_slot_focus(1);
        self.mapmodes = self.build_slot("MapmodesInterface_Ingame");
    }

    fn rebuild_active_panel(&mut self) {
        if let Some((name, _, _)) = self.active_panel.take() {
            self.clear_slot_focus(2);
            if let Some((s, m)) = self.build_slot(&name) {
                self.active_panel = Some((name, s, m));
            }
        }
    }

    fn rebuild_all_screens(&mut self) {
        self.hovered = None;
        self.pressed = None;
        self.tooltip = None;
        self.tooltip_hover = None;
        self.map_units_dirty = true;
        self.topbar = self.build_slot("topbar");
        self.mapmodes = self.build_slot("MapmodesInterface_Ingame");
        if let Some((name, _, _)) = self.active_panel.take() {
            if let Some((s, m)) = self.build_slot(&name) {
                self.active_panel = Some((name, s, m));
            }
        }
        if let Some((name, _, _)) = self.modal.take() {
            if let Some((s, m)) = self.build_slot(&name) {
                self.modal = Some((name, s, m));
            }
        }
        if self.save_menu.is_some() {
            self.rebuild_save_screen();
        }
        if self.lobby.active {
            self.rebuild_lobby_screen();
        }
        // Always rebuild: when there are no pending events this clears a
        // stale popup (e.g. after a resize).
        self.rebuild_event_modal();
        self.rebuild_peace_modal();
        self.models_3d_dirty = true;
    }

    fn open_window(&mut self, name: &str) {
        let is_modal = matches!(name, "ingamemenu" | "world_tension_popup");
        if let Some((s, m)) = self.build_slot(name) {
            if is_modal {
                self.clear_slot_focus(3);
                self.modal = Some((name.to_string(), s, m));
            } else {
                self.clear_slot_focus(2);
                self.active_panel = Some((name.to_string(), s, m));
            }
        }
    }

    fn screen_ref(&self, slot: u8) -> Option<&Screen> {
        match slot {
            0 => self.topbar.as_ref().map(|(s, _)| s),
            1 => self.mapmodes.as_ref().map(|(s, _)| s),
            2 => self.active_panel.as_ref().map(|(_, s, _)| s),
            3 => self.modal.as_ref().map(|(_, s, _)| s),
            4 => self.save_screen.as_ref().map(|(s, _)| s),
            5 => self.event_modal.as_ref().map(|(s, _)| s),
            6 => self.lobby_screen.as_ref().map(|(s, _)| s),
            7 => self.map_units_screen.as_ref().map(|(s, _)| s),
            8 => self.peace_modal.as_ref().map(|(s, _)| s),
            _ => None,
        }
    }

    fn screen_mut(&mut self, slot: u8) -> Option<&mut Screen> {
        match slot {
            0 => self.topbar.as_mut().map(|(s, _)| s),
            1 => self.mapmodes.as_mut().map(|(s, _)| s),
            2 => self.active_panel.as_mut().map(|(_, s, _)| s),
            3 => self.modal.as_mut().map(|(_, s, _)| s),
            4 => self.save_screen.as_mut().map(|(s, _)| s),
            5 => self.event_modal.as_mut().map(|(s, _)| s),
            6 => self.lobby_screen.as_mut().map(|(s, _)| s),
            7 => self.map_units_screen.as_mut().map(|(s, _)| s),
            8 => self.peace_modal.as_mut().map(|(s, _)| s),
            _ => None,
        }
    }

    fn sync_war_map_lut(&mut self) {
        if self.view.refresh_owner_lut_from_war() {
            if let Some(gpu) = self.gpu.as_ref() {
                gpu.upload_owner_lut(&self.view);
            }
            self.map_units_dirty = true;
            self.models_3d_dirty = true;
        }
    }

    fn rebuild_map_units_overlay(&mut self) {
        self.clear_slot_focus(7);
        if self.lobby.active {
            self.map_units_screen = None;
            self.map_units_dirty = false;
            return;
        }
        let (_, _, vw, vh) = self.viewport();
        let vp_cm = self.cam.view_proj((vw / vh.max(1.0)).max(0.01)).col_major();
        let (divs, battles) = m2_ui::build_map_displays(&self.view, &self.terr);
        self.map_divs_cache = divs;
        self.map_battles_cache = battles;
        let Some(cache) = self.tex_cache.as_mut() else {
            return;
        };
        let screen = map_units::build_map_units_screen(
            &self.ui,
            &self.map_divs_cache,
            &self.map_battles_cache,
            &self.unit_sel,
            vp_cm,
            (vw, vh),
            cache,
        );
        self.map_units_screen = Some((screen, GpuScreenMesh::new()));
        self.map_units_dirty = false;
    }

    fn order_selected_units_to(&mut self, px: f64, py: f64) -> bool {
        if self.unit_sel.selected_ids.is_empty() || self.lobby.active {
            return false;
        }
        let (_, _, sw, sh) = self.viewport();
        let (origin, dir) = self.cam.ray(px as f32, py as f32, sw, sh);
        let Some((tx, tz)) = camera::pick_heightfield(origin, dir, &self.terr) else {
            return false;
        };
        let goal_prov = self.view.province_at(tx, tz);
        if goal_prov == 0 {
            return false;
        }
        let ordered = self.view.war.order_divisions_move(
            &self.view.world,
            &self.unit_sel.selected_ids,
            goal_prov,
        );
        if ordered > 0 {
            self.map_units_dirty = true;
            true
        } else {
            false
        }
    }

    fn set_widget_state(&mut self, target: Option<(u8, usize)>, state: u32) {
        if let Some((slot, idx)) = target {
            if let Some(screen) = self.screen_mut(slot) {
                screen.set_widget_state(idx, state);
            }
        }
    }

    fn hit_button(&self, x: f32, y: f32) -> Option<(u8, usize)> {
        for slot in [8u8, 5, 4, 6, 3, 2, 1, 0] {
            if let Some(screen) = self.screen_ref(slot) {
                if let Some(idx) = screen.button_at(x, y) {
                    return Some((slot, idx));
                }
                // Only opaque windows/containers and interactive widgets block
                // clicks from reaching a button on a lower layer. Text, icons
                // and progress bars must not swallow a click.
                if let Some(w) = screen.widget_at(x, y) {
                    let blocks = w.is_button
                        || w.click_id.is_some()
                        || w.kind.eq_ignore_ascii_case("windowType")
                        || w.kind.eq_ignore_ascii_case("containerWindowType");
                    if blocks {
                        return None;
                    }
                }
            }
        }
        if !self.lobby.active {
            if let Some(screen) = self.screen_ref(7) {
                if let Some(idx) = screen.button_at(x, y) {
                    return Some((7, idx));
                }
            }
        }
        None
    }

    fn any_widget_at(&self, x: f32, y: f32) -> bool {
        (0..=8u8).any(|slot| {
            self.screen_ref(slot)
                .and_then(|s| s.widget_at(x, y))
                .is_some()
        })
    }

    /// `(slot, widget name)` of the topmost widget under the cursor in draw
    /// order — the identity used to decide whether the tooltip must rebuild.
    fn top_widget_name(&self, x: f32, y: f32) -> Option<(u8, String)> {
        for slot in [8u8, 5, 4, 6, 3, 2, 1, 0, 7] {
            if let Some(w) = self.screen_ref(slot).and_then(|s| s.widget_at(x, y)) {
                return Some((slot, w.name.clone()));
            }
        }
        None
    }

    fn hit_any_ui(&self, x: f32, y: f32) -> bool {
        [8u8, 5, 4, 6, 3, 2, 1, 0]
            .into_iter()
            .any(|slot| self.screen_ref(slot).and_then(|s| s.widget_at(x, y)).is_some())
    }

    fn update_hover(&mut self) -> bool {
        let new_hover = self.hit_button(self.cursor.0 as f32, self.cursor.1 as f32);
        let mut changed = false;
        if new_hover != self.hovered {
            let old = self.hovered;
            self.hovered = new_hover;
            if old != self.pressed {
                self.set_widget_state(old, 0);
            }
            if new_hover != self.pressed {
                self.set_widget_state(new_hover, 3);
            }
            changed = true;
        }
        // Rebuild the tooltip only when the hovered widget actually
        // changes, never on every mouse-move within the same widget.
        let new_tooltip_hover = self.top_widget_name(self.cursor.0 as f32, self.cursor.1 as f32);
        if new_tooltip_hover != self.tooltip_hover {
            self.tooltip_hover = new_tooltip_hover;
            if self.update_tooltip() {
                changed = true;
            }
        }
        changed
    }

    fn handle_widget_click(&mut self, slot: u8, name: &str, event_loop: &ActiveEventLoop) {
        if name.starts_with("diplo_war:") || name.contains("declare_war") {
            self.audio.play_sfx("declare_war");
        } else if name.to_ascii_lowercase().contains("close") {
            self.audio.play_sfx("click_close");
        } else {
            self.audio.play_sfx("click_ok");
        }
        match slot {
            8 => {
                if m3_ui::handle_peace_modal_click(name, &mut self.view, &mut self.m3_panels.peace) {
                    self.sync_war_map_lut();
                    self.rebuild_peace_modal();
                    self.rebuild_topbar();
                    self.rebuild_active_panel();
                }
            }
            5 => {
                if let panel_events::EventPopupAction::ChooseOption {
                    event_idx,
                    option_idx,
                } = panel_events::handle_event_click(name)
                {
                    if let Err(e) = self.view.apply_player_command(
                        cw_world::PlayerCommand::ChooseEventOption {
                            event_idx,
                            option_idx,
                        },
                    ) {
                        eprintln!("ChooseEventOption failed: {e}");
                    }
                    self.rebuild_event_modal();
                    self.rebuild_topbar();
                    self.rebuild_active_panel();
                }
            }
            4 => {
                let tag = self.view.player_tag().to_string();
                let slug = self.date_slug();
                let act = if let Some(menu) = self.save_menu.as_mut() {
                    save_ui::handle_save_menu_click(name, menu, &tag, &slug)
                } else {
                    save_ui::SaveMenuAction::None
                };
                match act {
                    save_ui::SaveMenuAction::QuickSave(path)
                    | save_ui::SaveMenuAction::SaveNamed(path) => {
                        let res = self.view.save_sandbox(&path);
                        if let Some(menu) = self.save_menu.as_mut() {
                            menu.status_msg = Some(match res {
                                Ok(()) => format!("Saved: {}", path.display()),
                                Err(e) => format!("Save failed: {e}"),
                            });
                            menu.refresh();
                        }
                        self.rebuild_save_screen();
                    }
                    save_ui::SaveMenuAction::LoadFile(path) => match self.view.load_sandbox(&path) {
                        Ok(()) => {
                            self.hour_offset = self.view.hour as i64;
                            self.clock.set_paused(true);
                            self.save_menu = None;
                            self.save_screen = None;
                            self.modal = None;
                            self.rebuild_all_screens();
                        }
                        Err(e) => {
                            if let Some(menu) = self.save_menu.as_mut() {
                                menu.status_msg = Some(format!("Load failed: {e}"));
                            }
                            self.rebuild_save_screen();
                        }
                    },
                    save_ui::SaveMenuAction::DeleteFile(path) => {
                        let _ = std::fs::remove_file(&path);
                        if let Some(menu) = self.save_menu.as_mut() {
                            menu.status_msg = Some(format!("Deleted: {}", path.display()));
                            menu.refresh();
                        }
                        self.rebuild_save_screen();
                    }
                    save_ui::SaveMenuAction::SwitchMode(_) | save_ui::SaveMenuAction::None => {
                        self.rebuild_save_screen();
                    }
                    save_ui::SaveMenuAction::Close => {
                        self.clear_slot_focus(4);
                        self.save_menu = None;
                        self.save_screen = None;
                    }
                }
            }
            6 => match panel_lobby::handle_lobby_click(name, &mut self.lobby) {
                panel_lobby::LobbyAction::SelectBookmark(_)
                | panel_lobby::LobbyAction::SelectCountry(_) => {
                    self.rebuild_lobby_screen();
                }
                panel_lobby::LobbyAction::StartGame { .. } => {
                    // Pull the full selection (tag, date, bookmark, country)
                    // so the campaign starts from the bookmark's historical
                    // world state, not just the tag/date.
                    let start = self.lobby.start_request();
                    self.view.set_player_tag(start.tag);
                    self.unit_sel.selected_ids.clear();
                    self.selected_battle = None;
                    if let Some((d, h)) = m1_ui::parse_bookmark_date(&start.date) {
                        // Re-execute the start state at the bookmark date and
                        // reset BOTH the view clock and the persistent runner
                        // clock; otherwise the next tick_hour overwrites the
                        // view date with the runner's old one.
                        if let Err(e) = self.view.start_campaign_at(d, h) {
                            eprintln!("lobby start failed: {e}");
                        }
                        self.hour_offset = h as i64;
                        if let Some(r) = self.view.runner_mut() {
                            r.date = d;
                            r.hour = h;
                        }
                    }
                    self.clock.set_paused(true);
                    self.clock.reset_accumulator();
                    self.lobby_screen = None;
                    self.map_units_dirty = true;
                    self.rebuild_all_screens();
                }
                panel_lobby::LobbyAction::Close => {
                    self.clear_slot_focus(6);
                    self.lobby_screen = None;
                    self.map_units_dirty = true;
                }
                panel_lobby::LobbyAction::None => {}
            },
            2 => {
                let panel_name = self.active_panel.as_ref().map(|(n, _, _)| n.clone());
                if let Some(pname) = panel_name {
                    let mut panels = m1_ui::PanelStates {
                        focus: &mut self.focus_panel,
                        tech: &mut self.tech_panel,
                        prod: &mut self.prod_panel,
                        constr: &mut self.const_panel,
                        pol: &mut self.pol_panel,
                        dec: &mut self.dec_panel,
                        deploy: &mut self.deploy_panel,
                        diplo: &mut self.diplo_panel,
                        m3: &mut self.m3_panels,
                        army_tab: self.army_tab,
                        selected_battle: self.selected_battle,
                    };
                    match m1_ui::handle_active_panel_click(&pname, name, &mut self.view, &mut panels)
                    {
                        m1_ui::PanelClickOutcome::Rebuild { rebuild_topbar } => {
                            self.sync_war_map_lut();
                            self.map_units_dirty = true;
                            self.models_3d_dirty = true;
                            if rebuild_topbar {
                                self.rebuild_topbar();
                            }
                            self.rebuild_active_panel();
                            return;
                        }
                        m1_ui::PanelClickOutcome::OpenPanel(next) => {
                            self.open_window(next);
                            return;
                        }
                        m1_ui::PanelClickOutcome::ClosePanel => {
                            self.clear_slot_focus(2);
                            self.active_panel = None;
                            return;
                        }
                        m1_ui::PanelClickOutcome::Unhandled => {}
                    }
                }
                let action = ui_state::route_button_click(name);
                self.handle_action(action, event_loop);
            }
            7 => {
                let shift = self.modifiers.shift_key();
                match m2_ui::handle_overlay_click(
                    name,
                    &self.map_divs_cache,
                    &mut self.unit_sel,
                    shift,
                ) {
                    map_units::MapUnitClickResult::SelectedDivisions(_) => {
                        self.map_units_dirty = true;
                    }
                    map_units::MapUnitClickResult::OpenBattle(bid) => {
                        self.selected_battle = Some(bid);
                        self.open_window("landcombatview");
                    }
                    map_units::MapUnitClickResult::None => {}
                }
            }
            _ => {
                let action = ui_state::route_button_click(name);
                self.handle_action(action, event_loop);
            }
        }
    }

    fn handle_action(&mut self, action: UiAction, event_loop: &ActiveEventLoop) -> bool {
        match action {
            UiAction::TogglePanel(name) => {
                let same = self
                    .active_panel
                    .as_ref()
                    .map(|(n, _, _)| n == name)
                    .unwrap_or(false);
                self.clear_slot_focus(2);
                if same {
                    self.active_panel = None;
                } else if let Some((s, m)) = self.build_slot(name) {
                    self.active_panel = Some((name.to_string(), s, m));
                }
                true
            }
            UiAction::ToggleArmyTab(tab) => {
                let same = self
                    .active_panel
                    .as_ref()
                    .map(|(n, _, _)| n == "countryarmyview")
                    .unwrap_or(false)
                    && self.army_tab == tab;
                self.clear_slot_focus(2);
                if same {
                    self.active_panel = None;
                } else {
                    self.army_tab = tab;
                    if let Some((s, m)) = self.build_slot("countryarmyview") {
                        self.active_panel = Some(("countryarmyview".to_string(), s, m));
                    }
                }
                true
            }
            UiAction::ToggleModal(name) => {
                let was_menu = self
                    .modal
                    .as_ref()
                    .map(|(n, _, _)| n == "ingamemenu")
                    .unwrap_or(false);
                let same = self
                    .modal
                    .as_ref()
                    .map(|(n, _, _)| n == name)
                    .unwrap_or(false);
                self.clear_slot_focus(3);
                if same {
                    self.modal = None;
                    if was_menu {
                        self.resume_after_menu();
                    }
                } else {
                    if was_menu {
                        // Replacing the menu with another modal: stay paused,
                        // but forget the state we would have restored.
                        self.menu_prev_paused = None;
                    }
                    if let Some((s, m)) = self.build_slot(name) {
                        if name == "ingamemenu" {
                            self.pause_for_menu();
                        }
                        self.modal = Some((name.to_string(), s, m));
                    }
                }
                true
            }
            UiAction::OpenSaveMenu => {
                self.clear_slot_focus(3);
                // The menu is replaced by the save screen: stay paused but drop
                // the pause state we would otherwise restore on close.
                self.menu_prev_paused = None;
                self.modal = None;
                self.save_menu = Some(save_ui::SaveMenuState::open(
                    save_ui::SaveMenuMode::Save,
                    save_ui::default_save_dir(),
                ));
                self.rebuild_save_screen();
                true
            }
            UiAction::OpenLoadMenu => {
                self.clear_slot_focus(3);
                self.menu_prev_paused = None;
                self.modal = None;
                self.save_menu = Some(save_ui::SaveMenuState::open(
                    save_ui::SaveMenuMode::Load,
                    save_ui::default_save_dir(),
                ));
                self.rebuild_save_screen();
                true
            }
            UiAction::OpenLobby => {
                self.clear_slot_focus(3);
                self.modal = None;
                self.save_menu = None;
                self.save_screen = None;
                self.clock.set_paused(true);
                self.lobby.active = !self.lobby.active;
                if self.lobby.active {
                    self.lobby.selected_tag = self.view.player_tag().to_string();
                }
                self.map_units_dirty = true;
                self.rebuild_lobby_screen();
                self.rebuild_topbar();
                true
            }
            UiAction::ToggleMusic => {
                self.music_open = !self.music_open;
                self.rebuild_topbar();
                true
            }
            UiAction::MusicTogglePlay => {
                self.audio.toggle_music();
                self.rebuild_topbar();
                true
            }
            UiAction::MusicNextTrack => {
                self.audio.next_track();
                self.rebuild_topbar();
                true
            }
            UiAction::TogglePause => {
                self.clock.toggle_pause();
                self.last_sim_tick = std::time::Instant::now();
                self.rebuild_topbar();
                true
            }
            UiAction::SpeedDelta(delta) => {
                let prev = self.clock.speed();
                let next = self.clock.adjust_speed(delta);
                if next == prev {
                    return false;
                }
                self.rebuild_topbar();
                true
            }
            UiAction::SetSpeed(spd) => {
                let prev = self.clock.speed();
                self.clock.set_speed(spd);
                if self.clock.speed() == prev {
                    return false;
                }
                self.rebuild_topbar();
                true
            }
            UiAction::SetMapMode(mode) => {
                let next = mode.min(2);
                if next == self.map_mode {
                    return false;
                }
                self.map_mode = next;
                self.rebuild_mapmodes();
                true
            }
            UiAction::CloseTop => {
                if self.save_menu.is_some() {
                    self.clear_slot_focus(4);
                    self.save_menu = None;
                    self.save_screen = None;
                    true
                } else if self.lobby.active {
                    self.clear_slot_focus(6);
                    self.lobby.active = false;
                    self.lobby_screen = None;
                    self.map_units_dirty = true;
                    true
                } else if self.modal.is_some() {
                    let was_menu = self
                        .modal
                        .as_ref()
                        .map(|(n, _, _)| n == "ingamemenu")
                        .unwrap_or(false);
                    self.clear_slot_focus(3);
                    self.modal = None;
                    if was_menu {
                        self.resume_after_menu();
                    }
                    true
                } else if self.active_panel.is_some() {
                    self.clear_slot_focus(2);
                    self.active_panel = None;
                    true
                } else if !self.unit_sel.selected_ids.is_empty() {
                    self.unit_sel.selected_ids.clear();
                    self.map_units_dirty = true;
                    true
                } else {
                    false
                }
            }
            UiAction::Quit => {
                event_loop.exit();
                false
            }
            UiAction::None => false,
        }
    }

    fn pick_province(&mut self, px: f64, py: f64) -> bool {
        let (_, _, sw, sh) = self.viewport();
        let (origin, dir) = self.cam.ray(px as f32, py as f32, sw, sh);
        let Some((tx, tz)) = camera::pick_heightfield(origin, dir, &self.terr) else {
            return false;
        };
        self.view.select(tx, tz);
        self.selected_pid = self.view.selected_pid;
        eprintln!(
            "{:04}-{:02}-{:02} — {}",
            self.view.date.y, self.view.date.m, self.view.date.d, self.view.last_report
        );
        if self.lobby.active {
            if let Some(owner) = self.view.selected_owner().map(str::to_string) {
                self.lobby.selected_tag = owner;
                self.rebuild_lobby_screen();
            }
            return true;
        }
        if let Some(line_id) = self.deploy_panel.picking_location_for.take() {
            if self.selected_pid != 0 {
                let tag = self.view.player_tag().to_string();
                if let Some(q) = self.view.war.queues.get_mut(&tag) {
                    q.set_target_province(line_id, self.selected_pid);
                }
                self.rebuild_active_panel();
                return true;
            }
        }
        let construction_open = self
            .active_panel
            .as_ref()
            .map(|(n, _, _)| n == "countryconstructionsview")
            .unwrap_or(false);
        if construction_open {
            if let Some(kind) = self.const_panel.selected_building.clone() {
                if let Some(st) = self.view.state_info_for_province(self.selected_pid) {
                    if st.owner.as_deref() == Some(self.view.player_tag()) {
                        if let Err(e) = self.view.apply_player_command(
                            cw_world::PlayerCommand::QueueConstruction {
                                state_id: st.id as u32,
                                kind,
                            },
                        ) {
                            eprintln!("QueueConstruction failed: {e}");
                        } else {
                            self.rebuild_topbar();
                            self.rebuild_active_panel();
                            return true;
                        }
                    }
                }
            }
        }
        if self.selected_pid != 0 && self.view.state_info_for_province(self.selected_pid).is_some()
        {
            self.open_window("countrystateview");
        }
        true
    }
}

fn dump_screen(name: &str, screen: &Screen, cache_len: usize) {
    eprintln!(
        "dump {name}: {} widgets, {} quads ({} text), {} cached gpu textures",
        screen.widgets.len(),
        screen.quads.len(),
        screen.text_quads,
        cache_len,
    );
    for w in screen.widgets.iter().take(40) {
        let (x, y, ww, wh) = w.rect;
        eprintln!(
            "  w {:<28} {:<20} rect({:.0},{:.0},{:.0},{:.0}) quads={} frames={}",
            w.name, w.kind, x, y, ww, wh, w.quads.len(), w.frames
        );
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window: &'static Window = Box::leak(Box::new(
            event_loop
                .create_window(
                    Window::default_attributes().with_title("cw-gui — clausewitz-rs"),
                )
                .expect("create window"),
        ));
        self.window = Some(window);

        let pending = self.pending_init.take().expect("pending GPU init");
        let (gpu, tex_cache) = gpu_init::init_gpu(
            window,
            &mut self.view,
            &mut self.terr,
            &pending.markers,
            pending.preloaded,
            pending.terrain_mesh,
            pending.river_mesh,
        )
        .expect("gpu init");
        match models_3d::InstancedModelRenderer::load(
            &gpu.device,
            &gpu.queue,
            gpu.surface_config.format,
            &self.game_dir,
        ) {
            Ok(renderer) => self.models_3d = Some(renderer),
            Err(e) => eprintln!("models_3d init skipped: {e}"),
        }
        self.models_3d_dirty = true;
        self.gpu = Some(gpu);
        self.tex_cache = Some(tex_cache);

        self.rebuild_all_screens();
        if let Some(win_name) = self.flags.window.clone() {
            self.open_window(&win_name);
        }
        if self.flags.dump {
            let ntex = self.tex_cache.as_ref().map(|c| c.len()).unwrap_or(0);
            if let Some((s, _)) = &self.topbar {
                dump_screen("topbar", s, ntex);
            }
            if let Some((name, s, _)) = &self.active_panel {
                dump_screen(name, s, ntex);
            }
            if let Some((name, s, _)) = &self.modal {
                dump_screen(name, s, ntex);
            }
        }
        window.request_redraw();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some(gpu) = &mut self.gpu {
                    gpu.resize(size);
                }
                self.rebuild_all_screens();
                if let Some(w) = self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(m) => {
                self.modifiers = m.state();
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = (position.x, position.y);
                let mut moved_cam = false;
                // Box-select marquee: track the current corner, never pan.
                if self.unit_sel.box_drag_start.is_some() {
                    self.unit_sel.box_drag_cur = Some((position.x as f32, position.y as f32));
                    self.map_units_dirty = true;
                    moved_cam = true;
                }
                if let Some((lx, ly)) = self.focus_drag {
                    let (dx, dy) = ((position.x - lx) as f32, (position.y - ly) as f32);
                    self.focus_panel.pan_by(dx, dy);
                    self.focus_drag = Some((position.x, position.y));
                    self.rebuild_active_panel();
                    moved_cam = true;
                }
                if let Some((sx, sy, lx, ly)) = self.drag {
                    let (dx, dy) = (position.x - lx, position.y - ly);
                    let f = self.cam.flat_fwd();
                    let r = [-f[1], f[0]];
                    let s = 0.6 * self.cam.zoomlevel() + 0.08;
                    self.cam.pos[0] -= (dx as f32 * r[0] + dy as f32 * f[0]) * s;
                    self.cam.pos[2] -= (dx as f32 * r[1] + dy as f32 * f[1]) * s;
                    self.cam.target_pos[0] = self.cam.pos[0];
                    self.cam.target_pos[2] = self.cam.pos[2];
                    let gh = self
                        .terr
                        .height_at(self.cam.pos[0] as u32, self.cam.pos[2] as u32);
                    self.cam.clamp_to_map(gh);
                    self.drag = Some((sx, sy, position.x, position.y));
                    moved_cam = true;
                }
                // A right-button press only becomes a rotation after the
                // pointer has moved past the click threshold; below it the
                // release is a move order instead.
                if let Some((sx, sy, yaw0, pitch0)) = self.right_click_start {
                    if self.rotate.is_none()
                        && (position.x - sx).hypot(position.y - sy) >= 5.0
                        && !self.hit_any_ui(sx as f32, sy as f32)
                    {
                        self.rotate = Some((sx, sy, yaw0, pitch0));
                    }
                }
                if let Some((lx, ly, yaw0, pitch0)) = self.rotate {
                    self.cam.yaw = yaw0 + ((position.x - lx) as f32) * 0.005;
                    self.cam.pitch =
                        (pitch0 + ((position.y - ly) as f32) * 0.004).clamp(0.12, 1.5);
                    // Manual rotation wins over the height→pitch glide.
                    self.cam_gliding = false;
                    moved_cam = true;
                }
                if moved_cam {
                    self.map_units_dirty = true;
                }
                if moved_cam || self.update_hover() {
                    if let Some(w) = self.window {
                        w.request_redraw();
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => {
                    let (x, y) = (self.cursor.0 as f32, self.cursor.1 as f32);
                    if let Some(hit) = self.hit_button(x, y) {
                        self.pressed = Some(hit);
                        self.set_widget_state(Some(hit), 2);
                        if let Some(w) = self.window {
                            w.request_redraw();
                        }
                    } else if self
                        .active_panel
                        .as_ref()
                        .map(|(n, s, _)| n == "focus_tree" && s.widget_at(x, y).is_some())
                        .unwrap_or(false)
                        && self.event_modal.is_none()
                        && self.save_screen.is_none()
                        && self.modal.is_none()
                    {
                        self.focus_drag = Some((self.cursor.0, self.cursor.1));
                    } else if !self.hit_any_ui(x, y) {
                        if self.modifiers.shift_key() || self.lobby.active {
                            // Shift+drag (and lobby browsing) keeps the old
                            // camera pan; a plain left-drag box-selects.
                            self.drag =
                                Some((self.cursor.0, self.cursor.1, self.cursor.0, self.cursor.1));
                        } else {
                            self.unit_sel.box_drag_start = Some((x, y));
                            self.unit_sel.box_drag_cur = Some((x, y));
                            self.map_units_dirty = true;
                            if let Some(w) = self.window {
                                w.request_redraw();
                            }
                        }
                    }
                }
                (MouseButton::Left, ElementState::Released) => {
                    let mut redraw = false;
                    self.focus_drag = None;
                    if let Some((slot, idx)) = self.pressed.take() {
                        let still_over = self.hit_button(self.cursor.0 as f32, self.cursor.1 as f32)
                            == Some((slot, idx));
                        self.set_widget_state(Some((slot, idx)), if still_over { 3 } else { 0 });
                        if still_over {
                            if let Some(action) = self
                                .screen_ref(slot)
                                .and_then(|s| s.widgets.get(idx))
                                .map(|w| w.action_key().to_string())
                            {
                                self.handle_widget_click(slot, &action, event_loop);
                            }
                        }
                        redraw = true;
                    } else if let (Some(p0), Some(p1)) = (
                        self.unit_sel.box_drag_start.take(),
                        self.unit_sel.box_drag_cur.take(),
                    ) {
                        let moved = (p1.0 - p0.0).hypot(p1.1 - p0.1);
                        if moved < 5.0 {
                            // Empty-map click: drop any unit selection, then
                            // fall through to the usual province pick.
                            if !self.unit_sel.selected_ids.is_empty() {
                                self.unit_sel.selected_ids.clear();
                                self.map_units_dirty = true;
                                redraw = true;
                            }
                            redraw |= self.pick_province(self.cursor.0, self.cursor.1);
                        } else if !self.lobby.active {
                            let (_, _, vw, vh) = self.viewport();
                            let vp_cm =
                                self.cam.view_proj((vw / vh.max(1.0)).max(0.01)).col_major();
                            let picked = map_units::select_units_in_box(
                                &self.map_divs_cache,
                                vp_cm,
                                vw,
                                vh,
                                p0,
                                p1,
                            );
                            if self.modifiers.shift_key() {
                                for id in picked {
                                    if !self.unit_sel.selected_ids.contains(&id) {
                                        self.unit_sel.selected_ids.push(id);
                                    }
                                }
                            } else {
                                self.unit_sel.selected_ids = picked;
                            }
                            self.map_units_dirty = true;
                            redraw = true;
                        } else {
                            redraw = true;
                        }
                    } else if let Some((sx, sy, _, _)) = self.drag.take() {
                        if (self.cursor.0 - sx).hypot(self.cursor.1 - sy) < 5.0 {
                            redraw = self.pick_province(self.cursor.0, self.cursor.1);
                        }
                    }
                    if redraw {
                        if let Some(w) = self.window {
                            w.request_redraw();
                        }
                    }
                }
                (MouseButton::Right, ElementState::Pressed) => {
                    // Cancelling an in-flight marquee takes priority.
                    let had_box = self.unit_sel.box_drag_start.take().is_some()
                        | self.unit_sel.box_drag_cur.take().is_some();
                    if had_box {
                        self.map_units_dirty = true;
                        if let Some(w) = self.window {
                            w.request_redraw();
                        }
                    } else if !self.any_widget_at(self.cursor.0 as f32, self.cursor.1 as f32) {
                        // Record the anchor only; rotation starts after the
                        // pointer passes the click threshold (see CursorMoved).
                        self.right_click_start =
                            Some((self.cursor.0, self.cursor.1, self.cam.yaw, self.cam.pitch));
                    }
                }
                (MouseButton::Right, ElementState::Released) => {
                    self.rotate = None;
                    if let Some((sx, sy, _, _)) = self.right_click_start.take() {
                        let moved = (self.cursor.0 - sx).hypot(self.cursor.1 - sy);
                        if moved < 5.0
                            && !self.any_widget_at(self.cursor.0 as f32, self.cursor.1 as f32)
                        {
                            if self.unit_sel.selected_ids.is_empty() {
                                eprintln!("move order: no units selected");
                            } else if self.order_selected_units_to(self.cursor.0, self.cursor.1) {
                                if let Some(w) = self.window {
                                    w.request_redraw();
                                }
                            } else {
                                eprintln!("move order: no valid destination");
                            }
                        }
                    }
                }
                (MouseButton::Middle, ElementState::Pressed) => {
                    self.rotate = Some((
                        self.cursor.0,
                        self.cursor.1,
                        self.cam.yaw,
                        self.cam.pitch,
                    ));
                }
                (MouseButton::Middle, ElementState::Released) => {
                    self.rotate = None;
                }
                _ => {}
            },
            WindowEvent::MouseWheel { delta, .. } => {
                let d = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
                };
                let (cx, cy) = (self.cursor.0 as f32, self.cursor.1 as f32);
                let panel_under_cursor = self
                    .active_panel
                    .as_ref()
                    .and_then(|(n, s, _)| s.widget_at(cx, cy).map(|_| n.clone()));
                let mut handled_by_panel = false;
                if let Some(pname) = panel_under_cursor {
                    let mut panels = m1_ui::PanelStates {
                        focus: &mut self.focus_panel,
                        tech: &mut self.tech_panel,
                        prod: &mut self.prod_panel,
                        constr: &mut self.const_panel,
                        pol: &mut self.pol_panel,
                        dec: &mut self.dec_panel,
                        deploy: &mut self.deploy_panel,
                        diplo: &mut self.diplo_panel,
                        m3: &mut self.m3_panels,
                        army_tab: self.army_tab,
                        selected_battle: self.selected_battle,
                    };
                    if m1_ui::handle_panel_wheel(&pname, d, self.modifiers.shift_key(), &mut panels)
                    {
                        self.rebuild_active_panel();
                        handled_by_panel = true;
                    }
                }
                if !handled_by_panel
                    && !self.any_widget_at(self.cursor.0 as f32, self.cursor.1 as f32)
                {
                    let (_, _, sw, sh) = self.viewport();
                    let sw = sw.max(1.0);
                    let sh = sh.max(1.0);
                    let ndc_x = (cx / sw) * 2.0 - 1.0;
                    let ndc_y = 1.0 - (cy / sh) * 2.0;
                    self.cam.zoom_at(-d * 0.65, ndc_x, ndc_y, sw / sh);
                    let gh = self
                        .terr
                        .height_at(self.cam.pos[0] as u32, self.cam.pos[2] as u32);
                    self.cam.clamp_to_map(gh);
                    self.cam_gliding = true;
                    self.map_units_dirty = true;
                }
                if let Some(w) = self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.state != ElementState::Pressed {
                    return;
                }
                let PhysicalKey::Code(code) = event.physical_key else {
                    return;
                };
                let shift = self.modifiers.shift_key();
                let ctrl = self.modifiers.control_key();
                let camera_key = matches!(
                    code,
                    KeyCode::ArrowUp
                        | KeyCode::ArrowDown
                        | KeyCode::ArrowLeft
                        | KeyCode::ArrowRight
                        | KeyCode::PageUp
                        | KeyCode::PageDown
                );
                // Key auto-repeat must never re-toggle state (pause, panels);
                // it is only meaningful for continuous camera movement.
                if event.repeat && !(camera_key && !shift) {
                    return;
                }
                let changed = if code == KeyCode::Escape {
                    self.handle_escape()
                } else if let Some(action) = ui_state::route_key_shortcut(code, shift, ctrl) {
                    self.handle_action(action, event_loop)
                } else {
                    // WASD stay reserved for panel hotkeys
                    // (ui_state::route_key_shortcut); the camera is driven by
                    // the arrow keys, screen-edge scrolling, and the wheel.
                    match code {
                        KeyCode::ArrowRight if shift => {
                            self.view.tick_days(1);
                            self.sync_war_map_lut();
                            self.map_units_dirty = true;
                            self.models_3d_dirty = true;
                            self.rebuild_topbar();
                            self.rebuild_active_panel();
                            if !self.view.pending_events().is_empty() {
                                self.clock.set_paused(true);
                                self.rebuild_event_modal();
                                self.rebuild_topbar();
                            }
                            if self.view.war.active_peace.is_some() {
                                self.clock.set_paused(true);
                                self.rebuild_peace_modal();
                            }
                            true
                        }
                        KeyCode::ArrowLeft if shift => {
                            self.view.tick_days(-1);
                            self.map_units_dirty = true;
                            self.models_3d_dirty = true;
                            self.rebuild_topbar();
                            self.rebuild_active_panel();
                            true
                        }
                        KeyCode::ArrowRight => self.pan_camera(1.0, 0.0),
                        KeyCode::ArrowLeft => self.pan_camera(-1.0, 0.0),
                        KeyCode::ArrowUp => self.pan_camera(0.0, 1.0),
                        KeyCode::ArrowDown => self.pan_camera(0.0, -1.0),
                        KeyCode::PageUp => self.key_zoom_camera(-1.0),
                        KeyCode::PageDown => self.key_zoom_camera(1.0),
                        KeyCode::Period => {
                            self.view.tick_days(7);
                            self.sync_war_map_lut();
                            self.map_units_dirty = true;
                            self.models_3d_dirty = true;
                            self.rebuild_topbar();
                            self.rebuild_active_panel();
                            if !self.view.pending_events().is_empty() {
                                self.clock.set_paused(true);
                                self.rebuild_event_modal();
                                self.rebuild_topbar();
                            }
                            if self.view.war.active_peace.is_some() {
                                self.clock.set_paused(true);
                                self.rebuild_peace_modal();
                            }
                            true
                        }
                        KeyCode::Comma => {
                            self.view.tick_days(30);
                            self.sync_war_map_lut();
                            self.map_units_dirty = true;
                            self.models_3d_dirty = true;
                            self.rebuild_topbar();
                            self.rebuild_active_panel();
                            if !self.view.pending_events().is_empty() {
                                self.clock.set_paused(true);
                                self.rebuild_event_modal();
                                self.rebuild_topbar();
                            }
                            if self.view.war.active_peace.is_some() {
                                self.clock.set_paused(true);
                                self.rebuild_peace_modal();
                            }
                            true
                        }
                        KeyCode::BracketRight => {
                            self.hour_offset = (self.hour_offset + 1).rem_euclid(24);
                            self.view.hour = self.hour_offset as u8;
                            self.rebuild_topbar();
                            true
                        }
                        KeyCode::BracketLeft => {
                            self.hour_offset = (self.hour_offset - 1).rem_euclid(24);
                            self.view.hour = self.hour_offset as u8;
                            self.rebuild_topbar();
                            true
                        }
                        KeyCode::Digit1 => self.handle_action(UiAction::SetSpeed(1), event_loop),
                        KeyCode::Digit2 => self.handle_action(UiAction::SetSpeed(2), event_loop),
                        KeyCode::Digit3 => self.handle_action(UiAction::SetSpeed(3), event_loop),
                        KeyCode::Digit4 => self.handle_action(UiAction::SetSpeed(4), event_loop),
                        KeyCode::Digit5 => self.handle_action(UiAction::SetSpeed(5), event_loop),
                        KeyCode::Home => {
                            self.cam = Camera::new(self.view.width as f32, self.view.height as f32);
                            self.map_units_dirty = true;
                            true
                        }
                        _ => false,
                    }
                };
                if changed {
                    if let Some(w) = self.window {
                        w.request_redraw();
                    }
                }
            }
            WindowEvent::Focused(false) | WindowEvent::CursorLeft { .. } => {
                // Losing focus or leaving the window must not leave a drag or a
                // pressed button latched forever.
                self.drag = None;
                self.rotate = None;
                self.right_click_start = None;
                self.focus_drag = None;
                self.unit_sel.box_drag_start = None;
                self.unit_sel.box_drag_cur = None;
                if let Some((slot, idx)) = self.pressed.take() {
                    self.set_widget_state(Some((slot, idx)), 0);
                }
                self.map_units_dirty = true;
                if let Some(w) = self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                if self.window.is_none() {
                    return;
                }
                let (shot_saved, game_hours) = draw(self);
                if shot_saved {
                    event_loop.exit();
                } else if !self.daynight.is_settled(game_hours) || self.cam_gliding {
                    if let Some(w) = self.window {
                        w.request_redraw();
                    }
                }
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = std::time::Instant::now();
        let dt = now.duration_since(self.last_sim_tick);
        self.last_sim_tick = now;
        let dt_secs = dt.as_secs_f32().min(camera::MAX_FRAME_DT);

        self.audio.poll_next_track();

        let mut need_redraw = false;
        if self.cam_gliding {
            self.cam_gliding = self.cam.step(dt_secs);
            self.map_units_dirty = true;
            need_redraw = true;
        }

        // Screen-edge scrolling (`CEU3Camera::HandleInput` 6 px margin):
        // only while the cursor sits at a viewport edge and no modal, menu
        // or panel owns it. Keeps waking at frame rate so the map glides
        // continuously while the pointer rests at the edge.
        let (_, _, vw, vh) = self.viewport();
        let (cx, cy) = (self.cursor.0 as f32, self.cursor.1 as f32);
        let edge_blocked = self.modal.is_some()
            || self.save_menu.is_some()
            || self.lobby.active
            || self.event_modal.is_some()
            || self.peace_modal.is_some()
            || self
                .active_panel
                .as_ref()
                .map(|(_, s, _)| s.widget_at(cx, cy).is_some())
                .unwrap_or(false)
            || self
                .mapmodes
                .as_ref()
                .map(|(s, _)| s.widget_at(cx, cy).is_some())
                .unwrap_or(false);
        let edge_active = !edge_blocked
            && self.drag.is_none()
            && self.rotate.is_none()
            && self.focus_drag.is_none()
            && cx > 0.0
            && cy > 0.0
            && cx < vw
            && cy < vh
            && (cx < camera::EDGE_SCROLL_MARGIN_PX
                || cx > vw - camera::EDGE_SCROLL_MARGIN_PX
                || cy < camera::EDGE_SCROLL_MARGIN_PX
                || cy > vh - camera::EDGE_SCROLL_MARGIN_PX);
        if edge_active && self.cam.edge_scroll((cx, cy), (vw, vh), dt_secs) {
            self.map_units_dirty = true;
            need_redraw = true;
        }

        if !self.clock.is_paused() && self.window.is_some() {
            need_redraw = true;
            match self.clock.advance(dt, &mut self.view) {
                Ok(report) if report.hours_ticked > 0 => {
                    self.hour_offset = self.view.hour as i64;
                    self.sync_war_map_lut();
                    self.map_units_dirty = true;
                    self.models_3d_dirty = true;
                    if !self.view.pending_events().is_empty() {
                        self.clock.set_paused(true);
                        self.rebuild_event_modal();
                    }
                    if self.view.war.active_peace.is_some() && self.peace_modal.is_none() {
                        self.clock.set_paused(true);
                        self.rebuild_peace_modal();
                    }
                    self.rebuild_topbar();
                    self.rebuild_active_panel();
                }
                Ok(_) => {}
                Err(e) => {
                    eprintln!("sim tick failed: {e}");
                    self.clock.set_paused(true);
                    self.rebuild_topbar();
                }
            }
        }

        if need_redraw {
            if let Some(w) = self.window {
                w.request_redraw();
            }
        }

        let frame_wait = std::time::Duration::from_millis(16);
        match (self.clock.next_tick_wait(), self.cam_gliding || edge_active) {
            (None, false) => event_loop.set_control_flow(ControlFlow::Wait),
            (None, true) => event_loop.set_control_flow(ControlFlow::WaitUntil(now + frame_wait)),
            (Some(wait), _) => {
                event_loop.set_control_flow(ControlFlow::WaitUntil(now + wait.min(frame_wait)))
            }
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct WaterUniforms {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    hour_sun: [f32; 4],
    sun_pos: [f32; 4],
    map_size: [f32; 4],
    time: [f32; 4],
    sun_diffuse: [f32; 4],
    moon_diffuse: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct RiverUniforms {
    view_proj: [[f32; 4]; 4],
    cam_pos: [f32; 4],
    hour_sun: [f32; 4],
    map_size: [f32; 4],
    time: [f32; 4],
}

/// Render one frame inside a single render pass.
/// Returns `(shot_saved, game_hours)`.
fn draw(app: &mut App) -> (bool, i64) {
    let game_hours =
        daynight::days_from_civil(app.view.date.y, app.view.date.m, app.view.date.d) * 24
            + app.hour_offset;
    if app.window.is_none() || app.gpu.is_none() {
        return (false, game_hours);
    }
    if app.map_units_dirty {
        app.rebuild_map_units_overlay();
    }
    if app.models_3d_dirty {
        if let (Some(gpu), Some(models)) = (app.gpu.as_ref(), app.models_3d.as_mut()) {
            let (land, naval) = m3_ui::build_model_instances(&app.view, &app.terr);
            models.update_instances(&gpu.device, &gpu.queue, &land, &naval);
        }
        app.models_3d_dirty = false;
    }
    let (Some(gpu), Some(window)) = (app.gpu.as_ref(), app.window) else {
        return (false, game_hours);
    };
    let size = window.inner_size();
    let (sw, sh) = (size.width.max(1), size.height.max(1));
    let view_proj = app.cam.view_proj(sw as f32 / sh as f32);
    let vp_cm = view_proj.col_major();

    let now = std::time::Instant::now();
    let dt = app
        .last_frame
        .map(|t| now.duration_since(t).as_secs_f32())
        .unwrap_or(1.0 / 60.0)
        .min(camera::MAX_FRAME_DT);
    app.last_frame = Some(now);
    app.elapsed += dt;
    app.daynight.update(dt, game_hours);
    let hour_sun = app.daynight.hour_sun_dir();

    let map_w = app.view.width as f32;
    let map_h = app.view.height as f32;
    let sun_x = (render::GMT_OFFSET + (0.5 - hour_sun[0]) * map_w).rem_euclid(map_w);
    let moon_x = (sun_x + map_w * 0.5).rem_euclid(map_w);
    let sun_pos = [sun_x, moon_x, sun_x, moon_x];
    let eye = app.cam.eye();
    let cam_pos = [eye[0], eye[1], eye[2], 0.0];
    let time = [app.elapsed, render::WATER_TIME_SCALE, 0.0, 0.0];

    let terrain_u = TerrainUniforms {
        view_proj: vp_cm,
        cam_pos,
        hour_sun,
        sun_pos,
        map_mode_sel: [map_w, map_h, app.map_mode as f32, app.view.selected_pid as f32],
        mode_params: [
            app.view.selected_owner_idx() as f32,
            app.view.selected_state() as f32,
            terrain::WATER_COLOR_LIGHTNESS,
            terrain::COLORMAP_OVERLAY_STRENGTH,
        ],
        map_params: [
            app.view.width.next_power_of_two() as f32,
            app.view.height.next_power_of_two() as f32,
            terrain::TERRAIN_TILE_FREQ,
            render::HDR_RANGE,
        ],
        sun_diffuse: render::SUN_DIFFUSE,
        moon_diffuse: render::MOON_DIFFUSE,
        time,
    };
    gpu.queue
        .write_buffer(&gpu.terrain_buf, 0, bytemuck::bytes_of(&terrain_u));

    let water_u = WaterUniforms {
        view_proj: vp_cm,
        cam_pos,
        hour_sun,
        sun_pos,
        map_size: terrain_u.map_mode_sel,
        time,
        sun_diffuse: render::SUN_DIFFUSE,
        moon_diffuse: render::MOON_DIFFUSE,
    };
    gpu.queue
        .write_buffer(&gpu.water_buf, 0, bytemuck::bytes_of(&water_u));

    let river_u = RiverUniforms {
        view_proj: vp_cm,
        cam_pos,
        hour_sun,
        map_size: terrain_u.map_mode_sel,
        time,
    };
    gpu.queue
        .write_buffer(&gpu.river_buf, 0, bytemuck::bytes_of(&river_u));

    let f2 = app.cam.flat_fwd();
    let fl = (f2[0] * f2[0] + f2[1] * f2[1]).sqrt().max(1e-6);
    let r = [-f2[1] / fl, f2[0] / fl];
    let marker_s = app.cam.pos[1] * 0.004 + 1.5;
    let marker_u = MarkerUniforms {
        view_proj: vp_cm,
        right_and_size: [r[0], r[1], marker_s, marker_s * 1.4],
    };
    gpu.queue
        .write_buffer(&gpu.marker_buf, 0, bytemuck::bytes_of(&marker_u));

    // Sync any dirty retained UI meshes before beginning the render pass.
    if !app.lobby.active {
        if let Some((screen, mesh)) = app.map_units_screen.as_mut() {
            mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
        }
    }
    if let Some((screen, mesh)) = app.topbar.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((screen, mesh)) = app.mapmodes.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((_, screen, mesh)) = app.active_panel.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((_, screen, mesh)) = app.modal.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((screen, mesh)) = app.save_screen.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((screen, mesh)) = app.lobby_screen.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((screen, mesh)) = app.event_modal.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((screen, mesh)) = app.peace_modal.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }
    if let Some((screen, mesh)) = app.tooltip.as_mut() {
        mesh.sync(&gpu.device, &gpu.queue, screen, sw, sh);
    }

    let frame = match gpu.surface.get_current_texture() {
        Ok(f) => f,
        Err(_) => return (false, game_hours),
    };
    let view = frame
        .texture
        .create_view(&wgpu::TextureViewDescriptor::default());
    let mut enc = gpu.device.create_command_encoder(&Default::default());

    {
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("main pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });

        if !app.flags.ui_only {
            let frustum = terrain::Frustum::from_view_proj(vp_cm);
            pass.set_pipeline(&gpu.terrain_pipeline);
            pass.set_bind_group(0, &gpu.terrain_bind, &[]);
            pass.set_vertex_buffer(0, gpu.terrain_vbuf.slice(..));
            pass.set_index_buffer(gpu.terrain_ibuf.slice(..), wgpu::IndexFormat::Uint16);
            for c in &gpu.terrain_chunks {
                if frustum.intersects_aabb(c.min, c.max) {
                    let range = if c.flat {
                        terrain::FLAT_INDEX_OFFSET
                            ..terrain::FLAT_INDEX_OFFSET + terrain::FLAT_INDEX_COUNT
                    } else {
                        0..terrain::FULL_INDEX_COUNT
                    };
                    pass.draw_indexed(range, c.base_vertex, 0..1);
                }
            }

            if !app.flags.no_water && gpu.water_indices > 0 {
                pass.set_pipeline(&gpu.water_pipeline);
                pass.set_bind_group(0, &gpu.water_bind, &[]);
                pass.set_vertex_buffer(0, gpu.water_vbuf.slice(..));
                pass.set_index_buffer(gpu.water_ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..gpu.water_indices, 0, 0..1);
            }

            if gpu.river_indices > 0 {
                pass.set_pipeline(&gpu.river_pipeline);
                pass.set_bind_group(0, &gpu.river_bind, &[]);
                pass.set_vertex_buffer(0, gpu.river_vbuf.slice(..));
                pass.set_index_buffer(gpu.river_ibuf.slice(..), wgpu::IndexFormat::Uint32);
                pass.draw_indexed(0..gpu.river_indices, 0, 0..1);
            }

            if let Some(models) = app.models_3d.as_ref() {
                models.draw(
                    &mut pass,
                    &gpu.queue,
                    vp_cm,
                    [-hour_sun[1], hour_sun[2].abs().max(0.65), -hour_sun[3]],
                );
            }

            if gpu.marker_count > 0 {
                pass.set_pipeline(&gpu.marker_pipeline);
                pass.set_bind_group(0, &gpu.marker_bind, &[]);
                pass.set_vertex_buffer(0, gpu.marker_vbuf.slice(..));
                pass.draw(0..6, 0..gpu.marker_count);
            }
        }

        if !app.flags.no_screen {
            if let Some(tex_cache) = app.tex_cache.as_ref() {
                if !app.lobby.active {
                    if let Some((_, mesh)) = app.map_units_screen.as_ref() {
                        mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                    }
                }
                if let Some((_, mesh)) = app.topbar.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, mesh)) = app.mapmodes.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, _, mesh)) = app.active_panel.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, _, mesh)) = app.modal.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, mesh)) = app.save_screen.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, mesh)) = app.lobby_screen.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, mesh)) = app.event_modal.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, mesh)) = app.peace_modal.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
                if let Some((_, mesh)) = app.tooltip.as_ref() {
                    mesh.draw(&mut pass, &gpu.ui_pipeline, tex_cache, sw, sh);
                }
            }
        }
    }

    gpu.queue.submit(Some(enc.finish()));

    let mut shot_saved = false;
    if let Some(path) = app.flags.shot.as_deref() {
        match gpu.save_screenshot(&frame.texture, path) {
            Ok(()) => eprintln!("screenshot saved: {path}"),
            Err(e) => eprintln!("screenshot failed ({path}): {e}"),
        }
        shot_saved = true;
    }
    frame.present();
    (shot_saved, game_hours)
}
