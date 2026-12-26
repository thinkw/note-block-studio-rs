//! 画布缩放以系统默认大小为 100%。沿用旧设置的物理倍率存储格式。
use crate::{
    state::EditorState,
    viewport::{Viewport, BASE_CELL},
};
use egui::{Context, Vec2};

pub(crate) const RATIO: f32 = 1.1;
const DURATION: f64 = 0.14;
const MIN: f32 = 0.01;
const MAX: f32 = 4.0;

#[derive(Default)]
pub(crate) struct CanvasZoom {
    motion: Option<Motion>,
    horizontal: Option<Motion>,
    pub input: Option<String>,
}

struct Motion {
    start: f64,
    from: f32,
    to: f32,
    offset: Vec2,
}

impl Motion {
    fn sample(&self, now: f64) -> f32 {
        let t = ((now - self.start) / DURATION).clamp(0.0, 1.0) as f32;
        if t >= 1.0 {
            return self.to;
        }
        self.from * (self.to / self.from).powf(1.0 - (1.0 - t).powi(3))
    }
}

fn scale_at(vp: &mut Viewport, offset: Vec2, scale: f32) {
    let old = vp.cell_size();
    vp.scale = scale;
    anchor_x(vp, offset.x, old.x);
    let delta = (old.y as f64).recip() - (vp.cell() as f64).recip();
    vp.set_view_layer(vp.view_layer() + offset.y as f64 * delta);
}

fn anchor_x(vp: &mut Viewport, offset: f32, old: f32) {
    let delta = (old as f64).recip() - (vp.cell_width() as f64).recip();
    vp.set_view_tick(vp.view_tick() + (offset + vp.note_offset) as f64 * delta);
}

fn compress_at(vp: &mut Viewport, offset: f32, ratio: f32) {
    let old = vp.cell_width();
    vp.horizontal_ratio = ratio;
    anchor_x(vp, offset, old);
}

impl EditorState {
    pub(crate) fn horizontal_target(&self) -> f32 {
        self.zoom
            .horizontal
            .as_ref()
            .map_or(self.viewport.horizontal_ratio, |m| m.to)
    }

    pub(crate) fn zoom_time(&mut self, ctx: &Context, steps: f32, direct: bool, x: f32) {
        if !steps.is_finite() || steps == 0.0 {
            return;
        }
        let mut base = self.horizontal_target();
        if let Some(m) = &self.zoom.horizontal {
            if (m.to - m.from) * steps < 0.0 || direct {
                base = self.viewport.horizontal_ratio;
            }
        }
        // 全局缩小时保留用户的压缩比例。再次操作横轴从当前可见的下限起步。
        let floor = (MIN / self.viewport.scale).clamp(MIN, 1.0);
        if steps < 0.0 && base <= floor {
            return;
        }
        let to = (base.max(floor) * RATIO.powf(steps.clamp(-100.0, 100.0))).clamp(floor, 1.0);
        if to != self.horizontal_target() {
            self.set_horizontal(ctx, to, direct, x);
        }
    }

    pub(crate) fn set_horizontal(&mut self, ctx: &Context, to: f32, direct: bool, x: f32) {
        let to = to.clamp(MIN, 1.0);
        if direct {
            self.zoom.horizontal = None;
            compress_at(&mut self.viewport, x, to);
        } else {
            self.zoom.horizontal = Some(Motion {
                start: ctx.input(|i| i.time),
                from: self.viewport.horizontal_ratio,
                to,
                offset: egui::vec2(x, 0.0),
            });
        }
        ctx.request_repaint();
    }

    fn advance_horizontal(&mut self, ctx: &Context) {
        if let Some(m) = &self.zoom.horizontal {
            let ratio = m.sample(ctx.input(|i| i.time));
            compress_at(&mut self.viewport, m.offset.x, ratio);
            if ratio == m.to {
                self.zoom.horizontal = None;
            } else {
                ctx.request_repaint();
            }
        }
    }

    fn song_columns(&self) -> u32 {
        let last = self.doc.selection.bounds().map_or(-1, |b| b.2);
        self.doc.song.song_length().max((last + 1).max(0) as u32)
    }

    pub(crate) fn fit_width(&mut self, ctx: &Context) {
        let cols = self.song_columns();
        let scale = self.canvas_target(ctx.native_pixels_per_point().unwrap_or(1.0));
        let wanted = self.viewport.size.x / ((cols as f32 + 1.0) * BASE_CELL);
        let ratio = if cols == 0 {
            1.0
        } else {
            wanted.max(MIN) / scale
        };
        self.viewport.set_view_tick(0.0);
        self.viewport.note_offset = 0.0;
        self.set_horizontal(ctx, ratio, false, 0.0);
        if wanted < MIN.max(scale * MIN) {
            self.set_message(
                crate::tr(
                    "Width limit reached. Try Fit song.",
                    "已达横向压缩下限，可尝试适应整曲",
                )
                .to_string(),
            );
        }
    }

    pub(crate) fn canvas_target(&self, native: f32) -> f32 {
        (self.prefs.effective_scale(native) / native).clamp(MIN, MAX)
    }

    pub(crate) fn advance_canvas_zoom(&mut self, ctx: &Context) {
        self.advance_horizontal(ctx);
        let target = self.canvas_target(ctx.native_pixels_per_point().unwrap_or(1.0));
        if let Some(m) = &self.zoom.motion {
            if (m.to - target).abs() < 1e-5 {
                let scale = m.sample(ctx.input(|i| i.time));
                scale_at(&mut self.viewport, m.offset, scale);
                if scale != m.to {
                    ctx.request_repaint();
                    return;
                }
            }
            self.zoom.motion = None;
        }
        self.viewport.scale = target;
    }

    pub(crate) fn zoom_by(&mut self, ctx: &Context, steps: f32, direct: bool) {
        let mut base = self.canvas_target(ctx.native_pixels_per_point().unwrap_or(1.0));
        // 反向滚动时丢弃上一方向尚未播放的距离。
        if let Some(m) = &self.zoom.motion {
            if (m.to - m.from) * steps < 0.0 || direct {
                base = self.viewport.scale;
            }
        }
        let vp = &self.viewport;
        let offset = ctx
            .pointer_hover_pos()
            .map(|p| p - vp.origin)
            .filter(|d| {
                d.x >= 0.0 && d.x <= vp.size.x
                    && d.y >= -crate::viewport::timeline_band() && d.y <= vp.size.y
            })
            // 标尺与网格共享时间轴。保留鼠标所在刻，将标尺上的纵坐标投影到网格顶边。
            .map(|d| egui::vec2(d.x, d.y.max(0.0)))
            .unwrap_or_else(|| self.visible_song_center());
        let scale = base * RATIO.powf(steps.clamp(-100.0, 100.0));
        self.zoom_at(ctx, scale, direct, offset);
    }

    // 与适应整曲使用同一范围。每轴只取可见部分，完全没有交集时沿用视口中心。
    pub(crate) fn visible_song_center(&self) -> Vec2 {
        fn center(start: f32, end: f32, size: f32) -> f32 {
            let left = start.max(0.0);
            let right = end.min(size);
            if right > left {
                (left + right) * 0.5
            } else {
                size * 0.5
            }
        }

        let vp = &self.viewport;
        let (cols, rows) = self.song_extent();
        egui::vec2(
            center(
                vp.tick_x(0) - vp.origin.x,
                vp.tick_x(cols.into()) - vp.origin.x,
                vp.size.x,
            ),
            center(
                vp.layer_y(0) - vp.origin.y,
                vp.layer_y(rows.into()) - vp.origin.y,
                vp.size.y,
            ),
        )
    }

    pub(crate) fn set_canvas_zoom(&mut self, ctx: &Context, scale: f32, direct: bool) {
        self.zoom_at(ctx, scale, direct, self.visible_song_center());
    }

    fn zoom_at(&mut self, ctx: &Context, scale: f32, direct: bool, offset: Vec2) {
        if !scale.is_finite() {
            return;
        }
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let to = scale.clamp(MIN, MAX);
        let vp = &self.viewport;
        self.prefs.window_scale = Some(to * native);
        if direct {
            self.zoom.motion = None;
            scale_at(&mut self.viewport, offset, to);
        } else {
            self.zoom.motion = Some(Motion {
                start: ctx.input(|i| i.time),
                from: vp.scale,
                to,
                offset,
            });
        }
        ctx.request_repaint();
    }

    pub fn reset_window_scale(&mut self, ctx: &Context) {
        self.set_canvas_zoom(ctx, 1.0, false);
        self.prefs.window_scale = None;
    }

    fn song_extent(&self) -> (u32, u32) {
        let song = &self.doc.song;
        let (_, _, _, y) = self.doc.selection.bounds().unwrap_or((0, 0, -1, -1));
        let cols = self.song_columns();
        let rows =
            song.layer_count().max((y + 1).max(0) as u32) + u32::from(self.shows_reference_row());
        (cols, rows)
    }

    pub(crate) fn fit_song(&mut self, ctx: &Context) {
        let (cols, rows) = self.song_extent();
        let size = self.viewport.size;
        let scale = if cols == 0 {
            1.0
        } else {
            (size.x / ((cols as f32 + 1.0) * self.horizontal_target()))
                .min(size.y / (rows as f32 + 1.0))
                / BASE_CELL
        };
        self.set_canvas_zoom(ctx, scale, true);
        self.viewport.set_view_tick(0.0);
        self.viewport.set_view_layer(0.0);
        self.viewport.note_offset = 0.0;
        if scale < MIN || size.x < cols as f32 * BASE_CELL * MIN {
            self.set_message(
                crate::tr("Song exceeds the view at 1%", "已缩至 1%，整曲仍超出画布").to_string(),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn horizontal_limits_do_not_accumulate_and_global_zoom_keeps_ratio() {
        let _prefs = crate::isolate_prefs();
        let ctx = Context::default();
        let mut st = EditorState::for_test();
        st.viewport.scale = 2.0;
        st.set_horizontal(&ctx, 0.5, true, 0.0);
        assert_eq!(st.viewport.cell_size(), egui::vec2(32.0, 64.0));
        st.zoom_time(&ctx, -100.0, true, 0.0);
        assert_eq!(st.viewport.horizontal_ratio, MIN);
        st.set_canvas_zoom(&ctx, 0.25, true);
        assert_eq!(st.viewport.horizontal_ratio, MIN);
        assert_eq!(st.viewport.cell_width(), 0.32);
        st.zoom_time(&ctx, -5.0, true, 0.0);
        st.zoom_time(&ctx, 1.0, true, 0.0);
        assert!((st.viewport.cell_width() - 0.32 * RATIO).abs() < 1e-6);
        st.zoom_time(&ctx, 100.0, true, 0.0);
        st.zoom_time(&ctx, 100.0, true, 0.0);
        assert_eq!(st.viewport.horizontal_ratio, 1.0);
        st.zoom_time(&ctx, -1.0, true, 0.0);
        assert!((st.viewport.horizontal_ratio - RATIO.recip()).abs() < 1e-6);
    }

    #[test]
    fn reset_anchors_to_visible_song_even_at_one_percent() {
        let _prefs = crate::isolate_prefs();
        let ctx = Context::default();
        let mut st = EditorState::for_test();
        st.doc.song.layers.resize(200, Default::default());
        st.doc.song.set(999, 199, nbs_core::Note::new(0, 45));
        st.doc.song.recalculate();
        st.viewport.size = egui::vec2(800.0, 600.0);
        st.viewport.origin = egui::pos2(90.0, 48.0);
        st.viewport.scale = MIN;
        st.reset_window_scale(&ctx);
        let offset = st.zoom.motion.as_ref().unwrap().offset;
        assert!((offset - egui::vec2(160.0, 32.0)).length() < 0.001);

        st.viewport.scale = 1.0;
        st.viewport.horizontal_ratio = 0.5;
        assert_eq!(st.visible_song_center(), egui::vec2(400.0, 300.0));
        st.viewport.set_view_tick(980.5);
        st.viewport.set_view_layer(190.25);
        assert_eq!(st.visible_song_center(), egui::vec2(156.0, 156.0));
        st.viewport.set_view_tick(1001.0);
        assert_eq!(st.visible_song_center(), egui::vec2(400.0, 156.0));
    }

    #[test]
    fn animation_preserves_fractional_position_on_both_axes() {
        let mut vp = Viewport::default();
        vp.set_view_tick(54.125);
        vp.set_view_layer(20.75);
        let m = Motion {
            start: 0.0,
            from: 1.0,
            to: 2.3,
            offset: egui::vec2(214.5, 137.25),
        };
        let original = vp.cell_rect(62, 27).min - m.offset;
        for frame in 0..=20 {
            let scale = m.sample(frame as f64 / 100.0);
            scale_at(&mut vp, m.offset, scale);
            let actual = (vp.cell_rect(62, 27).min - m.offset) / scale;
            assert!((actual - original).length() < 0.001);
        }
        assert_eq!(vp.scale, m.to);
    }
}
