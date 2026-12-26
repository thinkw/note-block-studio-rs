//! 底部状态栏：字段顺序、推进量、分隔线位置全部照原版 `control_draw.gml` 2040-2159。
//!
//! 操作提示独立绘制在状态栏上方，不占用状态栏字段和按钮的位置。

use egui::{pos2, vec2, Align2, Color32, Painter, Rect, Sense, Stroke, StrokeKind, Ui};

use crate::commands::Command;
use crate::fonts::main_font;
use crate::icons::Bank;
use crate::state::{EditorState, Flag};
use crate::theme::{Theme, ThemeKind};
use crate::tr;

/// 原版文本顶边在 `rh - 18`，本条高 24 → 条内 y = 6。
const TEXT_Y: f32 = 6.0;
/// 原版分隔线在 `rh - 20`、长 18 → 比文本再高 2px。
const SEP_Y: f32 = 4.0;
/// 端口自加（用户要求）：最右侧琴键开关的尺寸。
const TOGGLE_W: f32 = 42.0;
const TOGGLE_H: f32 = 18.0;

/// 走动的 `xx`：一格文本 + 推进量 + 分隔线 + 4px 间距，和原版每格的写法一一对应。
struct Fields<'a> {
    p: &'a Painter,
    th: &'a Theme,
    x: f32,
    y: f32,
}

impl<'a> Fields<'a> {
    /// 画完把游标推到下一格的起点。
    fn text(&mut self, color: Color32, s: String, advance: f32) {
        self.draw(color, s);
        self.x += advance;
        Bank::separator(self.p, pos2(self.x - 1.0, self.y + SEP_Y - TEXT_Y), self.th);
        self.x += 4.0;
    }

    /// 最后一格：原版画完既不推进也不画分隔线。
    fn last(&mut self, color: Color32, s: String) {
        self.draw(color, s);
    }

    fn draw(&self, color: Color32, s: String) {
        self.p.text(
            pos2(self.x, self.y),
            Align2::LEFT_TOP,
            s,
            main_font(),
            color,
        );
    }
}

pub fn show_status_bar(state: &mut EditorState, ui: &mut Ui) {
    let th = state.theme.clone();
    let area = ui.max_rect();
    let p = ui.painter();
    p.rect_filled(area, 0.0, th.panel);
    // 原版 2041-2044：灰色 1px 线在 `rh - 24`；非 Fluent（theme != 3）再补一条白线。
    p.rect_filled(
        Rect::from_min_size(area.min, vec2(area.width(), 1.0)),
        0.0,
        Color32::from_gray(128),
    );
    if th.kind != ThemeKind::Fluent {
        p.rect_filled(
            Rect::from_min_size(pos2(area.min.x, area.min.y + 1.0), vec2(area.width(), 1.0)),
            0.0,
            Color32::WHITE,
        );
    }

    let right = area.right() - if crate::app::piano_forced_by_fx(state) { 4.0 } else { TOGGLE_W + 8.0 };
    let end = if state.player { right } else { right - 286.0 };
    let fields = p.with_clip_rect(area.intersect(Rect::from_min_max(area.min, pos2(end - 4.0, area.bottom()))));
    let mut f = Fields { p: &fields, th: &th, x: area.min.x + 4.0, y: area.min.y + TEXT_Y };
    let cur = &state.current;
    f.text(th.text, format!("{}{}", tr("Instrument: ", "音色: "), instrument_label(state, cur.instrument)), 180.0);
    f.text(th.text, format!("{}{}", tr("Key: ", "音: "), key_name(state, cur.key)), 75.0);
    // 原版只在画笔属性被改过之后才显示这三格。
    if cur.velocity != 100 || cur.panning != 100 || cur.pitch != 0 {
        f.text(th.text, format!("{}{}", tr("Velocity: ", "音量: "), cur.velocity), 100.0);
        f.text(th.text, format!("{}{}", tr("Panning: ", "声道: "), cur.panning as i32 - 100), 95.0);
        f.text(th.text, format!("{}{}", tr("Pitch: ", "音高: "), cur.pitch), 85.0);
    }

    let hover = state.hover_cell;
    f.text(th.text, format!("{}{}", tr("Tick: ", "位置: "), hover.map_or(tr("None", "无").to_string(), |(t, _)| t.to_string())), 90.0);
    f.text(th.text, format!("{}{}", tr("Layer: ", "层: "), hover.map_or(tr("None", "无").to_string(), |(_, l)| (l + 1).to_string())), 90.0);
    let selected = state.doc.selection.notes.len();
    f.text(
        th.text,
        format!("{}{selected} / {}", tr("Selected: ", "已选择: "), state.doc.song.total_blocks + selected),
        160.0,
    );

    // 悬停格里有音符时后面四格换成那一格的属性（原版 `hovernote`）；
    // 选中的音符已从歌曲里摘出，所以此时悬停格读不到东西，和原版一致。
    let hovered = hover.and_then(|(t, l)| state.doc.song.get(t, l));
    if let Some(n) = hovered {
        f.text(th.text, format!("{}{}", tr("Key: ", "音: "), key_name(state, n.key)), 90.0);
        f.text(th.text, format!("{}{}", tr("Velocity: ", "音量: "), n.velocity), 110.0);
        f.text(th.text, format!("{}{}", tr("Panning: ", "声道: "), pan_text(n.panning)), 120.0);
        let sign = if n.pitch > 0 { "+" } else { "" };
        f.last(th.text, format!("{}{sign}{}", tr("Pitch: ", "音高: "), if crate::lang() == 1 { format!("{}微分", n.pitch) } else { format!("{} cents", n.pitch) }));
    } else {
        if let Some(m) = autosave_in(state) {
            // 英文复数按整除后的值判（原版 `condstr(ceil(tonextsave)<>1, "s")`）。
            let word = tr("minute", "分钟");
            f.text(
                th.text,
                format!("{}{m} {}{}", tr("Next auto-save: ", "下次自动保存: "), word, if crate::lang() == 0 && m != 1 { "s" } else { "" }),
                210.0,
            );
        }
        if state.prefs.show_sound_count {
            let channels = if state.prefs.extended_voices { 1024 } else { 256 };
            let sounds = state.audio.active_voices();
            let color = if sounds > channels {
                Color32::from_rgb(255, 0, 0)
            } else {
                th.text
            };
            f.last(color, format!("{}{sounds} / {channels}", tr("Sounds: ", "声音数: ")));
        }
    }

    // 端口自加（用户要求）：最右侧琴键开关。原版右端是 MIDI 设备名列
    // （实时 MIDI 未接，消息借用该位置显示），开关占最右一段、消息向左让位。
    // 特效把琴键栏钉死期间（舞台独占、方块排按键对齐）这个开关点了没反应，
    // 整条收起来、消息回到右边缘，关掉特效才放回来（用户要求）。
    if !state.player {
        let at = pos2(end, area.top() + 2.0);
        let enabled = !crate::grid::canvas_blocked(state);
        let pct = state.horizontal_target() * 100.0;
        let label = if pct < 10.0 { format!("↔ {pct:.1}%") } else { format!("↔ {pct:.0}%") };
        let ratio = ui.put(Rect::from_min_size(at, vec2(74.0, 20.0)), egui::Button::new(label))
            .on_hover_text(tr("Time axis · Double-click to restore 100%", "横向压缩 · 双击恢复 100%"));
        // 快速点完「适应曲宽」再双击倍率，egui 可能把第二次点击计为三击。
        if enabled && (ratio.double_clicked() || ratio.triple_clicked()) {
            state.set_horizontal(ui.ctx(), 1.0, false, state.visible_song_center().x);
        }
        let fit = Rect::from_min_size(at + vec2(78.0, 0.0), vec2(70.0, 20.0));
        if ui.put(fit, egui::Button::new(tr("Fit width", "适应曲宽"))).clicked() && enabled {
            state.fit_width(ui.ctx());
        }
        zoom_controls(state, ui, at + vec2(154.0, 0.0));
    }
    let p = ui.painter().clone();
    let forced = crate::app::piano_forced_by_fx(state);
    if !forced {
        let btn = Rect::from_min_size(
            pos2(
                area.max.x - TOGGLE_W - 4.0,
                area.min.y + (24.0 - TOGGLE_H) / 2.0,
            ),
            vec2(TOGGLE_W, TOGGLE_H),
        );
        let resp = ui.allocate_rect(btn, Sense::click());
        if !state.menubar_open && resp.clicked() {
            state.emit(Command::ToggleFlag(Flag::ShowPiano));
        }
        let on = state.flags.show_piano;
        let (bg, fg) = if resp.hovered() {
            (th.button_hover, th.text)
        } else {
            (th.button, if on { th.accent } else { th.text_dim })
        };
        p.rect_filled(btn, 3.0, bg);
        p.rect_stroke(
            btn,
            3.0,
            Stroke::new(1.0_f32, Color32::from_gray(128)),
            StrokeKind::Inside,
        );
        p.text(
            btn.center(),
            Align2::CENTER_CENTER,
            tr("Keys", "琴键").to_string(),
            main_font(),
            fg,
        );
    }
}

const FADE_IN: f32 = 0.1;
const HOLD_END: f32 = FADE_IN + 1.5;
const FADE_OUT: f32 = 0.25;

pub(crate) fn message_opacity(age: f32, initial: f32) -> f32 {
    let rise = initial + (1.0 - initial) * (age / FADE_IN).min(1.0);
    rise.min(1.0 - (age - HOLD_END) / FADE_OUT).clamp(0.0, 1.0)
}

/// 仅向独立图层提交图元，不注册 Area 或控件，鼠标仍由下方的琴键、画布接收。
pub(crate) fn paint_message(state: &EditorState, ctx: &egui::Context, bar: Rect) {
    let Some((text, sent)) = &state.message else { return };
    let age = sent.elapsed().as_secs_f32();
    if age >= HOLD_END + FADE_OUT || text.is_empty() {
        return;
    }
    if age < FADE_IN || age >= HOLD_END {
        ctx.request_repaint();
    } else {
        ctx.request_repaint_after(std::time::Duration::from_secs_f32(HOLD_END - age));
    }

    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("operation_message"));
    let mut p = ctx.layer_painter(layer);
    p.set_opacity(message_opacity(age, state.message_start_opacity));
    let th = &state.theme;
    let dark = th.kind == ThemeKind::Dark || (th.kind == ThemeKind::Fluent && th.fdark);
    let bg = if dark { Color32::from_gray(45) } else { th.panel };
    let ink = if dark { th.accent(6) } else { th.accent };
    let edge = if dark { Color32::WHITE } else { th.text };
    let pad = vec2(12.0, 8.0);
    let width = (bar.width() - 48.0).clamp(1.0, 400.0);
    let mut job = egui::text::LayoutJob::simple(text.clone(), main_font(), ink, width);
    job.wrap.max_rows = 3;
    let label = p.layout_job(job);
    let max = bar.right_top() - vec2(12.0, 12.0);
    let rect = Rect::from_min_max(max - label.size() - pad * 2.0, max);
    let shadow = egui::epaint::Shadow {
        offset: [0, 2],
        blur: 8,
        spread: 0,
        color: Color32::from_black_alpha(48),
    };
    p.add(shadow.as_shape(rect, 6));
    p.rect_filled(rect, 6, bg.gamma_multiply(0.95));
    p.rect_stroke(rect, 6, Stroke::new(1.0, edge.gamma_multiply(0.14)), StrokeKind::Inside);
    p.galley(rect.min + pad, label, ink);
}

/// 原版 `get_keyname(key, 1)`：状态栏永远带八度。
fn key_name(state: &EditorState, key: u8) -> String {
    nbs_core::model::key_name(key, true, state.flags.flats)
}

/// 原版 `condstr(pan < 100, "L ", "R ") + " " + abs(pan - 100)`，100 写中央。
fn pan_text(pan: u8) -> String {
    if pan == 100 {
        tr("Center", "中央").to_string()
    } else {
        let side = if pan < 100 { "L" } else { "R" };
        format!("{side}  {}", (pan as i32 - 100).abs())
    }
}

/// 原版 `instrument.name`：自定义乐器要用歌里的名字，空名字回落编号
/// （编号样式取自原版新增自定义乐器的默认名 "Custom instrument #N"）。
fn instrument_label(state: &EditorState, idx: u8) -> String {
    if let Some(ins) = nbs_core::instruments::instrument(idx) {
        return ins.name.to_string();
    }
    let j = idx as usize - nbs_core::model::FIRST_CUSTOM_INDEX as usize;
    match state.doc.song.custom_instruments.get(j) {
        Some(ci) if !ci.name.trim().is_empty() => ci.name.clone(),
        _ => format!("{}{}", tr("Custom instrument #", "自定义音色 "), j + 1),
    }
}

/// 原版 `if (autosave && filename_ext(filename) = ".nbs")` 的剩余分钟数。
fn autosave_in(state: &EditorState) -> Option<u32> {
    let mins = state.prefs.autosave_interval() as f64;
    let is_nbs = state
        .doc
        .song
        .filename
        .as_ref()
        .and_then(|p| p.extension().map(|e| e == "nbs"))
        .unwrap_or(false);
    if mins <= 0.0 || !is_nbs {
        return None;
    }
    let left = mins * 60.0 - state.last_autosave.elapsed().as_secs_f64();
    Some((left / 60.0).ceil().max(0.0) as u32)
}

fn zoom_controls(state: &mut EditorState, ui: &mut Ui, at: egui::Pos2) {
    let rect = Rect::from_min_size(at, vec2(58.0, 20.0));
    let ctx = ui.ctx().clone();
    let pct = state.canvas_target(ctx.native_pixels_per_point().unwrap_or(1.0)) * 100.0;
    let enabled = !state.menubar_open && state.window.is_none() && state.context_menu.is_none();
    if let Some(mut input) = state.zoom.input.take() {
        let id = ui.scope_id().with("canvas_percent");
        let response = ui.put(rect, egui::TextEdit::singleline(&mut input).id(id)
            .align(Align2::CENTER_CENTER).char_limit(10));
        // 第一次点击已把按钮换成输入框，第二次点击可能仍由上一帧的按钮接收。
        let reset = enabled && ui.rect_contains_pointer(rect) && ui.input(|i| {
            i.pointer.button_double_clicked(egui::PointerButton::Primary)
                || i.pointer.button_triple_clicked(egui::PointerButton::Primary)
        });
        if reset {
            response.surrender_focus();
            state.reset_window_scale(&ctx);
        } else if !enabled || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            response.surrender_focus();
        } else if response.lost_focus() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            if let Ok(value) = input.trim().trim_end_matches('%').trim().parse::<f32>() {
                state.set_canvas_zoom(&ctx, value / 100.0, false);
            }
            response.surrender_focus();
        } else {
            state.zoom.input = Some(input);
        }
    } else {
        let label = if pct < 10.0 { format!("{pct:.1}%") } else { format!("{pct:.0}%") };
        let r = ui.put(rect, egui::Button::new(label))
            .on_hover_text(tr(
                "Click to enter zoom (1–400%) · Double-click to reset to 100% (Ctrl+0)",
                "单击输入倍率（1%～400%）· 双击恢复 100%（Ctrl+0）",
            ));
        if enabled && r.clicked() {
            state.zoom.input = Some(String::new());
            ctx.memory_mut(|m| m.request_focus(ui.scope_id().with("canvas_percent")));
            ctx.request_repaint();
        }
    }
    let fit = Rect::from_min_size(at + vec2(62.0, 0.0), vec2(70.0, 20.0));
    if ui.put(fit, egui::Button::new(tr("Fit song", "适应整曲"))).clicked() && enabled {
        state.fit_song(&ctx);
    }
}

#[cfg(test)]
mod message_tests {
    use super::*;

    #[test]
    fn fade_and_replacement_keep_the_current_opacity() {
        assert_eq!(message_opacity(0.0, 0.0), 0.0);
        assert_eq!(message_opacity(0.05, 0.0), 0.5);
        assert_eq!(message_opacity(0.0, 0.5), 0.5);
        assert_eq!(message_opacity(0.1, 0.0), 1.0);
        assert_eq!(message_opacity(HOLD_END, 0.0), 1.0);
        assert_eq!(message_opacity(HOLD_END + 0.125, 1.0), 0.5);
        assert_eq!(message_opacity(HOLD_END + FADE_OUT, 1.0), 0.0);
    }

    #[test]
    fn message_is_above_the_bar_and_clicks_reach_the_widget_below() {
        let _prefs = crate::isolate_prefs();
        let ctx = egui::Context::default();
        let mut state = EditorState::for_test();
        let bar = Rect::from_min_max(pos2(0.0, 400.0), pos2(600.0, 424.0));
        let at = pos2(560.0, 372.0);
        let mut clicked = false;
        state.set_message("old action");
        state.set_message("latest action");
        for down in [None, Some(true), Some(false)] {
            state.message.as_mut().unwrap().1 = std::time::Instant::now()
                - std::time::Duration::from_millis(300);
            let mut input = egui::RawInput::default();
            input.events.push(egui::Event::PointerMoved(at));
            if let Some(pressed) = down {
                input.events.push(egui::Event::PointerButton {
                    pos: at, pressed, button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            let out = crate::test_frame(&ctx, input, |ui| {
                let button = Rect::from_center_size(at, vec2(80.0, 26.0));
                clicked |= ui.allocate_rect(button, Sense::click()).clicked();
                paint_message(&state, &ctx, bar);
            });
            let mut labels = 0;
            for shape in out.shapes {
                if let egui::Shape::Text(t) = shape.shape {
                    assert_ne!(t.galley.text(), "old action");
                    if t.galley.text() == "latest action" {
                        labels += 1;
                        assert!(t.pos.y + t.galley.size().y <= bar.top() - 12.0);
                        assert!(Rect::from_min_size(t.pos, t.galley.size()).contains(at));
                    }
                }
            }
            assert_eq!(labels, 1);
        }
        assert!(clicked);
    }
}
