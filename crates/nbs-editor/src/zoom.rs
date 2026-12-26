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
    let old = vp.cell() as f64;
    vp.scale = scale;
    let delta = old.recip() - (vp.cell() as f64).recip();
    vp.set_view_tick(vp.view_tick() + (offset.x + vp.note_offset) as f64 * delta);
    vp.set_view_layer(vp.view_layer() + offset.y as f64 * delta);
}

impl EditorState {
    pub(crate) fn canvas_target(&self, native: f32) -> f32 {
        (self.prefs.effective_scale(native) / native).clamp(MIN, MAX)
    }

    pub(crate) fn advance_canvas_zoom(&mut self, ctx: &Context) {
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
        self.set_canvas_zoom(ctx, base * RATIO.powf(steps.clamp(-100.0, 100.0)), direct);
    }

    pub(crate) fn set_canvas_zoom(&mut self, ctx: &Context, scale: f32, direct: bool) {
        if !scale.is_finite() {
            return;
        }
        let native = ctx.native_pixels_per_point().unwrap_or(1.0);
        let to = scale.clamp(MIN, MAX);
        let vp = &self.viewport;
        let offset = ctx
            .pointer_hover_pos()
            .map(|p| p - vp.origin)
            .filter(|d| d.x >= 0.0 && d.x <= vp.size.x && d.y >= 0.0 && d.y <= vp.size.y)
            .unwrap_or(vp.size * 0.5);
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

    pub(crate) fn fit_song(&mut self, ctx: &Context) {
        let song = &self.doc.song;
        let (_, _, x, y) = self.doc.selection.bounds().unwrap_or((0, 0, -1, -1));
        let cols = song.song_length().max((x + 1).max(0) as u32);
        let rows =
            song.layer_count().max((y + 1).max(0) as u32) + u32::from(self.shows_reference_row());
        let size = self.viewport.size;
        let scale = if cols == 0 {
            1.0
        } else {
            (size.x / (cols as f32 + 1.0)).min(size.y / (rows as f32 + 1.0)) / BASE_CELL
        };
        self.set_canvas_zoom(ctx, scale, true);
        self.viewport.set_view_tick(0.0);
        self.viewport.set_view_layer(0.0);
        self.viewport.note_offset = 0.0;
        if scale < MIN {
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
