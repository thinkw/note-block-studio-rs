//! 画布共用的歌曲分块。只有一份当前尺寸的外观模板，歌曲数据与像素尺寸分离。
//! 常规编辑保留块内背景网格，总览保留同色段。坐标始终相对歌曲块，滚动不改变键。
use super::{note_style, overview_color, push_note, EditorState, OverviewBlocks};
use crate::icons::{alpha_tint, block_frame, BlockSet, BlockSlices};
use egui::{pos2, Mesh, Painter, Rect, Shape, TextureId, Vec2};
use nbs_core::model::{Note, Song, FIRST_CUSTOM_INDEX};
use std::collections::HashMap;

const COLS: u32 = 64;
const ROWS: u32 = 16;
const LIMIT: usize = 512;
const MAX_MESH_BYTES: usize = 24 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Detail {
    Pixels,
    Strips,
    Bordered,
    Textured,
}

#[derive(Clone, Copy, PartialEq)]
struct Style {
    size: Vec2,
    ppi: f32,
    detail: Detail,
    set: BlockSet,
    texture: Option<TextureId>,
    opaque: bool,
}

impl Style {
    fn new(state: &EditorState, ppi: f32) -> Self {
        let size = state.viewport.cell_size();
        let w = size.x * ppi;
        let detail = if w < 2.0 {
            Detail::Pixels
        } else if w < 6.0 {
            Detail::Strips
        } else if size.x < size.y && w < 12.0 {
            Detail::Bordered
        } else if w < 8.0 {
            Detail::Strips
        } else {
            Detail::Textured
        };
        let set = note_style(state);
        let texture = state.icons.bank().map(|bank| bank.block_texture(set));
        Self {
            size,
            ppi,
            detail,
            set,
            texture,
            opaque: state.flags.fade,
        }
    }
}

#[derive(Default)]
pub(crate) struct CanvasCache {
    voices: Vec<(u32, u32, f32)>,
    glow: HashMap<(u32, u32), f32>,
    tiles: HashMap<(u32, u32), Tile>,
    frame: u64,
    style: Option<Style>,
    slices: Option<BlockSlices>,
    #[cfg(test)]
    hits: usize,
}

#[derive(Default)]
struct Tile {
    seen: u64,
    rev: Option<u64>,
    cells: Vec<(u8, u8, Note)>,
    rows: Option<Box<[Vec<Run>; ROWS as usize]>>,
    background: Option<Mesh>,
}

struct Run {
    first: u8,
    last: u8,
    instrument: u8,
    velocity: u8,
}

impl Tile {
    fn refresh(&mut self, song: &Song, x: u32, y: u32) {
        if self.rev == Some(song.rev) {
            return;
        }
        let cells = || {
            song.columns.range(x..x + COLS).flat_map(|(&t, col)| {
                col.notes
                    .range(y..y + ROWS)
                    .map(move |(&l, &n)| ((t - x) as u8, (l - y) as u8, n))
            })
        };
        self.rev = Some(song.rev);
        if cells().eq(self.cells.iter().copied()) {
            return;
        }
        self.cells.clear();
        self.cells.extend(cells());
        self.rows = None;
        self.background = None;
    }

    fn runs(&mut self) -> &[Vec<Run>; ROWS as usize] {
        self.rows.get_or_insert_with(|| {
            let mut rows: Box<[Vec<Run>; ROWS as usize]> = Box::default();
            for &(t, l, n) in &self.cells {
                let row = &mut rows[l as usize];
                if let Some(last) = row.last_mut() {
                    if last.last + 1 == t
                        && last.instrument == n.instrument
                        && last.velocity == n.velocity
                    {
                        last.last = t;
                        continue;
                    }
                }
                row.push(Run {
                    first: t,
                    last: t,
                    instrument: n.instrument,
                    velocity: n.velocity,
                });
            }
            rows
        })
    }

    fn bake(&self, style: Style, slices: &BlockSlices) -> Mesh {
        let mut mesh = Mesh::with_texture(slices.texture);
        mesh.reserve_vertices(self.cells.len() * 4 * slices.parts);
        mesh.reserve_triangles(self.cells.len() * 2 * slices.parts);
        for &(t, l, n) in &self.cells {
            let at = pos2(t as f32 * style.size.x, l as f32 * style.size.y);
            slices.append(
                &mut mesh,
                at,
                frame_index(style.set, n),
                opacity(style.opaque, n.velocity),
            );
        }
        mesh
    }
}

fn opacity(opaque: bool, velocity: u8) -> f32 {
    if opaque {
        1.0
    } else {
        0.25 + 0.5 * (velocity as f32 / 100.0)
    }
}

pub(super) fn frame_index(set: BlockSet, n: Note) -> usize {
    if set == BlockSet::Plain {
        1
    } else {
        block_frame(n.instrument as usize, FIRST_CUSTOM_INDEX as usize)
    }
}

/// 悬停和框选只影响本帧提交的副本，不写入持久的块。
pub(super) struct Highlights {
    pub hover: Option<(i64, i64)>,
    pub selection: Option<(i64, i64, i64, i64)>,
}
impl Highlights {
    fn selected(&self, t: i64, l: i64) -> bool {
        self.selection
            .is_some_and(|(a, b, c, d)| (a..=b).contains(&t) && (c..=d).contains(&l))
    }
}

impl CanvasCache {
    pub(super) fn is_overview(&self) -> bool {
        self.style.is_some_and(|s| s.detail != Detail::Textured)
    }

    pub(super) fn slices(&self) -> Option<&BlockSlices> {
        self.slices.as_ref()
    }

    fn prepare(&mut self, state: &EditorState, style: Style) -> bool {
        self.frame += 1;
        self.tiles.retain(|_, tile| self.frame - tile.seen <= 2);
        let stable = self.style == Some(style);
        if !stable {
            self.style = Some(style);
            self.slices = if style.detail == Detail::Textured {
                state
                    .icons
                    .bank()
                    .map(|b| b.block_slices(style.set, style.size))
            } else {
                None
            };
            for tile in self.tiles.values_mut() {
                tile.background = None;
            }
        }
        stable
    }

    // Opaque textures and aggregated overview runs cannot brighten via alpha.
    pub(super) fn draw_glow(&self, state: &EditorState, p: &Painter) {
        if self.glow.is_empty() || !self.is_overview() && !state.flags.fade {
            return;
        }
        let vp = &state.viewport;
        let pixel = 1.0 / p.ctx().pixels_per_point();
        let size = vp.cell_size().max(Vec2::splat(pixel));
        let mut mesh = Mesh::default();
        for (&(t, l), &level) in &self.glow {
            let pos = pos2(vp.tick_x(t as i64), vp.layer_y(l as i64));
            let rect = Rect::from_min_size(pos, size);
            if p.clip_rect().intersects(rect) {
                mesh.add_colored_rect(rect, egui::Color32::from_white_alpha((90.0 * level) as u8));
            }
        }
        if !mesh.vertices.is_empty() {
            p.add(mesh);
        }
    }

    pub(super) fn draw(
        &mut self,
        state: &EditorState,
        p: &Painter,
        blocks: &mut OverviewBlocks,
        active: Highlights,
    ) -> usize {
        let vp = &state.viewport;
        let song = &state.doc.song;
        let ppi = p.ctx().pixels_per_point();
        let style = Style::new(state, ppi);
        let stable = self.prepare(state, style);
        state.audio.clock().sounding_notes(&mut self.voices);
        self.glow.clear();
        for &(t, l, remaining) in &self.voices {
            if song.get(t, l).is_some() {
                let level = self.glow.entry((t, l)).or_default();
                *level = level.max(remaining);
            }
        }
        if !self.glow.is_empty() {
            p.ctx().request_repaint();
        }
        let mut bytes: usize = self
            .tiles
            .values()
            .filter_map(|t| t.background.as_ref())
            .map(Mesh::bytes_used)
            .sum();
        let (t0, t1, l0, l1) = vp.visible_range();
        let end = t1.min(song.enda.saturating_add(1));
        let bottom = (l1 + 1).min(song.endb.saturating_add(1));
        let mut colors = [None; 256];
        let mut count = 0;
        let mut scratch = Tile::default();
        for y in ((l0 / ROWS * ROWS)..bottom).step_by(ROWS as usize) {
            let mut next = [f32::NEG_INFINITY; ROWS as usize];
            for x in ((t0 / COLS * COLS)..end).step_by(COLS as usize) {
                let key = (x, y);
                let retained = self.tiles.len() < LIMIT || self.tiles.contains_key(&key);
                let tile = if retained {
                    self.tiles.entry(key).or_default()
                } else {
                    scratch.rev = None;
                    &mut scratch
                };
                tile.refresh(song, x, y);
                tile.seen = self.frame;
                if tile.cells.is_empty() {
                    continue;
                }
                if style.detail == Detail::Textured {
                    let Some(slices) = self.slices.as_ref() else {
                        count += tile
                            .cells
                            .iter()
                            .filter(|&&(t, l, _)| {
                                (t0..end).contains(&(x + t as u32))
                                    && (l0..bottom).contains(&(y + l as u32))
                            })
                            .count();
                        continue;
                    };
                    let origin = pos2(vp.tick_x(x as i64), vp.layer_y(y as i64));
                    let mut mesh = if let Some(bg) = &tile.background {
                        #[cfg(test)]
                        {
                            self.hits += 1;
                        }
                        bg.clone()
                    } else {
                        let bg = tile.bake(style, slices);
                        if stable && retained && bytes + bg.bytes_used() <= MAX_MESH_BYTES {
                            bytes += bg.bytes_used();
                            tile.background = Some(bg.clone());
                        }
                        bg
                    };
                    mesh.translate(origin.to_vec2());
                    let idx = p.add(Shape::Noop);
                    for (i, &(dt, dl, note)) in tile.cells.iter().enumerate() {
                        let (t, l) = (x + dt as u32, y + dl as u32);
                        if t < t0 || t >= end || l < l0 || l >= bottom {
                            continue;
                        }
                        count += 1;
                        let (t, l) = (t as i64, l as i64);
                        let selected = active.selected(t, l);
                        let mut a = opacity(style.opaque, note.velocity);
                        let glow = if style.opaque || self.glow.is_empty() {
                            0.0
                        } else {
                            self.glow.get(&(t as u32, l as u32)).copied().unwrap_or_default()
                        };
                        if !style.opaque && (selected || active.hover == Some((t, l)) || glow > 0.0) {
                            if selected || active.hover == Some((t, l)) {
                                a += 0.5;
                            } else {
                                a += (1.0 - a).min(0.5) * glow;
                            }
                            let n = 4 * slices.parts;
                            for vertex in &mut mesh.vertices[i * n..(i + 1) * n] {
                                vertex.color = alpha_tint(a);
                            }
                        }
                        push_note(
                            state,
                            p,
                            style.size,
                            pos2(vp.tick_x(t), vp.layer_y(l)),
                            note,
                            a,
                            if selected {
                                state.prefs.selection_alpha
                            } else {
                                0.0
                            },
                        );
                    }
                    p.set(idx, mesh);
                    continue;
                }

                // 框选期间需要逐格区分选中色，直接读取同一块中的原始记录。
                if active.selection.is_some() {
                    for &(dt, dl, note) in &tile.cells {
                        let (t, l) = (x + dt as u32, y + dl as u32);
                        if t < t0 || t >= end || l < l0 || l >= bottom {
                            continue;
                        }
                        count += 1;
                        let (t, l) = (t as i64, l as i64);
                        let selected = active.selected(t, l);
                        let a = if active.hover == Some((t, l)) {
                            1.0
                        } else {
                            opacity(style.opaque, note.velocity)
                        };
                        blocks.add(
                            state,
                            pos2(vp.tick_x(t), vp.layer_y(l)),
                            note,
                            a,
                            selected,
                            ppi,
                        );
                    }
                    continue;
                }
                #[cfg(test)]
                if tile.rows.is_some() {
                    self.hits += 1;
                }
                let rows = tile.runs();
                let pitch = style.size.x * ppi;
                for layer in y.max(l0)..(y + ROWS).min(bottom) {
                    let row = (layer - y) as usize;
                    let top = (vp.layer_y(layer as i64) * ppi).round() / ppi;
                    let base = (vp.layer_y(layer as i64 + 1) * ppi).round() / ppi;
                    for run in &rows[row] {
                        let start = (x + run.first as u32).max(t0);
                        let stop = (x + run.last as u32 + 1).min(end);
                        if stop <= start {
                            continue;
                        }
                        count += (stop - start) as usize;
                        let a = vp.tick_x(start as i64) * ppi;
                        let b = vp.tick_x(stop as i64) * ppi;
                        let (left, right) = if pitch < 1.0 {
                            (
                                (a + pitch * 0.5).floor().max(next[row]),
                                (b - pitch * 0.5).floor() + 1.0,
                            )
                        } else {
                            (a.round(), b.round())
                        };
                        if right <= left {
                            continue;
                        }
                        next[row] = right;
                        let c = *colors[run.instrument as usize]
                            .get_or_insert_with(|| overview_color(song, run.instrument));
                        let color = super::alpha(
                            c,
                            (opacity(style.opaque, run.velocity).clamp(0.5, 1.0) * 255.0) as u8,
                        );
                        if style.size.y * ppi < 1.0 {
                            // 同一像素可能横跨多个层。先合并同色段，后续层只填空位。
                            let center = vp.layer_y(layer as i64) + style.size.y * 0.5;
                            let line = (center * ppi).floor() as i32;
                            for px in left as i32..right as i32 {
                                blocks.pixels.entry((px, line)).or_insert(color);
                            }
                        } else if style.detail == Detail::Bordered {
                            for tick in start..stop {
                                let a = (vp.tick_x(tick as i64) * ppi).round() / ppi;
                                let b = (vp.tick_x(tick as i64 + 1) * ppi).round() / ppi;
                                let r = Rect::from_min_max(pos2(a, top), pos2(b, base));
                                blocks.mesh.add_colored_rect(r, color.gamma_multiply(0.65));
                                blocks.mesh.add_colored_rect(r.shrink(1.0 / ppi), color);
                            }
                        } else {
                            blocks.mesh.add_colored_rect(
                                Rect::from_min_max(pos2(left / ppi, top), pos2(right / ppi, base)),
                                color,
                            );
                        }
                    }
                }
            }
        }
        if !style.opaque && style.detail != Detail::Textured && active.selection.is_none() {
            if let Some((t, l)) = active.hover {
                if let Some(note) = song.get(t as u32, l as u32) {
                    blocks.add(
                        state,
                        pos2(vp.tick_x(t), vp.layer_y(l)),
                        note,
                        1.0,
                        false,
                        ppi,
                    );
                }
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Context, Pos2};

    fn frame(ctx: &Context, state: &mut EditorState) {
        let rect = Rect::from_min_size(Pos2::ZERO, state.viewport.size);
        let output = crate::test_frame(ctx, Default::default(), |ui| {
            super::super::draw_grid(state, ui, rect);
        });
        let _ = ctx.tessellate(output.shapes, output.pixels_per_point);
    }

    fn setup() -> (Context, EditorState) {
        let ctx = Context::default();
        crate::fonts::install(&ctx);
        let mut state = EditorState::for_test();
        state.icons.ensure(&ctx);
        state.window = None;
        state.doc.replace_song(Song::new());
        state.viewport.origin = Pos2::ZERO;
        state.viewport.size = egui::vec2(900.0, 480.0);
        (ctx, state)
    }

    #[test]
    fn canvas_cache_reuses_each_detail_while_following() {
        let _prefs = crate::isolate_prefs();
        let (ctx, mut state) = setup();
        for t in 0..3400 {
            for l in 0..12 {
                state
                    .doc
                    .song
                    .set(t, l, Note::new(((t / 8 + l) % 16) as u8, 45));
            }
        }
        let bench = std::env::var_os("NBS_ZOOM_BENCH").is_some();
        for (global, ratio, detail) in [
            (1.0, 1.0, Detail::Textured),
            (0.5, 1.0, Detail::Textured),
            (1.0, 0.5, Detail::Textured),
            (0.5, 0.5, Detail::Bordered),
            (0.125, 1.0, Detail::Strips),
            (1.0, 0.01, Detail::Pixels),
            (0.01, 1.0, Detail::Pixels),
            (2.0, 0.5, Detail::Textured),
        ] {
            state.viewport.scale = global;
            state.viewport.horizontal_ratio = ratio;
            let mut times = Vec::new();
            for n in 0..if bench { 45 } else { 4 } {
                state
                    .viewport
                    .follow_marker(1600.0 + n as f64 * 0.35, 2, false);
                let before = state.canvas_cache.hits;
                let start = std::time::Instant::now();
                frame(&ctx, &mut state);
                if n >= 2 {
                    times.push(start.elapsed().as_secs_f64() * 1000.0);
                    assert!(
                        state.canvas_cache.hits > before,
                        "global={global} ratio={ratio}"
                    );
                }
                assert_eq!(state.canvas_cache.style.unwrap().detail, detail);
            }
            times.sort_by(f64::total_cmp);
            eprintln!(
                "global={global} ratio={ratio} visible={} median={:.2}ms p95={:.2}ms",
                state.interaction.visible_notes,
                times[times.len() / 2],
                times[times.len() * 95 / 100]
            );
        }
    }

    #[test]
    fn canvas_cache_revalidates_edit_undo_and_appearance() {
        let _prefs = crate::isolate_prefs();
        let (ctx, mut state) = setup();
        state.viewport.size.x = 2400.0;
        for t in [1, COLS + 1] {
            state.doc.place_note(t, 0, Note::new(1, 45));
        }
        for _ in 0..3 {
            frame(&ctx, &mut state);
        }
        let before = state.canvas_cache.hits;
        state.doc.place_note(1, 0, Note::new(7, 47));
        frame(&ctx, &mut state);
        assert_eq!(state.canvas_cache.hits, before + 1);
        assert_eq!(state.canvas_cache.tiles[&(0, 0)].cells[0].2.instrument, 7);
        assert!(state.doc.undo());
        frame(&ctx, &mut state);
        assert_eq!(state.canvas_cache.tiles[&(0, 0)].cells[0].2.instrument, 1);
        let before = state.canvas_cache.hits;
        state.flags.use_colors = !state.flags.use_colors;
        frame(&ctx, &mut state);
        assert_eq!(state.canvas_cache.hits, before);
        assert!(state
            .canvas_cache
            .tiles
            .values()
            .all(|t| t.background.is_none()));
        frame(&ctx, &mut state);
        assert!(state.canvas_cache.tiles[&(0, 0)].background.is_some());
        state.flags.fade = !state.flags.fade;
        frame(&ctx, &mut state);
        assert!(state.canvas_cache.tiles[&(0, 0)].background.is_none());
        let id = state.push_tab(Song::new());
        assert!(state.switch_tab(id));
        assert!(state.canvas_cache.tiles.is_empty());
    }

    #[test]
    fn canvas_cache_is_bounded_and_expires_distant_tiles() {
        let _prefs = crate::isolate_prefs();
        let (ctx, mut state) = setup();
        for col in 0..300 {
            state.doc.song.set(col * COLS, 0, Note::new(0, 45));
        }
        for i in 0..100 {
            state.viewport.set_view_tick((i * COLS) as f64);
            let (scale, ratio) =
                [(1.0, 0.01), (0.5, 0.5), (1.0, 1.0), (1.0, 1.0), (0.01, 1.0)][i as usize % 5];
            state.viewport.scale = scale;
            state.viewport.horizontal_ratio = ratio;
            frame(&ctx, &mut state);
            assert!(state.canvas_cache.tiles.len() <= LIMIT);
            assert!(
                state
                    .canvas_cache
                    .tiles
                    .values()
                    .filter_map(|t| t.background.as_ref())
                    .map(Mesh::bytes_used)
                    .sum::<usize>()
                    <= MAX_MESH_BYTES
            );
        }
        assert!(!state.canvas_cache.tiles.contains_key(&(0, 0)));
    }
}
