//! The skin, drawn from state. Every bitmap sits where headspace.wms puts it,
//! scaled by the chosen size; one transparent layer on top takes all input.

use crate::audio::Status;
use crate::layout::{self as l, Geo, Hit};
use crate::list::{Mode, Target};
use crate::player::State;
use crate::skin::{Bitmap, Button, Group};
use crate::viz;
use rune::{Align, Color, Curve, Cx, Drag, Easing, El, Family, ImageFilter, PointerEvent, Spring, TextStyle, Tx, WheelEvent, el, text};
use std::path::PathBuf;

const DRAWER_GREEN: u32 = 0x285F03;

fn bitmap(b: &Bitmap, x: f32, y: f32, k: f32) -> El {
    el().absolute(x * k, y * k)
        .size(b.w as f32 * k, b.h as f32 * k)
        .pixels(&b.px)
        .image_filter(ImageFilter::Nearest)
}

fn tiled(b: &Bitmap, x: f32, y: f32, w: f32, h: f32, k: f32) -> El {
    el().absolute(x * k, y * k)
        .size(w * k, h * k)
        .pixels_tile(&b.px, [b.w as f32 * k, b.h as f32 * k])
        .image_filter(ImageFilter::Nearest)
}

fn label(s: impl Into<String>, x: f32, y: f32, size: f32, color: u32, k: f32) -> El {
    text(s.into())
        .font(TextStyle::new(size * k, 400.0).family(Family::Named("Verdana")))
        .color(Color::srgb(color))
        .absolute(x * k, y * k)
}

/// 0 hover, 1 down, or None at rest.
fn state_of(s: &State, hit: Hit) -> Option<usize> {
    let (hovered, pressed) = (s.hover == Some(hit), s.pressed == Some(hit));
    match (pressed, hovered) {
        (true, true) => Some(1),
        (true, false) => Some(0),
        (false, true) if s.pressed.is_none() => Some(0),
        _ => None,
    }
}

fn button(s: &State, b: &Button, hit: Hit, (x, y): (f32, f32), k: f32) -> El {
    let img = match state_of(s, hit) {
        Some(1) => &b.down,
        Some(_) => &b.hover,
        None => &b.normal,
    };
    bitmap(img, x, y, k)
}

fn group(s: &State, g: &Group, hits: &[Hit], disabled: &[bool], (x, y): (f32, f32), k: f32) -> El {
    let mut kids = vec![bitmap(&g.base, 0.0, 0.0, k)];
    for (i, &hit) in hits.iter().enumerate() {
        let state = if disabled[i] { Some(2) } else { state_of(s, hit) };
        if let Some(state) = state {
            kids.push(bitmap(&g.states[i][state], 0.0, 0.0, k));
        }
    }
    el().absolute(x * k, y * k).size(g.base.w as f32 * k, g.base.h as f32 * k).children(kids)
}

fn slide() -> Curve {
    Curve::tween(l::SLIDE_SECS, Easing::EASE_OUT)
}

pub fn view(s: &State, _cx: &mut Cx<State>) -> El {
    let k = s.scale();
    let g = s.geo();
    el().size(l::VIEW_W * k, l::VIEW_H * k)
        .motion(Spring::NONE)
        .child(eq_drawer(s, g, k))
        .child(pl_drawer(s, g, k))
        .child(head(s, g, k))
        .child(input(k))
}

fn input(k: f32) -> El {
    el().key("input")
        .absolute(0.0, 0.0)
        .size(l::VIEW_W * k, l::VIEW_H * k)
        .on_pointer_move_local(|s: &mut State, e: PointerEvent, tx: &mut Tx| s.pointer_moved(e.x, e.y, tx))
        .on_hover_change(|s: &mut State, inside: bool, _tx: &mut Tx| {
            if !inside {
                s.pointer_left();
            }
        })
        .on_drag(|s: &mut State, d: &mut Drag, tx: &mut Tx| s.drag(d, tx))
        .on_wheel(|s: &mut State, e: WheelEvent, tx: &mut Tx| s.wheel(e, tx))
        .on_secondary_press_local(|s: &mut State, e: PointerEvent, tx: &mut Tx| s.context_menu(e.x, e.y, tx))
        .on_drop_files(|s: &mut State, paths: &[PathBuf], _tx: &mut Tx| s.drop_files(paths))
}

fn head(s: &State, g: Geo, k: f32) -> El {
    let skin = &*s.skin;
    let status = s.engine.status;
    let no_music = s.library.is_empty() && s.queue.is_empty();
    let mut kids = vec![
        el().absolute(l::SCREEN.0 * k, l::SCREEN.1 * k)
            .size(skin.screen_w as f32 * k, skin.screen_h as f32 * k)
            .pixels(&s.screen)
            .image_filter(ImageFilter::Nearest),
    ];
    if let Some(n) = &s.notice {
        let (x, w) = (l::SCREEN.0 + 14.0, skin.screen_w as f32 - 28.0);
        let shadow = Color::srgba(0x000000E0);
        kids.push(label(&n.title, x, l::SCREEN.1 + 104.0, 10.5, 0xC8FF5A, k)
            .w(w * k)
            .align(Align::Center)
            .truncate()
            .text_shadow(0.0, k, 3.0 * k, shadow));
        kids.push(label(&n.detail, x, l::SCREEN.1 + 120.0, 8.5, 0x77CE07, k)
            .w(w * k)
            .align(Align::Center)
            .truncate()
            .text_shadow(0.0, k, 3.0 * k, shadow));
    }
    kids.push(vis_drop(s, g, k));
    kids.push(bitmap(&skin.head, 0.0, 0.0, k));
    kids.push(group(s, &skin.window_buttons, &[Hit::Minimize, Hit::Close], &[false, false], l::WINDOW_BUTTONS, k));
    kids.push(group(
        s,
        &skin.transport,
        &[Hit::Prev, Hit::Play, Hit::Stop, Hit::Next, Hit::Vis],
        &[no_music, no_music, status == Status::Stopped, no_music, false],
        l::TRANSPORT,
        k,
    ));
    if status == Status::Playing {
        kids.push(button(s, &skin.pause, Hit::Pause, l::PAUSE, k));
    }
    kids.push(button(s, &skin.eq_button, Hit::EqButton, l::EQ_BUTTON, k));
    kids.push(button(s, &skin.pl_button, Hit::PlButton, l::PL_BUTTON, k));
    kids.push(seek(s, k));
    kids.push(button(s, &skin.theme_button, Hit::Theme, l::THEME, k));
    el().absolute(l::HEAD_X * k, 0.0).size(skin.head.w as f32 * k, skin.head.h as f32 * k).children(kids)
}

fn seek(s: &State, k: f32) -> El {
    let skin = &*s.skin;
    let (w, h) = (skin.seek_back.w as f32, skin.seek_back.h as f32);
    let thumb = &skin.seek_thumb.normal;
    let t = s.seek_preview.unwrap_or_else(|| s.progress());
    let x = l::thumb_at(w, thumb.w as f32, l::SEEK_BORDER, t);
    let mut kids = vec![bitmap(&skin.seek_back, 0.0, 0.0, k)];
    if s.current.is_some() {
        let filled = x + thumb.w as f32 / 2.0;
        kids.push(el().absolute(0.0, 0.0).size(filled * k, h * k).clip_rounded(0.0).child(bitmap(&skin.seek_fore, 0.0, 0.0, k)));
        kids.push(button(s, &skin.seek_thumb, Hit::Seek, (x, 0.0), k));
    }
    el().absolute(l::SEEK.0 * k, l::SEEK.1 * k).size(w * k, h * k).children(kids)
}

fn vis_drop(s: &State, g: Geo, k: f32) -> El {
    let skin = &*s.skin;
    let name = viz::PRESETS[s.cfg.viz.min(viz::PRESETS.len() - 1)];
    el().key("vis-drop")
        .absolute(l::VIS_X * k, g.vis_y() * k)
        .size(skin.viz_drop.w as f32 * k, skin.viz_drop.h as f32 * k)
        .frame_motion(slide())
        .child(bitmap(&skin.viz_drop, 0.0, 0.0, k))
        .child(button(s, &skin.viz_prev, Hit::VizPrev, (9.0, 3.0), k))
        .child(button(s, &skin.viz_next, Hit::VizNext, (135.0, 3.0), k))
        .child(button(s, &skin.viz_close, Hit::VizClose, (157.0, 8.0), k))
        .child(label(name, 30.0, 6.0, 9.0, 0x0B2A00, k).w(105.0 * k).align(Align::Center).truncate())
}

fn drawer_frame(s: &State, right: f32, k: f32) -> Vec<El> {
    let skin = &*s.skin;
    vec![
        bitmap(&skin.drawer_left, 0.0, 0.0, k),
        bitmap(&skin.drawer_top, 10.0, 0.0, k),
        bitmap(&skin.drawer_bottom, 10.0, 137.0, k),
        bitmap(&skin.drawer_right, right, 0.0, k),
    ]
}

fn eq_drawer(s: &State, g: Geo, k: f32) -> El {
    let skin = &*s.skin;
    let handle = if g.eq_open { &skin.eq_close } else { &skin.eq_open };
    let mut kids = vec![eq_view(s, k), bitmap(&skin.left_ear, 0.0, 0.0, k), button(s, handle, Hit::EqHandle, l::EQ_HANDLE, k)];
    if g.eq_open {
        kids.push(button(s, &skin.left_x, Hit::EqClose, l::EQ_X, k));
    }
    kids.push(bitmap(&skin.left_top, 84.0, 0.0, k));
    kids.push(bitmap(&skin.left_bottom, 84.0, 150.0, k));
    kids.push(bitmap(&skin.left_edge, 251.0, 0.0, k));
    el().key("eq-drawer")
        .absolute(g.eq_x() * k, l::EAR_Y * k)
        .size(269.0 * k, 170.0 * k)
        .frame_motion(slide())
        .children(kids)
}

fn h_slider(s: &State, (x, y): (f32, f32), t: f32, k: f32) -> [El; 2] {
    let skin = &*s.skin;
    let thumb = l::thumb_at(l::H_SLIDER_W, skin.h_thumb.w as f32, l::SLIDER_BORDER, t);
    [tiled(&skin.h_track, x, y, l::H_SLIDER_W, skin.h_track.h as f32, k), bitmap(&skin.h_thumb, x + thumb, y, k)]
}

fn eq_view(s: &State, k: f32) -> El {
    let skin = &*s.skin;
    let mut kids = drawer_frame(s, 166.0, k);
    kids.extend(h_slider(s, l::BALANCE, (s.cfg.balance + 100.0) / 200.0, k));
    kids.push(label("Balance", 25.0, 22.0, 8.0, 0x77CE07, k));
    kids.extend(h_slider(s, l::VOLUME, s.cfg.volume / 100.0, k));
    kids.push(label("Volume", l::VOLUME.0 + 19.0, 22.0, 8.0, 0x77CE07, k));
    for (band, gain) in s.cfg.eq.iter().enumerate() {
        let x = l::BAND0.0 + band as f32 * l::BAND_STEP;
        let y = l::thumb_at(l::BAND_H, skin.v_thumb.h as f32, l::SLIDER_BORDER, 1.0 - (gain + 14.0) / 28.0);
        kids.push(tiled(&skin.v_track, x, l::BAND0.1, skin.v_track.w as f32, l::BAND_H, k));
        kids.push(bitmap(&skin.v_thumb, x, l::BAND0.1 + y, k));
    }
    let reset = if s.hover == Some(Hit::EqReset) { 0xFFFFFF } else { 0xDDDDDD };
    kids.push(label("reset", l::RESET.0, l::RESET.1, 8.0, reset, k));
    el().absolute(l::EQ_VIEW.0 * k, l::EQ_VIEW.1 * k)
        .size(171.0 * k, 140.0 * k)
        .fill(Color::srgb(DRAWER_GREEN))
        .children(kids)
}

fn pl_drawer(s: &State, g: Geo, k: f32) -> El {
    let skin = &*s.skin;
    let handle = if g.pl_open { &skin.pl_close } else { &skin.pl_open };
    let mut kids = vec![
        pl_view(s, k),
        bitmap(&skin.right_edge, 0.0, 0.0, k),
        bitmap(&skin.right_top, 13.0, 0.0, k),
        bitmap(&skin.right_bottom, 13.0, 150.0, k),
        bitmap(&skin.right_ear, l::PL_EAR, 0.0, k),
        button(s, handle, Hit::PlHandle, (l::PL_EAR + l::PL_HANDLE.0, l::PL_HANDLE.1), k),
    ];
    if g.pl_open {
        kids.push(button(s, &skin.right_x, Hit::PlClose, (l::PL_EAR + l::PL_X.0, l::PL_X.1), k));
    }
    el().key("pl-drawer")
        .absolute(g.pl_x() * k, l::EAR_Y * k)
        .size(272.0 * k, 170.0 * k)
        .frame_motion(slide())
        .children(kids)
}

fn pl_view(s: &State, k: f32) -> El {
    let list = &s.list;
    let mut kids = drawer_frame(s, 167.0, k);
    let header_fill = if s.hover == Some(Hit::ListHeader) { 0x3E7A0A } else { 0x1D4602 };
    kids.push(
        el().absolute(l::LIST_X * k, l::HEADER_Y * k)
            .size(l::LIST_W * k, l::HEADER_H * k)
            .fill(Color::srgb(header_fill)),
    );
    kids.push(label(format!("{} ▾", list.title()), l::LIST_X + 3.0, l::HEADER_Y + 1.0, 8.5, 0xFFFFFF, k)
        .w((l::LIST_W - 6.0) * k)
        .truncate());

    let playing = s.current_index();
    for slot in 0..l::ROWS {
        let Some(row) = list.rows.get(list.scroll + slot) else { break };
        let y = l::ROWS_Y + slot as f32 * l::ROW_H;
        let selected = list.selected == Some(list.scroll + slot);
        let hovered = s.hover == Some(Hit::Row(slot));
        if selected || hovered {
            let fill = if selected { 0x4F9A12 } else { 0x336F06 };
            kids.push(el().absolute(l::LIST_X * k, y * k).size(l::LIST_W * k, l::ROW_H * k).fill(Color::srgb(fill)));
        }
        let is_current = matches!(row.target, Target::Track(i) if Some(i) == playing);
        let color = if is_current { 0xD8FF7A } else { 0xFFFFFF };
        let right_w = 30.0;
        kids.push(label(&row.text, l::LIST_X + 3.0, y + 1.0, 8.5, color, k)
            .w((l::LIST_W - right_w - 8.0) * k)
            .truncate());
        kids.push(label(&row.right, l::LIST_X + l::LIST_W - right_w - 3.0, y + 1.0, 8.0, 0xBEE29A, k)
            .w(right_w * k)
            .align(Align::End));
    }
    if list.rows.is_empty() {
        let msg = match (s.scanning, &list.mode) {
            (Some(n), _) => format!("Scanning… {n}"),
            (None, Mode::Queue) => "Nothing queued".to_owned(),
            (None, _) if !list.search.is_empty() => "No matches".to_owned(),
            (None, _) => "No tracks".to_owned(),
        };
        kids.push(label(msg, l::LIST_X, l::ROWS_Y + 40.0, 8.5, 0xBEE29A, k).w(l::LIST_W * k).align(Align::Center));
    } else if list.rows.len() > l::ROWS {
        let track = l::ROW_H * l::ROWS as f32;
        let h = (track * l::ROWS as f32 / list.rows.len() as f32).max(6.0);
        let top = (track - h) * list.scroll as f32 / (list.rows.len() - l::ROWS) as f32;
        kids.push(
            el().absolute((l::LIST_X + l::LIST_W - 2.0) * k, (l::ROWS_Y + top) * k)
                .size(2.0 * k, h * k)
                .fill(Color::srgb(0x77CE07)),
        );
    }
    el().absolute(l::PL_VIEW.0 * k, l::PL_VIEW.1 * k)
        .size(172.0 * k, 140.0 * k)
        .fill(Color::srgb(DRAWER_GREEN))
        .children(kids)
}
