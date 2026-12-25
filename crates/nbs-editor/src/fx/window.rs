//! 分离特效浮窗：同一进程里的 deferred 原生视口。
//!
//! 主窗与浮窗共享唯一一份 [`SharedFx`]，但绘制互斥。浮窗自己算舞台/琴键几何，
//! 真实音频直接读音频线程的 [`SharedState`]，无设备时用一份可推进的时钟快照，
//! 因此主窗最小化后浮窗仍能独立重绘。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use egui::{Color32, Context, LayerId, Painter, Pos2, Rect, Vec2, ViewportBuilder, ViewportClass, ViewportId, WindowLevel};
use nbs_audio::scheduler::{Shared, TransportClock, TransportSnapshot};
use nbs_core::model::Note;

use crate::icons::Bank;
use crate::piano::{paint_piano_keys, DrawOpts, KeysHeld, KeysPlayed, PianoDraw, PANEL_HEIGHT};
use crate::state::{EditorState, UiFlags};
use crate::theme::Theme;

use super::keyboard::{KeyboardLayout, BLACK_LIFT};
use super::{FxInput, SharedFx};

static VIEWPORT_ID: OnceLock<ViewportId> = OnceLock::new();

pub fn viewport_id() -> ViewportId {
    *VIEWPORT_ID.get_or_init(|| ViewportId::from_hash_of("nbs_fx_playback"))
}
const DEFAULT_SIZE: Vec2 = Vec2::new(1280.0, 720.0);
const MIN_SIZE: Vec2 = Vec2::new(640.0, 360.0);
const ROOT_IDLE_GRACE: Duration = Duration::from_millis(250);

#[derive(Clone)]
struct Visuals {
    theme: Theme,
    flags: UiFlags,
    current: Note,
    keys_held: KeysHeld,
    key_played: KeysPlayed,
    bank: Option<std::sync::Arc<Bank>>,
    piano_scale: f32,
    transparent: bool,
    always_on_top: bool,
    refresh_limit: f64,
}

impl Visuals {
    fn from_state(state: &EditorState) -> Self {
        Self {
            theme: state.theme.clone(),
            flags: state.flags.clone(),
            current: state.current,
            keys_held: state.keys_held,
            key_played: state.key_played,
            bank: state.icons.bank(),
            piano_scale: state.prefs.piano_scale.max(0.1),
            transparent: state.prefs.fx_window_transparent,
            always_on_top: state.prefs.fx_window_always_on_top,
            refresh_limit: state.prefs.refresh_limit(),
        }
    }
}

#[derive(Clone, Copy)]
struct TransportView {
    position: f64,
    playing: bool,
    speed: f32,
}

/// 离线导出的一帧时钟：`now`/`dt` 是秒，`position` 是播放头列号。
/// 特效动画读的是墙上时钟与 egui 时间，逐帧导出不钉死就会和帧号错位。
#[derive(Clone, Copy, Default)]
pub struct FrameClock {
    pub now: f64,
    pub dt: f32,
    pub position: f64,
}

/// 设了导出时钟就完全照它走，没设才用实时那一套。
fn resolve_clock(
    forced: Option<FrameClock>,
    live: TransportView,
    live_now: f64,
    live_dt: f32,
) -> (TransportView, f64, f32) {
    match forced {
        Some(clock) => (
            TransportView {
                position: clock.position,
                playing: true,
                speed: 1.0,
            },
            clock.now,
            clock.dt,
        ),
        None => (live, live_now, live_dt),
    }
}

struct FallbackClock {
    snapshot: TransportSnapshot,
    last: Instant,
    last_root: Instant,
}

impl FallbackClock {
    fn advance(&mut self, now: Instant) -> TransportView {
        let dt = now.duration_since(self.last).as_secs_f64().min(0.25);
        self.last = now;
        let snap = &mut self.snapshot;
        if snap.playing {
            snap.position += dt * snap.tempo.max(0.25) as f64 / snap.speed.max(0.25) as f64;
            if snap.loop_enabled && snap.loop_end > snap.loop_start && snap.position > snap.loop_end {
                snap.position = snap.loop_start;
            }
            if snap.stop_at >= 0.0 && snap.position >= snap.stop_at {
                snap.position = snap.stop_at;
                snap.playing = false;
            }
        }
        TransportView {
            position: snap.position,
            playing: snap.playing,
            speed: snap.speed,
        }
    }
}

/// 底部琴键栏用多大倍率、留不留那条带、画不画键盘。
///
/// `wanted` 是导出那扇在界面 `piano_scale` 之上再乘的那一档，连带「画不画」一起给：
/// `None` = 浮窗，照界面那条且必画；`Some((倍率, 画不画))` = 导出那扇的口径。
/// 倍率 `<=0` 把带整块收回给舞台（落点钉画面底缘），此时画不画都没东西可画。
/// 倍率再大也不能把画面吃光，至少给舞台留 120px。
fn band_scale(area_h: f32, prefs_scale: f32, wanted: Option<(f32, bool)>) -> (f32, bool, bool) {
    let clamp = |s: f32| s.min(((area_h - 120.0) / PANEL_HEIGHT).max(0.1)).max(0.1);
    match wanted {
        None => (clamp(prefs_scale), true, true),
        Some((x, _)) if x <= 0.0 => (clamp(prefs_scale), false, false),
        Some((x, draw)) => (clamp(prefs_scale * x), true, draw),
    }
}

/// 浮窗与离线导出共用的分带：`(琴键栏, 舞台, 键盘摆放)`。
///
/// `reserve` 为真时底部留一条 `PANEL_HEIGHT × scale`，命中线在条顶往下 `BLACK_LIFT`（白键面沿）。
/// 留不留这条带和画不画键盘是两回事（画不画由 [`band_scale`] 第三个返回值管，那条带照样留着），
/// 这里只管几何。带收回给舞台时（用户拍的口径），键盘摆放仍按同样的 `scale` 算 ——
/// 横向槽位不变，只把命中线钉到画面底缘：`fit` 会往下方推 `BLACK_LIFT × scale`，
/// 所以锚点先抬回去那么多。
fn band(area: Rect, scale: f32, reserve: bool) -> (Rect, Rect, KeyboardLayout) {
    if reserve {
        let panel_height = PANEL_HEIGHT * scale;
        let panel = Rect::from_min_size(
            Pos2::new(area.min.x, area.max.y - panel_height),
            Vec2::new(area.width(), panel_height),
        );
        let stage = Rect::from_min_size(
            area.min,
            Vec2::new(area.width(), (area.height() - panel_height).max(1.0)),
        );
        (panel, stage, KeyboardLayout::fit(panel, scale, 27))
    } else {
        let anchor = Rect::from_min_size(
            Pos2::new(area.min.x, area.max.y - BLACK_LIFT * scale),
            Vec2::new(area.width(), 0.0),
        );
        let panel = Rect::from_min_size(
            Pos2::new(area.min.x, area.max.y),
            Vec2::new(area.width(), 0.0),
        );
        (panel, area, KeyboardLayout::fit(anchor, scale, 27))
    }
}

pub struct FxWindowShared {
    fx: SharedFx,
    audio: Option<Shared>,
    visuals: Mutex<Visuals>,
    fallback: Mutex<FallbackClock>,
    frame_clock: Mutex<Option<FrameClock>>,
    size: Mutex<Option<Vec2>>,
    close_requested: AtomicBool,
    /// 底部琴键栏的 `(倍率, 画不画)`（口径见 [`band_scale`]）。浮窗不动这条，所以默认 `None`
    /// = 照界面那条且必画；只有离线导出按导出那扇的两个控件写它。不进 `Visuals`，
    /// 免得被 `sync` 每帧冲掉。
    piano: Mutex<Option<(f32, bool)>>,
}

impl FxWindowShared {
    pub fn new(fx: SharedFx, clock: &TransportClock, state: &EditorState) -> Self {
        let now = Instant::now();
        Self {
            fx,
            audio: clock.shared.clone(),
            visuals: Mutex::new(Visuals::from_state(state)),
            fallback: Mutex::new(FallbackClock {
                snapshot: clock.snapshot(),
                last: now,
                last_root: now,
            }),
            frame_clock: Mutex::new(None),
            size: Mutex::new(None),
            close_requested: AtomicBool::new(false),
            piano: Mutex::new(None),
        }
    }

    /// 离线导出用：底部琴键栏在界面 `piano_scale` 之上再乘多少（带高＝偏移量），以及画不画。
    /// 倍率 `0` = 那条带收回给舞台，落点钉画面底缘，此时 `draw` 不参与（没地方可画）；
    /// 倍率 `>0` 且 `draw=false` 就是「键盘不画、偏移照留」——带仍空着，落点仍在带顶。
    pub fn set_piano(&self, factor: f32, draw: bool) {
        *self.piano.lock().unwrap_or_else(|e| e.into_inner()) = Some((factor, draw));
    }

    fn audio_active(&self) -> bool {
        self.audio
            .as_ref()
            .is_some_and(|shared| shared.lock().audio_active)
    }

    /// 主窗恢复绘制时，把浮窗在最小化期间推进的静音时钟接回真实时钟。
    pub fn resume_state(&self, state: &mut EditorState) {
        if self.audio_active() {
            return;
        }
        let now = Instant::now();
        let snapshot = {
            let fallback = self.fallback.lock().unwrap_or_else(|e| e.into_inner());
            (now.duration_since(fallback.last_root) > ROOT_IDLE_GRACE).then_some(fallback.snapshot)
        };
        if let Some(snapshot) = snapshot {
            state.audio.clock_mut().restore(snapshot);
        }
    }

    pub fn sync_from_state(&self, state: &EditorState) {
        *self.visuals.lock().unwrap_or_else(|e| e.into_inner()) = Visuals::from_state(state);
        if !self.audio_active() {
            let now = Instant::now();
            let mut fallback = self.fallback.lock().unwrap_or_else(|e| e.into_inner());
            fallback.snapshot = state.audio.clock().snapshot();
            fallback.last = now;
            fallback.last_root = now;
        }
    }

    /// 钉死/放开导出时钟。逐帧导出时每帧设一次，交互使用保持 `None`。
    pub fn set_frame_clock(&self, clock: Option<FrameClock>) {
        *self.frame_clock.lock().unwrap_or_else(|e| e.into_inner()) = clock;
    }

    pub fn take_close_requested(&self) -> bool {
        self.close_requested.swap(false, Ordering::AcqRel)
    }

    pub fn builder(&self) -> ViewportBuilder {
        let visuals = self.visuals.lock().unwrap_or_else(|e| e.into_inner());
        let size = self
            .size
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .unwrap_or(DEFAULT_SIZE);
        ViewportBuilder::default()
            .with_title(crate::tr("Playback effects", "播放特效"))
            .with_inner_size(size)
            .with_min_inner_size(MIN_SIZE)
            .with_decorations(true)
            .with_resizable(true)
            .with_window_level(if visuals.always_on_top {
                WindowLevel::AlwaysOnTop
            } else {
                WindowLevel::Normal
            })
            .with_mouse_passthrough(false)
            // 子窗口保持普通装饰窗口；Windows 侧用 composition accent 给客户区
            // 加透明 gradient，不改变标题栏、任务栏和边框。
            .with_transparent(false)
            .with_taskbar(true)
    }

    fn transport(&self, now: Instant) -> TransportView {
        if self.audio_active() {
            let shared = self.audio.as_ref().expect("audio_active 为真时必有共享状态");
            let state = shared.lock();
            return TransportView {
                position: state.position,
                playing: state.params.playing,
                speed: state.params.speed,
            };
        }
        let mut fallback = self.fallback.lock().unwrap_or_else(|e| e.into_inner());
        fallback.advance(now)
    }

    pub fn paint(&self, ctx: &Context, class: ViewportClass) {
        if ctx.input(|i| i.viewport().close_requested()) {
            self.close_requested.store(true, Ordering::Release);
        }
        if class == ViewportClass::EmbeddedWindow {
            egui::Window::new(crate::tr("Playback effects", "播放特效")).show(ctx, |ui| {
                ui.label(crate::tr(
                    "This backend cannot create a native floating window.",
                    "当前后端无法创建原生浮窗。",
                ));
            });
            return;
        }

        let area = ctx.content_rect();
        if area.width() <= 0.0 || area.height() <= 0.0 {
            ctx.request_repaint();
            return;
        }
        if let Some(inner) = ctx.input(|i| i.viewport().inner_rect) {
            let size = inner.size();
            if size.x.is_finite() && size.y.is_finite() && size.x > 0.0 && size.y > 0.0 {
                *self.size.lock().unwrap_or_else(|e| e.into_inner()) = Some(size);
            }
        }

        let visuals = self.visuals.lock().unwrap_or_else(|e| e.into_inner()).clone();
        let wanted = *self.piano.lock().unwrap_or_else(|e| e.into_inner());
        let (scale, reserve, draw) = band_scale(area.height(), visuals.piano_scale, wanted);
        let (panel, stage_area, keyboard) = band(area, scale, reserve);
        let forced = *self.frame_clock.lock().unwrap_or_else(|e| e.into_inner());
        let (transport, now, dt) = resolve_clock(
            forced,
            self.transport(Instant::now()),
            ctx.input(|i| i.time),
            ctx.input(|i| i.stable_dt).clamp(0.0, 0.1),
        );
        let p = ctx.layer_painter(LayerId::background());

        let mut fx = self.fx.lock();
        let stage = fx.stage_active();
        let overlay = fx.overlay_active();
        if !visuals.transparent {
            p.rect_filled(area, 0.0, visuals.theme.window_bg);
            if stage {
                p.rect_filled(panel, 0.0, fx.stage_backdrop(visuals.theme.grid_bg));
            }
        }

        let mut key_played = visuals.key_played;
        let now_seconds = fx.timeline.seconds_at(transport.position) as f64;
        let from = fx.timeline.tick_at_seconds(now_seconds - 0.3);
        for note in fx.timeline.notes_in(from, transport.position + 0.001) {
            let age = now_seconds - fx.timeline.seconds_at(f64::from(note.tick)) as f64;
            if (0.0..0.3).contains(&age) {
                if let Some(at) = key_played.get_mut(note.key as usize) {
                    *at = now - age;
                }
            }
        }
        let opts = DrawOpts {
            names: visuals.flags.show_keynames,
            numbers: visuals.flags.show_keynumbers,
            keyboard: visuals.flags.show_keyboard,
            out_of_range: visuals.flags.show_outofrange,
            current: visuals.current.key,
            playing: transport.playing,
            flats: visuals.flags.flats,
            show_chart: false,
        };
        // 那条勾关掉时整段不落笔（精灵图缺失时 `paint_piano_keys` 自己也是空转，
        // 但这里得让「不画」这件事由开关说了算，而不是靠资源在不在）。
        // 注意只掐这一步：`keyboard` 仍照原几何传给特效当轨道与落点依据，
        // 所以「不画键盘」不会把带收回，落点还在带顶。
        if draw {
            paint_piano_keys(
                &p,
                &visuals.theme,
                visuals.bank.as_deref(),
                &PianoDraw {
                    layout: keyboard,
                    width: area.width(),
                    opts: &opts,
                    keys_held: visuals.keys_held,
                    key_played,
                    now,
                    pointer: None,
                    holding: false,
                    pressing: false,
                },
            );
        }

        let backdrop = if visuals.transparent {
            Color32::TRANSPARENT
        } else if stage {
            fx.stage_backdrop(visuals.theme.grid_bg)
        } else {
            visuals.theme.grid_bg
        };
        let input = FxInput {
            now,
            dt,
            position: transport.position,
            playing: transport.playing,
            speed: transport.speed,
            scale,
            accent: visuals.theme.accent,
            backdrop,
            transparent: visuals.transparent,
            area: stage_area,
            keyboard: Some(keyboard),
        };
        if stage {
            let clip = stage_area.union(panel);
            let stage_painter = Painter::new(ctx.clone(), LayerId::background(), clip);
            fx.paint_stage(ctx, &input, &stage_painter);
        }
        if overlay {
            let overlay_input = FxInput {
                area,
                ..input
            };
            fx.paint_overlay(ctx, &overlay_input);
        }

        let refresh = visuals.refresh_limit.max(1.0);
        ctx.request_repaint_after(Duration::from_secs_f64(1.0 / refresh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fallback(snapshot: TransportSnapshot) -> FallbackClock {
        let now = Instant::now();
        FallbackClock {
            snapshot,
            last: now,
            last_root: now,
        }
    }

    fn snapshot(playing: bool, position: f64) -> TransportSnapshot {
        TransportSnapshot {
            position,
            tempo: 20.0,
            speed: 2.0,
            playing,
            loop_enabled: false,
            loop_start: 0.0,
            loop_end: 0.0,
            stop_at: -1.0,
        }
    }

    #[test]
    fn frame_clock_pins_everything_when_set() {
        let live = TransportView {
            position: 4.0,
            playing: false,
            speed: 2.0,
        };
        let (transport, now, dt) = resolve_clock(None, live, 9.0, 0.5);
        assert_eq!(
            (transport.position, transport.playing, now, dt),
            (4.0, false, 9.0, 0.5),
            "没钉时钟时照常透传实时值"
        );

        let forced = FrameClock {
            now: 1.5,
            dt: (1.0 / 60.0) as f32,
            position: 34.5,
        };
        let (transport, now, dt) = resolve_clock(Some(forced), live, 9.0, 0.5);
        assert_eq!(
            (transport.position, transport.playing, transport.speed, now, dt),
            (34.5, true, 1.0, 1.5, (1.0 / 60.0) as f32),
            "钉了时钟就完全照帧号走"
        );
    }

    #[test]
    fn fallback_clock_advances_only_while_playing() {
        let now = Instant::now();
        let mut paused = fallback(snapshot(false, 10.0));
        paused.last = now - Duration::from_millis(100);
        assert_eq!(paused.advance(now).position, 10.0);

        let mut playing = fallback(snapshot(true, 10.0));
        playing.last = now - Duration::from_millis(100);
        let got = playing.advance(now);
        assert!((got.position - 11.0).abs() < 1e-6, "20 t/s、2 倍速、0.1 秒 = 1 列");
        assert!(got.playing);
    }

    #[test]
    fn fallback_clock_honors_loop_and_stop() {
        let now = Instant::now();
        let mut looped = fallback(snapshot(true, 9.9));
        looped.snapshot.loop_enabled = true;
        looped.snapshot.loop_start = 2.0;
        looped.snapshot.loop_end = 10.0;
        looped.last = now - Duration::from_millis(100);
        assert_eq!(looped.advance(now).position, 2.0);

        let mut stopped = fallback(snapshot(true, 10.0));
        stopped.snapshot.stop_at = 10.5;
        stopped.last = now - Duration::from_millis(100);
        let got = stopped.advance(now);
        assert_eq!(got.position, 10.5);
        assert!(!got.playing, "到 marker_end 要停");
    }

    /// 开着钢琴：底部留一条琴键栏，舞台停在条顶，命中线在条顶往下 `BLACK_LIFT`（白键面沿）。
    #[test]
    fn detached_layout_keeps_piano_outside_stage() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        let (panel, stage, keyboard) = band(area, 1.0, true);
        assert_eq!(panel.height(), PANEL_HEIGHT);
        assert_eq!(stage.max.y, panel.min.y);
        assert_eq!(keyboard.origin.y, panel.min.y + BLACK_LIFT);
        assert!(keyboard.slots > 0);
    }

    /// 倍率打 0（导出那扇把带收回给舞台）：那一条高度整个收回，横向槽位与留着时逐像素
    /// 一致，只把命中线钉到画面底缘 —— 换档不该让整台键盘左右跳。
    #[test]
    fn taking_the_band_back_gives_the_whole_height_to_the_stage() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 720.0));
        for scale in [1.0, 0.75, 1.5] {
            let (_, stage_on, keys_on) = band(area, scale, true);
            let (panel, stage_off, keys_off) = band(area, scale, false);
            assert_eq!(stage_off, area, "收回那条带时舞台要吃满整幅");
            assert!(stage_off.height() > stage_on.height());
            assert_eq!(panel.height(), 0.0, "那条带不留高度");
            assert_eq!(keys_off.origin.y, area.max.y, "命中线要落在画面底缘");
            assert_eq!(keys_off.origin.x, keys_on.origin.x, "横向槽位不该跟着变");
            assert_eq!(keys_off.slots, keys_on.slots);
        }
    }

    /// 导出那扇的倍率档：`None` 照界面那条且必画、`Some((倍率, 画不画))` 里倍率是乘在界面那条
    /// **之上**的，倍率 `0` 既没带也没键盘可画，画面矮时仍要给舞台留 120px。
    #[test]
    fn the_export_scale_sits_on_top_of_the_window_one() {
        assert_eq!(band_scale(720.0, 1.0, None), (1.0, true, true), "浮窗那条路必画");
        assert_eq!(
            band_scale(720.0, 1.0, Some((0.0, true))),
            (1.0, false, false),
            "倍率 0：带收回，横向槽仍照界面那条摆"
        );
        assert_eq!(band_scale(720.0, 1.0, Some((0.0, false))), (1.0, false, false));
        assert_eq!(band_scale(720.0, 1.0, Some((-1.0, true))), (1.0, false, false));
        assert_eq!(band_scale(720.0, 1.0, Some((0.5, true))), (0.5, true, true));
        assert_eq!(
            band_scale(720.0, 1.0, Some((0.5, false))),
            (0.5, true, false),
            "不画键盘也得把那条带留着 —— 偏移就是这条带高"
        );
        assert_eq!(band_scale(720.0, 0.75, Some((2.0, true))), (1.5, true, true), "两档是相乘的");
        assert_eq!(
            band_scale(300.0, 1.0, Some((4.0, true))).0,
            (300.0 - 120.0) / PANEL_HEIGHT,
            "画面矮时夹到留 120px"
        );
        assert_eq!(band_scale(300.0, 1.0, Some((0.001, true))).0, 0.1);
    }

    /// 「不画键盘、偏移照留」那一档：几何必须和画键盘时逐像素相同（带仍留着、落点仍在带顶），
    /// 差别只在 `band_scale` 的第三个返回值。少画一笔，不该挪动任何东西。
    #[test]
    fn an_undrawn_keyboard_keeps_the_band_and_the_landing_line() {
        let area = Rect::from_min_size(Pos2::ZERO, Vec2::new(1920.0, 1080.0));
        let (scale, reserve, draw) = band_scale(area.height(), 1.0, Some((1.0, false)));
        assert_eq!((reserve, draw), (true, false));
        let drawn = band(area, scale, true);
        let bare = band(area, scale, reserve);
        assert_eq!(drawn, bare, "画不画键盘不该改变任何矩形");
        assert!(bare.0.height() > 0.0, "那条带仍占着高度");
        assert_eq!(bare.1.max.y, bare.0.min.y, "舞台停在带顶");
        assert_eq!(bare.2.origin.y, bare.0.min.y + BLACK_LIFT * scale, "落点还在带顶");
    }
}
