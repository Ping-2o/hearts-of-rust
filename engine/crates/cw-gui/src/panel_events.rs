//! Interactive event popup modal (`country_event` / `news_event`) rendered
//! from HOI4's shipped `.gui` templates (`EventWindow`, `EventWindow_News`, and
//! `event_option_entry` in `interface/eventwindow.gui`) via
//! [`Screen::load_with_bindings`].
//!
//! A lightweight synthetic fallback is used ONLY when `ui.gui.windows` does not
//! contain `"EventWindow"` (e.g. headless unit tests with an empty [`Ui`]).

use crate::screens::{
    GridEntrySpec, GuiBindings, Screen, ScreenQuad, ScreenWidget, TexId, TexKey, TextureSink, Ui,
    UiViewState,
};
use crate::ui_bind::{decode_image_file, normalize_tex_path};
use cw_ui::loc::styled_runs;
use cw_ui::{Rgba, SpriteDef, SpriteKind};

const SOLID_TEX_KEY: &str = "__cw_solid_white__";

/// Snapshot of a firing country or news event to display in a centered modal.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EventPopupData {
    pub event_idx: usize,
    pub id: String,
    pub title: String,
    pub desc: String,
    pub picture: String,
    pub is_news: bool,
    pub options: Vec<String>,
}

/// Action produced by clicking a widget inside the event popup modal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventPopupAction {
    None,
    ChooseOption { event_idx: usize, option_idx: usize },
}

/// Parse an event popup widget click (`event_opt:{event_idx}:{option_idx}`).
pub fn handle_event_click(widget_name: &str) -> EventPopupAction {
    let Some(rest) = widget_name.strip_prefix("event_opt:") else {
        return EventPopupAction::None;
    };
    let Some((ev_s, opt_s)) = rest.split_once(':') else {
        return EventPopupAction::None;
    };
    let (Ok(event_idx), Ok(option_idx)) = (ev_s.parse::<usize>(), opt_s.parse::<usize>()) else {
        return EventPopupAction::None;
    };
    EventPopupAction::ChooseOption {
        event_idx,
        option_idx,
    }
}

/// Build a centered HOI4 event modal [`Screen`] for `ev`.
///
/// Loads the shipped `"EventWindow_News"` (when `ev.is_news`) or `"EventWindow"`
/// from `interface/eventwindow.gui` via [`Screen::load_with_bindings`] and stamps
/// real `"event_option_entry"` templates for every choice. Falls back to a
/// minimal synthetic layout only when `ui.gui.windows` has no `"EventWindow"`.
pub fn build_event_popup(
    ui: &Ui,
    ev: &EventPopupData,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let preferred = if ev.is_news {
        "EventWindow_News"
    } else {
        "EventWindow"
    };
    let window_name = if ui.gui.windows.contains_key(preferred) {
        Some(preferred)
    } else if ui.gui.windows.contains_key("EventWindow") {
        Some("EventWindow")
    } else {
        None
    };

    if let Some(win) = window_name {
        if let Ok(screen) = build_event_popup_gui(ui, win, ev, viewport, sink) {
            return screen;
        }
    }

    build_event_popup_fallback(ui, ev, viewport, sink)
}

fn resolve_event_picture_sprite(ui: &Ui, picture: &str) -> Option<String> {
    if picture.is_empty() {
        return None;
    }
    if ui.gfx.sprites.contains_key(picture) {
        return Some(picture.to_string());
    }
    if !picture.starts_with("GFX_") {
        let prefixed = format!("GFX_{picture}");
        if ui.gfx.sprites.contains_key(&prefixed) {
            return Some(prefixed);
        }
    }
    None
}

fn build_event_popup_gui(
    ui: &Ui,
    window_name: &str,
    ev: &EventPopupData,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Result<Screen, String> {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let mut bindings = GuiBindings::default();

    let title_text = localize(ui, &ev.title);
    let title_display = if title_text.is_empty() {
        ev.id.as_str()
    } else {
        title_text
    };
    bindings
        .texts
        .insert("Title".to_string(), title_display.to_string());

    let desc_text = localize(ui, &ev.desc);
    bindings
        .texts
        .insert("Description".to_string(), desc_text.to_string());

    if let Some(pic_sprite) = resolve_event_picture_sprite(ui, &ev.picture) {
        bindings.sprites.insert("event_picture".to_string(), pic_sprite);
    }

    bindings.hidden.insert("btn_minimize".to_string());

    let fallback_opts = ["OK".to_string()];
    let opts_slice: &[String] = if ev.options.is_empty() {
        &fallback_opts
    } else {
        &ev.options
    };
    let n = opts_slice.len();
    let is_news_win = window_name == "EventWindow_News";

    // `options_grid` in `eventwindow.gui` declares a placeholder `size = { 300 30 }`
    // (smaller than a single 352×48 `event_option_entry`), because vanilla HOI4
    // resizes `options_grid` dynamically in C++. Stamping `event_option_entry`
    // inside `bottom_Window` with `pos_override` preserves exact `.gui` placement
    // without `options_grid`'s 30px height clipping/culling options 2+.
    let mut entries = Vec::with_capacity(n);
    if is_news_win {
        let step_y = if n <= 3 {
            47.0
        } else {
            ((145.0 - 48.0) / (n.saturating_sub(1).max(1) as f32)).max(32.0)
        };
        let total_h = (n.saturating_sub(1) as f32) * step_y + 48.0;
        let start_y = (358.0 - total_h).clamp(250.0, 310.0);
        for (opt_idx, opt_key) in opts_slice.iter().enumerate() {
            entries.push(make_option_entry(
                ui,
                ev.event_idx,
                opt_idx,
                opt_key,
                Some((88.0, start_y + opt_idx as f32 * step_y)),
            ));
        }
    } else {
        let step_y = if n <= 4 {
            47.0
        } else {
            ((206.0 - 48.0) / (n.saturating_sub(1).max(1) as f32)).max(32.0)
        };
        for (opt_idx, opt_key) in opts_slice.iter().enumerate() {
            entries.push(make_option_entry(
                ui,
                ev.event_idx,
                opt_idx,
                opt_key,
                Some((215.0, opt_idx as f32 * step_y)),
            ));
        }
    }

    if ui.gui.windows.contains_key("event_option_entry") {
        bindings.hidden.insert("options_grid".to_string());
        bindings.grid_items.insert("bottom_Window".to_string(), entries);
    }

    let state = UiViewState::default();
    let mut screen =
        Screen::load_with_bindings(ui, window_name, (0.0, 0.0, vw, vh), &state, &bindings, sink)?;

    // `hoi4_typewriter22.fnt` / `hoi4_typewriter16.fnt` omit BMFont `page` lines in
    // vanilla HOI4, so if `cw-ui` loaded their first font source with 0 page textures,
    // `screens.rs` emits 0 glyphs for `Title` / `Description`. Render those exact `.gui`
    // text boxes with a loaded HOI4 BMFont in typewriter ink (`0xff000000`) so event
    // titles and body copy are always readable on the shipped parchment/newspaper art.
    let font_has_pages = |fname: &str, sink: &mut _| -> bool {
        ui.load_font_uploaded(fname, sink)
            .is_some_and(|lf| lf.page_tex.first().is_some_and(|sp| !sp.is_empty()))
    };
    if !font_has_pages("hoi4_typewriter22", sink) {
        if let Some(tw) = screen.widgets.iter().find(|w| w.name == "Title") {
            let (tx, ty, rw, rh) = tw.rect;
            let mw = if rw > 1.0 {
                rw
            } else if is_news_win {
                490.0
            } else {
                551.0
            };
            let mh = if rh > 1.0 { rh } else { 32.0 };
            push_text_bmfont(
                &mut screen,
                ui,
                &["hoi_24header", "hoi_20b", "hoi_18mbs"],
                title_display,
                (tx, ty),
                (mw, mh),
                "center",
                "top",
                false,
                Some([0.08, 0.07, 0.06, 1.0]),
                None,
                sink,
            );
        }
    }
    if !font_has_pages("hoi4_typewriter16", sink) {
        if let Some(dw) = screen.widgets.iter().find(|w| w.name == "Description") {
            let (dx, dy, rw, rh) = dw.rect;
            let mw = if rw > 1.0 {
                rw
            } else if is_news_win {
                460.0
            } else {
                512.0
            };
            let mh = if rh > 1.0 {
                rh
            } else if is_news_win {
                230.0
            } else {
                96.0
            };
            push_text_bmfont(
                &mut screen,
                ui,
                &["hoi_16mbs", "hoi_18mbs"],
                desc_text,
                (dx, dy),
                (mw, mh),
                "left",
                "top",
                true,
                Some([0.10, 0.09, 0.08, 1.0]),
                None,
                sink,
            );
        }
    }

    Ok(screen)
}

fn make_option_entry(
    ui: &Ui,
    event_idx: usize,
    opt_idx: usize,
    opt_key: &str,
    pos_override: Option<(f32, f32)>,
) -> GridEntrySpec {
    let opt_label = localize(ui, opt_key);
    let opt_display = if opt_label.is_empty() { "OK" } else { opt_label };
    let mut eb = GuiBindings::default();
    eb.click_ids.insert(
        "event_option_background".to_string(),
        format!("event_opt:{event_idx}:{opt_idx}"),
    );
    eb.texts.insert("Name".to_string(), opt_display.to_string());
    GridEntrySpec {
        template: "event_option_entry".to_string(),
        pos_override,
        bindings: eb,
    }
}

/// Synthetic fallback used ONLY when `ui.gui.windows` does not contain `"EventWindow"`
/// (e.g. headless unit tests running without game assets).
fn build_event_popup_fallback(
    ui: &Ui,
    ev: &EventPopupData,
    viewport: (f32, f32),
    sink: &mut impl TextureSink,
) -> Screen {
    let (vw, vh) = (viewport.0.max(320.0), viewport.1.max(240.0));
    let mut screen = Screen {
        quads: Vec::new(),
        widgets: Vec::new(),
        text_quads: 0,
        dirty: true,
    };
    let solid = solid_tex(sink);

    // 1. Translucent modal dim backdrop (captures stray clicks outside the card).
    let backdrop_q = push_rect(
        &mut screen,
        (0.0, 0.0),
        (vw, vh),
        [0.02, 0.02, 0.03, 0.52],
        None,
        solid,
    );
    screen.widgets.push(ScreenWidget {
        name: "event_modal_backdrop".into(),
        kind: "containerWindowType",
        rect: (0.0, 0.0, vw, vh),
        quads: vec![backdrop_q],
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: false,
        always_transparent: false,
        no_down_effect: true,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // 2. Centered modal dimensions.
    let option_count = ev.options.len().max(1);
    let modal_w = (if ev.is_news { 560.0_f32 } else { 520.0_f32 }).min(vw - 24.0);
    let pic_h = if ev.is_news { 148.0 } else { 156.0 };
    let header_h = 46.0;
    let desc_h = if ev.is_news { 164.0 } else { 176.0 };
    let opt_h = 34.0;
    let opt_gap = 6.0;
    let opts_block_h = option_count as f32 * opt_h + (option_count.saturating_sub(1)) as f32 * opt_gap;
    let pad = 16.0;
    let desired_h = pad + header_h + 8.0 + pic_h + 12.0 + desc_h + 14.0 + opts_block_h + pad;
    let modal_h = desired_h.min((vh - 28.0).max(260.0));
    let modal_x = ((vw - modal_w) * 0.5).max(8.0);
    let modal_y = ((vh - modal_h) * 0.5).max(8.0);

    // 3. Modal background (`GFX_tiled_plain_bg` 9-slice or parchment/slate fallback).
    let bg_fallback = if ev.is_news {
        [0.18, 0.17, 0.15, 0.96]
    } else {
        [0.13, 0.14, 0.16, 0.96]
    };
    let (bg_quads, _, _) = push_sprite_or_fill(
        &mut screen,
        ui,
        &["GFX_tiled_plain_bg"],
        (modal_x, modal_y),
        (modal_w, modal_h),
        bg_fallback,
        None,
        sink,
        solid,
    );
    push_border(
        &mut screen,
        (modal_x, modal_y),
        (modal_w, modal_h),
        2.0,
        if ev.is_news {
            [0.62, 0.54, 0.36, 0.95]
        } else {
            [0.45, 0.48, 0.54, 0.95]
        },
        None,
        solid,
    );
    screen.widgets.push(ScreenWidget {
        name: format!("event_popup:{}", ev.id),
        kind: "containerWindowType",
        rect: (modal_x, modal_y, modal_w, modal_h),
        quads: bg_quads,
        frames: 1,
        frame: 0,
        frame_dir_y: false,
        state: 0,
        is_button: false,
        always_transparent: false,
        no_down_effect: true,
        only_disable: false,
        click_id: None,
        tooltip: None,
    });

    // 4. Title bar + localized title (`hoi_24header`).
    let inner_x = modal_x + pad;
    let inner_w = (modal_w - 2.0 * pad).max(40.0);
    let header_y = modal_y + pad;
    push_rect(
        &mut screen,
        (inner_x, header_y),
        (inner_w, header_h),
        if ev.is_news {
            [0.24, 0.21, 0.16, 0.92]
        } else {
            [0.09, 0.11, 0.14, 0.92]
        },
        None,
        solid,
    );
    let title_text = localize(ui, &ev.title);
    let title_display = if title_text.is_empty() {
        ev.id.as_str()
    } else {
        title_text
    };
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_24header", "hoi_20b", "hoi_18mbs", "hoi_16mbs"],
        title_display,
        (inner_x + 8.0, header_y + 4.0),
        (inner_w - 16.0, header_h - 8.0),
        "center",
        "center",
        false,
        Some([0.96, 0.92, 0.80, 1.0]),
        None,
        sink,
    );

    // 5. Event picture via `ui.gfx`.
    let pic_y = header_y + header_h + 8.0;
    let pic_w = if ev.is_news {
        inner_w
    } else {
        (inner_w * 0.62).clamp(180.0, 320.0)
    };
    let pic_x = inner_x + (inner_w - pic_w) * 0.5;
    let pic_prefixed = format!("GFX_{}", ev.picture);
    let pic_candidates: Vec<&str> = if ev.picture.is_empty() {
        Vec::new()
    } else if ev.picture.starts_with("GFX_") {
        vec![ev.picture.as_str()]
    } else {
        vec![ev.picture.as_str(), pic_prefixed.as_str()]
    };
    push_sprite_or_fill(
        &mut screen,
        ui,
        &pic_candidates,
        (pic_x, pic_y),
        (pic_w, pic_h),
        [0.08, 0.09, 0.11, 0.95],
        None,
        sink,
        solid,
    );
    push_border(
        &mut screen,
        (pic_x, pic_y),
        (pic_w, pic_h),
        1.5,
        [0.42, 0.40, 0.34, 0.90],
        None,
        solid,
    );

    // 6. Wrapped description box (`hoi_18mbs`), sized cleanly above the option buttons.
    let opts_top = (modal_y + modal_h - pad - opts_block_h).max(pic_y + pic_h + 44.0);
    let desc_y = pic_y + pic_h + 10.0;
    let actual_desc_h = (opts_top - desc_y - 10.0).max(32.0);
    push_rect(
        &mut screen,
        (inner_x, desc_y),
        (inner_w, actual_desc_h),
        [0.08, 0.09, 0.11, 0.72],
        None,
        solid,
    );
    let desc_scissor = rect_to_scissor((inner_x + 8.0, desc_y + 6.0, inner_w - 16.0, actual_desc_h - 12.0), viewport);
    let desc_text = localize(ui, &ev.desc);
    push_text_bmfont(
        &mut screen,
        ui,
        &["hoi_18mbs", "hoi_16mbs", "hoi_20b"],
        desc_text,
        (inner_x + 10.0, desc_y + 8.0),
        ((inner_w - 20.0).max(20.0), (actual_desc_h - 16.0).max(16.0)),
        "left",
        "top",
        true,
        Some([0.90, 0.89, 0.85, 1.0]),
        Some(desc_scissor),
        sink,
    );

    // 7. Stacked clickable option buttons (`event_opt:{event_idx}:{option_idx}`).
    let btn_w = inner_w.min(390.0);
    let btn_x = modal_x + (modal_w - btn_w) * 0.5;
    let fallback_opts = ["OK".to_string()];
    let opts_slice: &[String] = if ev.options.is_empty() {
        &fallback_opts
    } else {
        &ev.options
    };
    for (opt_idx, opt_key) in opts_slice.iter().enumerate() {
        let by = opts_top + opt_idx as f32 * (opt_h + opt_gap);
        let (btn_quads, frames, frame_dir_y) = push_sprite_or_fill(
            &mut screen,
            ui,
            &["GFX_event_option_entry", "GFX_button_359x34"],
            (btn_x, by),
            (btn_w, opt_h),
            [0.20, 0.24, 0.29, 0.96],
            None,
            sink,
            solid,
        );
        push_border(
            &mut screen,
            (btn_x, by),
            (btn_w, opt_h),
            1.0,
            [0.52, 0.50, 0.42, 0.90],
            None,
            solid,
        );
        let opt_label = localize(ui, opt_key);
        push_text_bmfont(
            &mut screen,
            ui,
            &["hoi_18mbs", "hoi_16mbs", "hoi_20b"],
            opt_label,
            (btn_x + 8.0, by + 2.0),
            ((btn_w - 16.0).max(20.0), opt_h - 4.0),
            "center",
            "center",
            false,
            Some([0.95, 0.94, 0.88, 1.0]),
            None,
            sink,
        );
        screen.widgets.push(ScreenWidget {
            name: format!("event_opt:{}:{opt_idx}", ev.event_idx),
            kind: "buttonType",
            rect: (btn_x, by, btn_w, opt_h),
            quads: btn_quads,
            frames,
            frame: 0,
            frame_dir_y,
            state: 0,
            is_button: true,
            always_transparent: false,
            no_down_effect: false,
            only_disable: false,
            click_id: None,
            tooltip: None,
        });
    }

    screen
}

// ---------------------------------------------------------------------------
// Self-contained Screen drawing & BMFont helpers
// ---------------------------------------------------------------------------

fn localize<'a>(ui: &'a Ui, key: &'a str) -> &'a str {
    ui.loc.get(key).unwrap_or(key)
}

fn solid_tex(sink: &mut impl TextureSink) -> TexId {
    let key = TexKey::Sprite(SOLID_TEX_KEY.to_string());
    if let Some((id, _, _)) = sink.get(&key) {
        return id;
    }
    let rgba = Rgba {
        width: 1,
        height: 1,
        data: vec![255, 255, 255, 255],
    };
    sink.upload(key, &rgba).0
}

fn push_rect(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    tex: TexId,
) -> usize {
    let idx = screen.quads.len();
    screen.quads.push(ScreenQuad {
        pos,
        size,
        texture: tex,
        uv: (0.0, 0.0, 1.0, 1.0),
        color,
        desat: 0.0,
        scissor,
    });
    idx
}

fn push_border(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    t: f32,
    color: [f32; 4],
    scissor: Option<[u32; 4]>,
    tex: TexId,
) {
    let (x, y) = pos;
    let (w, h) = size;
    push_rect(screen, (x, y), (w, t), color, scissor, tex);
    push_rect(screen, (x, y + h - t), (w, t), color, scissor, tex);
    push_rect(screen, (x, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, tex);
    push_rect(screen, (x + w - t, y + t), (t, (h - 2.0 * t).max(0.0)), color, scissor, tex);
}

fn rect_to_scissor(rect: (f32, f32, f32, f32), viewport: (f32, f32)) -> [u32; 4] {
    let x0 = rect.0.max(0.0).min(viewport.0);
    let y0 = rect.1.max(0.0).min(viewport.1);
    let x1 = (rect.0 + rect.2).max(x0).min(viewport.0);
    let y1 = (rect.1 + rect.3).max(y0).min(viewport.1);
    [
        x0.floor() as u32,
        y0.floor() as u32,
        (x1 - x0).ceil().max(1.0) as u32,
        (y1 - y0).ceil().max(1.0) as u32,
    ]
}

fn resolve_sprite<'a>(
    ui: &'a Ui,
    sprite_name: &str,
    sink: &mut impl TextureSink,
) -> Option<((TexId, u32, u32), &'a SpriteDef)> {
    let def = ui.gfx.sprites.get(sprite_name)?;
    let rel = def.texture().or_else(|| def.texture_file1())?;
    let path = normalize_tex_path(&ui.game_dir, rel)?;
    let key = TexKey::Sprite(path.to_string_lossy().into_owned());
    let tex = if let Some(hit) = sink.get(&key) {
        hit
    } else {
        let rgba = decode_image_file(&path)?;
        sink.upload(key, &rgba)
    };
    Some((tex, def))
}

#[allow(clippy::too_many_arguments)]
fn push_sprite_or_fill(
    screen: &mut Screen,
    ui: &Ui,
    candidates: &[&str],
    pos: (f32, f32),
    size: (f32, f32),
    fallback_color: [f32; 4],
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
    solid: TexId,
) -> (Vec<usize>, u32, bool) {
    for &name in candidates {
        if let Some(((tex_id, tw, th), def)) = resolve_sprite(ui, name, sink) {
            let frames = def.no_of_frames().max(1);
            let dir_y = def.frame_dir_y();
            let mut quads = Vec::new();
            if def.kind == SpriteKind::CorneredTileSprite {
                push_nine_slice(screen, pos, size, (tex_id, tw, th), def, scissor, &mut quads);
            } else {
                let uv = if frames > 1 {
                    let step = 1.0 / frames as f32;
                    if dir_y {
                        (0.0, 0.0, 1.0, step)
                    } else {
                        (0.0, 0.0, step, 1.0)
                    }
                } else {
                    (0.0, 0.0, 1.0, 1.0)
                };
                quads.push(screen.quads.len());
                screen.quads.push(ScreenQuad {
                    pos,
                    size,
                    texture: tex_id,
                    uv,
                    color: [1.0; 4],
                    desat: 0.0,
                    scissor,
                });
            }
            return (quads, frames, dir_y);
        }
    }
    let qi = push_rect(screen, pos, size, fallback_color, scissor, solid);
    (vec![qi], 1, false)
}

fn push_nine_slice(
    screen: &mut Screen,
    pos: (f32, f32),
    size: (f32, f32),
    tex: (TexId, u32, u32),
    def: &SpriteDef,
    scissor: Option<[u32; 4]>,
    out: &mut Vec<usize>,
) {
    let (tex_id, tw_u, th_u) = tex;
    let (tw, th) = (tw_u as f32, th_u as f32);
    let (x, y) = pos;
    let (w, h) = size;
    if tw <= 0.0 || th <= 0.0 || w <= 0.0 || h <= 0.0 {
        return;
    }
    let (rbw, rbh) = def.border_size().unwrap_or((tw * 0.25, th * 0.25));
    let bw = rbw.max(0.0).min(tw * 0.5).min(w * 0.5);
    let bh = rbh.max(0.0).min(th * 0.5).min(h * 0.5);
    let (ub, vb) = (bw / tw, bh / th);
    let (ur, vb_bot) = ((tw - bw) / tw, (th - bh) / th);
    let mut emit = |qx: f32, qy: f32, qw: f32, qh: f32, uv: (f32, f32, f32, f32)| {
        if qw > 0.0 && qh > 0.0 {
            out.push(screen.quads.len());
            screen.quads.push(ScreenQuad {
                pos: (qx, qy),
                size: (qw, qh),
                texture: tex_id,
                uv,
                color: [1.0; 4],
                desat: 0.0,
                scissor,
            });
        }
    };
    let iw = (w - 2.0 * bw).max(0.0);
    let ih = (h - 2.0 * bh).max(0.0);
    emit(x, y, bw, bh, (0.0, 0.0, ub, vb));
    emit(x + w - bw, y, bw, bh, (ur, 0.0, 1.0, vb));
    emit(x, y + h - bh, bw, bh, (0.0, vb_bot, ub, 1.0));
    emit(x + w - bw, y + h - bh, bw, bh, (ur, vb_bot, 1.0, 1.0));
    emit(x + bw, y, iw, bh, (ub, 0.0, ur, vb));
    emit(x + bw, y + h - bh, iw, bh, (ub, vb_bot, ur, 1.0));
    emit(x, y + bh, bw, ih, (0.0, vb, ub, vb_bot));
    emit(x + w - bw, y + bh, bw, ih, (ur, vb, 1.0, vb_bot));
    emit(x + bw, y + bh, iw, ih, (ub, vb, ur, vb_bot));
}

#[allow(clippy::too_many_arguments)]
fn push_text_bmfont(
    screen: &mut Screen,
    ui: &Ui,
    font_candidates: &[&str],
    text: &str,
    pos: (f32, f32),
    size: (f32, f32),
    halign: &str,
    valign: &str,
    word_wrap: bool,
    color_override: Option<[f32; 4]>,
    scissor: Option<[u32; 4]>,
    sink: &mut impl TextureSink,
) {
    if text.is_empty() || size.0 <= 0.0 || size.1 <= 0.0 {
        return;
    }
    let Some((font_name, loaded)) = font_candidates
        .iter()
        .find_map(|&n| ui.load_font_uploaded(n, sink).map(|f| (n, f)))
    else {
        return;
    };
    let font = &loaded.font;
    let palette = ui.fonts.palette_for(font_name);
    let base = color_override.unwrap_or([
        font.color[0] as f32 / 255.0,
        font.color[1] as f32 / 255.0,
        font.color[2] as f32 / 255.0,
        font.color[3] as f32 / 255.0,
    ]);
    let lh = font.line_height().max(1) as f32;
    let lookup = |ch: char| -> Option<(usize, &cw_ui::fnt::Glyph)> {
        let code = ch as u32;
        font.sources
            .iter()
            .enumerate()
            .find_map(|(si, src)| src.glyph(code).map(|g| (si, g)))
    };
    let space_adv = lookup(' ')
        .map(|(_, g)| g.xadvance as f32)
        .unwrap_or((lh / 3.0).max(1.0));

    let mut lines: Vec<Vec<(char, [f32; 4], usize, f32)>> = Vec::new();
    let mut cur: Vec<(char, [f32; 4], usize, f32)> = Vec::new();
    let mut cur_w = 0.0f32;
    let mut word: Vec<(char, [f32; 4], usize, f32)> = Vec::new();
    let mut word_w = 0.0f32;

    let flush = |lines: &mut Vec<Vec<(char, [f32; 4], usize, f32)>>,
                 cur: &mut Vec<(char, [f32; 4], usize, f32)>,
                 cur_w: &mut f32,
                 word: &mut Vec<(char, [f32; 4], usize, f32)>,
                 word_w: &mut f32| {
        if word.is_empty() {
            return;
        }
        if word_wrap && !cur.is_empty() && (*cur_w + *word_w) > size.0 {
            lines.push(std::mem::take(cur));
            *cur_w = 0.0;
        }
        cur.append(word);
        *cur_w += *word_w;
        *word_w = 0.0;
    };

    for run in styled_runs(text) {
        let col = run
            .color
            .and_then(|k| palette.get(&k))
            .map(|rgb| [rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0, base[3]])
            .unwrap_or(base);
        for ch in run.text.chars() {
            if ch == '\r' {
                continue;
            }
            if ch == '\n' {
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
                lines.push(std::mem::take(&mut cur));
                cur_w = 0.0;
            } else if ch == ' ' {
                flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
                let (si, adv) = lookup(' ').map(|(s, g)| (s, g.xadvance as f32)).unwrap_or((usize::MAX, space_adv));
                cur.push((' ', col, si, adv));
                cur_w += adv;
            } else {
                let (si, adv) = lookup(ch).map(|(s, g)| (s, g.xadvance as f32)).unwrap_or((usize::MAX, space_adv));
                word.push((ch, col, si, adv));
                word_w += adv;
            }
        }
    }
    flush(&mut lines, &mut cur, &mut cur_w, &mut word, &mut word_w);
    if !cur.is_empty() {
        lines.push(cur);
    }

    let max_lines = ((size.1 / lh).floor() as usize).max(1);
    lines.truncate(max_lines);
    let total_h = lines.len() as f32 * lh;
    let y_off = match valign {
        "center" => ((size.1 - total_h) * 0.5).max(0.0),
        "bottom" => (size.1 - total_h).max(0.0),
        _ => 0.0,
    };

    for (li, line) in lines.iter().enumerate() {
        let trimmed = line.iter().rposition(|(c, _, _, _)| *c != ' ').map(|i| i + 1).unwrap_or(0);
        let lw: f32 = line[..trimmed].iter().map(|(_, _, _, a)| *a).sum();
        let mut pen = match halign {
            "center" => pos.0 + (size.0 - lw).max(0.0) * 0.5,
            "right" => pos.0 + (size.0 - lw).max(0.0),
            _ => pos.0,
        };
        let ly = pos.1 + y_off + li as f32 * lh;
        for &(ch, col, si, adv) in &line[..trimmed] {
            if si != usize::MAX {
                if let Some(g) = font.sources[si].glyph(ch as u32) {
                    if g.w > 0 && g.h > 0 {
                        if let Some(&(tex_id, pw_u, ph_u)) =
                            loaded.page_tex.get(si).and_then(|sp| sp.get(g.page as usize))
                        {
                            let (pw, ph) = (pw_u as f32, ph_u as f32);
                            screen.quads.push(ScreenQuad {
                                pos: (pen + g.xoffset as f32, ly + g.yoffset as f32),
                                size: (g.w as f32, g.h as f32),
                                texture: tex_id,
                                uv: (
                                    g.x as f32 / pw,
                                    g.y as f32 / ph,
                                    (g.x + g.w) as f32 / pw,
                                    (g.y + g.h) as f32 / ph,
                                ),
                                color: col,
                                desat: 0.0,
                                scissor,
                            });
                            screen.text_quads += 1;
                        }
                    }
                }
            }
            pen += adv;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;

    #[derive(Default)]
    struct MockSink {
        map: HashMap<TexKey, (TexId, u32, u32)>,
        next_id: usize,
    }

    impl TextureSink for MockSink {
        fn get(&self, key: &TexKey) -> Option<(TexId, u32, u32)> {
            self.map.get(key).copied()
        }
        fn upload(&mut self, key: TexKey, rgba: &Rgba) -> (TexId, u32, u32) {
            if let Some(&hit) = self.map.get(&key) {
                return hit;
            }
            let entry = (TexId(self.next_id), rgba.width, rgba.height);
            self.next_id += 1;
            self.map.insert(key, entry);
            entry
        }
    }

    fn empty_ui() -> Ui {
        Ui::load(Path::new("/nonexistent_cw_gui_test_dir")).expect("empty Ui::load")
    }

    #[test]
    fn handle_event_click_parses_options() {
        assert_eq!(
            handle_event_click("event_opt:3:1"),
            EventPopupAction::ChooseOption {
                event_idx: 3,
                option_idx: 1,
            }
        );
        assert_eq!(handle_event_click("event_opt:bad:0"), EventPopupAction::None);
        assert_eq!(handle_event_click("event_opt:3"), EventPopupAction::None);
        assert_eq!(handle_event_click("close_button"), EventPopupAction::None);
    }

    #[test]
    fn build_event_popup_centers_and_wires_buttons() {
        let ui = empty_ui();
        let mut sink = MockSink::default();
        let ev = EventPopupData {
            event_idx: 7,
            id: "germany.1".into(),
            title: "Anschluss of Austria".into(),
            desc: "Austria has agreed to join the Reich.".into(),
            picture: "GFX_report_event_german_troops".into(),
            is_news: false,
            options: vec!["A great day!".into(), "We must be cautious.".into()],
        };
        let screen = build_event_popup(&ui, &ev, (1280.0, 720.0), &mut sink);
        assert!(screen.dirty);

        let popup = screen
            .widgets
            .iter()
            .find(|w| w.name == "event_popup:germany.1")
            .expect("popup widget");
        assert!(popup.rect.0 >= 0.0 && popup.rect.0 + popup.rect.2 <= 1280.0);
        assert!(popup.rect.1 >= 0.0 && popup.rect.1 + popup.rect.3 <= 720.0);

        let opt0 = screen.widgets.iter().find(|w| w.name == "event_opt:7:0").expect("opt 0");
        let opt1 = screen.widgets.iter().find(|w| w.name == "event_opt:7:1").expect("opt 1");
        assert!(opt0.is_button && opt1.is_button);
        assert!(opt1.rect.1 > opt0.rect.1);

        let hit_idx = screen
            .button_at(opt1.rect.0 + 10.0, opt1.rect.1 + 10.0)
            .expect("hit opt1");
        assert_eq!(
            handle_event_click(&screen.widgets[hit_idx].name),
            EventPopupAction::ChooseOption {
                event_idx: 7,
                option_idx: 1,
            }
        );
    }

    #[test]
    fn build_event_popup_empty_options_provides_fallback_ok() {
        let ui = empty_ui();
        let mut sink = MockSink::default();
        let ev = EventPopupData {
            event_idx: 2,
            id: "news.1".into(),
            title: "World News".into(),
            desc: "Important developments.".into(),
            picture: "GFX_news_event_001".into(),
            is_news: true,
            options: vec![],
        };
        let screen = build_event_popup(&ui, &ev, (1024.0, 640.0), &mut sink);
        let ok_btn = screen
            .widgets
            .iter()
            .find(|w| w.name == "event_opt:2:0")
            .expect("fallback OK button");
        assert!(ok_btn.is_button);
    }

    #[test]
    fn build_event_popup_clamps_to_compact_viewport() {
        let ui = empty_ui();
        let mut sink = MockSink::default();
        let ev = EventPopupData {
            event_idx: 0,
            id: "test.compact".into(),
            title: "Short Title".into(),
            desc: "Compact viewport layout test.".into(),
            picture: String::new(),
            is_news: true,
            options: vec!["Option A".into(), "Option B".into()],
        };
        let screen = build_event_popup(&ui, &ev, (420.0, 380.0), &mut sink);
        let popup = screen.widgets.iter().find(|w| w.name == "event_popup:test.compact").unwrap();
        assert!(popup.rect.0 >= 0.0 && popup.rect.0 + popup.rect.2 <= 420.5);
        assert!(popup.rect.1 >= 0.0 && popup.rect.1 + popup.rect.3 <= 380.5);
    }

    #[test]
    fn real_gui_event_window_and_news_load_shipped_templates() {
        let Some(dir) = std::env::var_os("HOI4_DIR")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_dir())
        else {
            return;
        };
        let ui = Ui::load(&dir).expect("Ui::load");
        assert!(ui.gui.windows.contains_key("EventWindow"));
        assert!(ui.gui.windows.contains_key("EventWindow_News"));
        assert!(ui.gui.windows.contains_key("event_option_entry"));

        // 1. Country report event (`EventWindow`) with multiple options.
        let mut sink = MockSink::default();
        let country_ev = EventPopupData {
            event_idx: 4,
            id: "germany.4".into(),
            title: "Anschluss of Austria".into(),
            desc: "Austria has agreed to join the Reich.".into(),
            picture: "GFX_report_event_german_troops".into(),
            is_news: false,
            options: vec!["A great day!".into(), "We must be cautious.".into()],
        };
        let screen = build_event_popup(&ui, &country_ev, (1280.0, 720.0), &mut sink);
        assert!(screen.dirty);
        assert!(screen.text_quads > 20, "expected real BMFont text quads");
        assert!(
            !sink.map.contains_key(&TexKey::Sprite(SOLID_TEX_KEY.to_string())),
            "real .gui EventWindow must never upload synthetic solid white fallback"
        );
        assert!(
            screen.widgets.iter().any(|w| w.name == "EventWindow"),
            "missing shipped EventWindow root"
        );
        assert!(
            screen.widgets.iter().any(|w| w.name == "event_picture"),
            "missing event_picture widget"
        );
        assert!(
            !screen.widgets.iter().any(|w| w.name == "btn_minimize"),
            "btn_minimize should be hidden"
        );

        let opt0 = screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "event_opt:4:0")
            .expect("shipped event_option_entry 0");
        let opt1 = screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "event_opt:4:1")
            .expect("shipped event_option_entry 1");
        assert_eq!(opt0.name, "event_option_background");
        assert_eq!(opt1.name, "event_option_background");
        assert!(opt0.is_button && opt1.is_button);
        assert!(opt1.rect.1 > opt0.rect.1);

        let hit1 = screen
            .button_at(opt1.rect.0 + 12.0, opt1.rect.1 + 12.0)
            .expect("hit opt 1");
        assert_eq!(
            handle_event_click(screen.widgets[hit1].action_key()),
            EventPopupAction::ChooseOption {
                event_idx: 4,
                option_idx: 1,
            }
        );

        // 2. News event (`EventWindow_News`) with fallback OK option.
        let mut news_sink = MockSink::default();
        let news_ev = EventPopupData {
            event_idx: 9,
            id: "news.36".into(),
            title: "The Anschluss".into(),
            desc: "World powers react to the union.".into(),
            picture: "GFX_news_event_001".into(),
            is_news: true,
            options: vec![],
        };
        let news_screen = build_event_popup(&ui, &news_ev, (1280.0, 720.0), &mut news_sink);
        assert!(news_screen.text_quads > 10);
        assert!(
            !news_sink
                .map
                .contains_key(&TexKey::Sprite(SOLID_TEX_KEY.to_string())),
            "real .gui EventWindow_News must never upload synthetic solid white fallback"
        );
        assert!(
            news_screen
                .widgets
                .iter()
                .any(|w| w.name == "EventWindow_News"),
            "missing shipped EventWindow_News root"
        );
        let ok = news_screen
            .widgets
            .iter()
            .find(|w| w.action_key() == "event_opt:9:0")
            .expect("news fallback OK option");
        assert_eq!(ok.name, "event_option_background");
        assert!(ok.is_button);
    }
}

