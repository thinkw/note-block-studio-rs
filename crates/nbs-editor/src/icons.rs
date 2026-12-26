//! 原版精灵图（`spr_icons` / `spr_layericons` / `spr_macroicons` / `spr_frame1` / `spr_frame4`
//! / `spr_volume` / `spr_stereo` / `spr_tempobox` / `spr_layerbox` / `spr_iconbar`
//! / `spr_minecraft` / `spr_numbers`）
//! 的加载与绘制，对应原版的 `draw_icon` / `draw_icon_insbox` / `draw_layericon` /
//! `draw_macroicon`。
//!
//! 帧号就是原版 `enum icons` 的下标：精灵的 PNG 按 `.yy` 里 `frames` 的书写顺序
//! 落成 `assets/icons/<集合>/<序号>.png`，所以这里可以直接按序号取。
//!
//! 资源缺失时整个精灵库为 `None`，调用方退回文字按钮 —— 不画假图标。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{
    pos2, Color32, ColorImage, Context, Id, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2,
};

use crate::theme::{Theme, ThemeKind};

/// 原版 `enum icons` 的帧号。
pub mod frame {
    pub const NEW: usize = 0;
    pub const OPEN: usize = 1;
    pub const SAVE: usize = 2;
    /// 原版只把「另存为」喂给 macOS 原生菜单的图标（`icon_menubar`），端口没有那条菜单，
    /// 界面上的另存为走的是文件菜单文字项。此常量仅作精灵表镜像。
    pub const SAVE_AS: usize = 3;
    pub const PLAY: usize = 4;
    /// 播放中显示的暂停图标（原版 `icons.PLAY + playing`）。
    pub const PAUSE: usize = 5;
    pub const STOP: usize = 6;
    pub const BACK: usize = 7;
    pub const FORWARD: usize = 8;
    /// 原版这一帧既是「键盘录音」按钮，也是所有拖条的圆形手柄
    /// （`draw_dragbar` 里 `draw_sprite(spr_icons, 9, …)`）。
    pub const RECORD: usize = 9;
    /// 同上：拖条手柄用的就是录音图标那一帧。
    pub const DRAG_KNOB: usize = 9;
    pub const LOOP_INACTIVE: usize = 53;
    /// 原版没有单独取这帧，写的是 `icons.LOOP_INACTIVE + current_song.loop_session`
    /// （`control_draw.gml:1917`）；端口保持同一个算式，所以这帧靠 +1 走到。
    pub const LOOP: usize = 54;
    pub const METRONOME_INACTIVE: usize = 55;
    pub const METRONOME_1: usize = 56;
    pub const METRONOME_2: usize = 57;
    pub const EDITMODE_KEY: usize = 58;
    pub const EDITMODE_VEL: usize = 59;
    pub const EDITMODE_PAN: usize = 60;
    pub const EDITMODE_PIT: usize = 61;
    pub const INSBOX_EXPAND: usize = 62;
    pub const INSBOX_COLLAPSE: usize = 63;
    /// 菜单里的勾（`icons.CHECK`，`check()` 在 Dark 主题会取 +2 的 `CHECK_INACTIVE` 帧，
    /// 那帧是白字蒙版而不是「灰掉」）。
    pub const CHECK: usize = 50;
    pub const CHECK_DARK: usize = 52;
    /// 子菜单箭头（`icons.SUB_MENU`），同样是白字蒙版，靠染色出黑/白/灰。
    pub const SUB_MENU: usize = 51;
    /// 自定义音色的角标底。
    pub const CUSTOM_INS_OVERLAY: usize = 31;
    /// 原版给「没有专属图标的乐器」用的通用音色图标（`icons.INS_1 + first_custom_index`）。
    pub const CUSTOM_INS_BASE: usize = 30;
    pub const INS_1: usize = 10;
    /// 装机版 3.12 的内置乐器图标：`spr_icons` 帧 10..29 共 20 帧（铜块一族占了 26..29）。
    pub const BUILTIN_ICON_FRAMES: usize = 20;
    // 原版 32/34/36/38/40/42 是同一批图标的灰态；`icon(..., locked = true)` 会减 1 取到它们。
    pub const UNDO: usize = 33;
    pub const REDO: usize = 35;
    pub const COPY: usize = 37;
    pub const CUT: usize = 39;
    pub const PASTE: usize = 41;
    pub const DELETE: usize = 43;
    pub const INFORMATION: usize = 44;
    pub const PROPERTIES: usize = 45;
    pub const INSTRUMENTS: usize = 46;
    /// 原版 `icons_init.gml:53` 的 MIDI_INPUT（设备管理器按钮）。
    pub const MIDI_INPUT: usize = 47;
    pub const HELP: usize = 48;
    pub const INTERNET: usize = 49;
}

/// 原版 `spr_layericons` 的帧号：图层行左侧那 7 个按钮，从左到右就是 0..6。
///
/// Fluent 皮的 `spr_layericons_f` 用同一批下标加偏移取帧（`draw_layericon.gml:33` 起
/// 的 `+ 9` / `+ 18` 两条），换算在 [`Bank::layer_button`] 里做。
/// 端口调用点以 `layer_icon::` 别名引用（`layers_panel.rs`）。
pub mod layer {
    pub const LOCK: usize = 0;
    pub const SOLO: usize = 1;
    pub const SELECT: usize = 2;
    pub const ADD: usize = 3;
    pub const REMOVE: usize = 4;
    pub const UP: usize = 5;
    pub const DOWN: usize = 6;
}

/// 原版宏条的 15 个图标（`spr_macroicons`），间距 25、图标 16×16。
///
/// 帧号顺序 = 宏条从左到右的按钮顺序，见 `layers_panel.rs` 的 `MACRO_BTNS`。
pub mod macro_icon {
    pub const TREMOLO: usize = 0;
    pub const STEREO: usize = 1;
    pub const ARPEGGIO: usize = 2;
    pub const PORTAMENTO: usize = 3;
    pub const VIBRATO: usize = 4;
    pub const STAGGER: usize = 5;
    pub const CHORUS: usize = 6;
    pub const VELOCITY_LFO: usize = 7;
    pub const FADE_IN: usize = 8;
    pub const FADE_OUT: usize = 9;
    pub const REPLACE_KEY: usize = 10;
    pub const SET_VELOCITY: usize = 11;
    pub const SET_PANNING: usize = 12;
    pub const SET_PITCH: usize = 13;
    pub const RESET: usize = 14;
}

/// 原版 `spr_piano` 的帧号（每组 40×121）。
///
/// 原版 `draw_piano_key` 的换算是 `sprite_offset = 6 * (theme == 3)`，Fluent 深色再 `+6`；
/// 但三张淡出蒙版（`3/4/5`）只加 `sprite_offset`、不加深色偏移 —— 原版工程里
/// Fluent 深色那组确实只有 12/13/14 三帧，蒙版是共用的。
///
/// 偏离原版（用户要求，见 `piano.rs` 顶部）：端口去掉了琴键两侧的渐隐，所以
/// `*_FADE` 三帧和按 `offset + dark` 累加出来的 `DARK_GROUP` 都没有直接调用点，
/// 只作为精灵表帧号镜像保留。
pub mod piano_frame {
    pub const WHITE: usize = 0;
    pub const BLACK_FACE: usize = 1;
    pub const BLACK_BACK: usize = 2;
    pub const WHITE_FADE: usize = 3;
    pub const BLACK_FACE_FADE: usize = 4;
    pub const BLACK_BACK_FADE: usize = 5;
    /// 每组帧数：`sprite_offset = 6 * (theme == 3)`。
    pub const GROUP: usize = 6;
    /// Fluent 深色组的起始帧。
    pub const DARK_GROUP: usize = 12;
}

/// 原版 `draw_block` 里 `(use_colors, use_shapes)` 选出的那套方块精灵。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BlockSet {
    /// `spr_block_color`
    Color,
    /// `spr_block_color_shape`
    ColorShape,
    /// `spr_block_shape`
    Shape,
    /// `spr_block`（原版 `!use_colors && !use_shapes`，只有一帧）
    Plain,
}

/// 原版贴图表给自定义乐器留的帧数（`(i - first_custom) % 18 + first_custom`）。
/// 3.11 的表比 3.12 少 4 帧，取模算出的号会滑到别的素材上，所以钉成常量。
pub const CUSTOM_FRAMES: usize = 18;

/// 主界面画一枚音符时取方块精灵的第几帧：内置按序号，自定义在那 18 帧里循环。
/// 这个算式原本内联在 `grid.rs::push_note`，抽出来是因为瀑布胶囊的底色要取同一帧
/// 的平均色（「和主界面同色」）—— 两处各写一遍迟早会飘。
pub fn block_frame(instrument: usize, first_custom: usize) -> usize {
    if instrument >= first_custom {
        (instrument - first_custom) % CUSTOM_FRAMES + first_custom
    } else {
        instrument
    }
}

/// 当前格子尺寸下的图集模板。方格用一片，窄格保留左右边缘。
pub(crate) struct BlockSlices {
    slices: Vec<[(Rect, Rect); 3]>,
    pub texture: egui::TextureId,
    pub parts: usize,
}

impl BlockSlices {
    pub fn append(&self, mesh: &mut egui::Mesh, at: Pos2, frame: usize, opacity: f32) {
        let tint = alpha_tint(opacity);
        let parts = &self.slices[frame.min(self.slices.len() - 1)];
        for &(dst, uv) in &parts[..self.parts] {
            mesh.add_rect_with_uv(dst.translate(at.to_vec2()), uv, tint);
        }
    }
}

/// 一行摆完所有帧的小图集。
#[derive(Clone)]
struct Strip {
    tex: TextureHandle,
    fw: f32,
    fh: f32,
    count: usize,
}

impl Strip {
    /// `nearest`：原版 Fluent+hires 用 `gpu_set_texfilter(false)`（最近邻）画 4 倍源图，
    /// 最近邻采样才等效；其余精灵维持线性过滤。
    fn load(ctx: &Context, dir: &Path, fw: u32, fh: u32, nearest: bool) -> Option<Strip> {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("png"))
            .collect();
        paths.sort();
        if paths.is_empty() {
            return None;
        }
        let mut img = ColorImage::filled([paths.len() * fw as usize, fh as usize], Color32::TRANSPARENT);
        let row = img.width();
        for (i, path) in paths.iter().enumerate() {
            let Ok(decoded) = image::open(path) else { continue };
            let rgba = decoded.to_rgba8();
            let (w, h) = (rgba.width(), rgba.height());
            if w > fw || h > fh {
                eprintln!("nbs-editor: 图标 {path:?} 尺寸 {w}x{h} 超出 {fw}x{fh}，已跳过");
                continue;
            }
            let x0 = i * fw as usize;
            for y in 0..h as usize {
                for x in 0..w as usize {
                    let p = rgba.get_pixel(x as u32, y as u32).0;
                    img.pixels_mut()[y * row + x0 + x] = Color32::from_rgba_unmultiplied(p[0], p[1], p[2], p[3]);
                }
            }
        }
        let name = dir.file_name()?.to_string_lossy().into_owned();
        let options = if nearest {
            TextureOptions::NEAREST
        } else {
            TextureOptions::LINEAR
        };
        Some(Strip {
            tex: ctx.load_texture(name, img, options),
            fw: fw as f32,
            fh: fh as f32,
            count: paths.len(),
        })
    }

    fn blit(&self, p: &egui::Painter, at: Pos2, index: usize, size: Vec2, tint: Color32) {
        let index = index.min(self.count.saturating_sub(1));
        let total = self.count as f32 * self.fw;
        let u0 = index as f32 * self.fw / total;
        let u1 = u0 + self.fw / total;
        p.image(
            self.tex.id(),
            Rect::from_min_size(at, size),
            Rect::from_min_max(egui::pos2(u0, 0.0), egui::pos2(u1, 1.0)),
            tint,
        );
    }

    /// 原生尺寸。
    fn draw(&self, p: &egui::Painter, at: Pos2, index: usize, tint: Color32) {
        self.blit(p, at, index, Vec2::new(self.fw, self.fh), tint);
    }

    /// 只取源图的一段列区间画到 `rect`（行底要按面板宽分段拉伸用，见 `layer_row`）。
    fn blit_cols(
        &self,
        p: &egui::Painter,
        rect: Rect,
        index: usize,
        cols: (f32, f32),
        tint: Color32,
    ) {
        if rect.width() <= 0.0 || cols.1 <= cols.0 {
            return;
        }
        let index = index.min(self.count.saturating_sub(1));
        let total = self.count as f32 * self.fw;
        let u0 = (index as f32 * self.fw + cols.0) / total;
        let u1 = (index as f32 * self.fw + cols.1) / total;
        p.image(
            self.tex.id(),
            rect,
            Rect::from_min_max(egui::pos2(u0, 0.0), pos2(u1, 1.0)),
            tint,
        );
    }

    /// 按 `u` 等比缩放绘制（琴键面板独立缩放用；贴图拉伸，与方块精灵缩放同法）。
    fn draw_scaled(&self, p: &egui::Painter, at: Pos2, index: usize, u: f32, tint: Color32) {
        self.blit(p, at, index, Vec2::new(self.fw * u, self.fh * u), tint);
    }
}

/// 一次图标点击的结果。原版 `draw_icon` 对快进 / 快退返回「按住」，
/// 其余返回「抬手」，所以两个都要暴露给调用方。
#[derive(Clone, Copy, Default)]
pub struct IconHit {
    pub clicked: bool,
    /// 悬停且按住（原版 `a = 2`）。
    pub held: bool,
}

/// 已加载的精灵集合。
#[derive(Clone)]
pub struct Bank {
    icons: Strip,
    icons_light: Strip,
    icons_dark: Strip,
    icons_accent: Strip,
    layer: Strip,
    layer_fluent: Strip,
    macro_ikon: Strip,
    frame1: Strip,
    frame4: Strip,
    /// 歌曲标签条（draw_song_tabs / draw_song_tab）：30 帧 4x31、关闭叉 4 帧 9x9、加号 15x15。
    songtab: Strip,
    closetab: Strip,
    newtab: Strip,
    numbers: Strip,
    minecraft: Strip,
    minecraft_fluent: Strip,
    yesno: Strip,
    yesno_fluent: Strip,
    volume: Strip,
    volume_fluent: Strip,
    stereo: Strip,
    stereo_fluent: Strip,
    tempobox: Strip,
    layerbox: Strip,
    iconbar: Strip,
    piano: Strip,
    block_color: Strip,
    block_color_shape: Strip,
    block_shape: Strip,
    block: Strip,
    block_sel: Strip,
    instrumenticons: Strip,
    numbers_mc: Strip,
    /// 消音器导引带：16x1 的一行渐变，纵向拉伸成一条 8px 宽的竖带，原点 x = 1。
    wall: Strip,
    /// 事件乐器角标：`spr_tempo_changer_label`（7x7，乐器格子里）与
    /// `spr_tempo_changer_label_mc`（11x11，音符格子里），0 = 速度调节器、1 = 消音器。
    tempo_label: Strip,
    tempo_label_mc: Strip,
    /// `spr_interface1`（2x2、每主题 8 帧）：原版 `draw_area` 的四角 + 四边框。
    interface: Strip,
    marker: Strip,
    back: Strip,
    button_arrow: Strip,
    /// 悬停琴键的五线谱（draw_notechart）拆成两条（整条 3840px 超出纹理上限）：
    /// 面板 320x320、每主题 1 帧（原版帧号 0/3/6/9 = 3*theme）。
    notechart: Strip,
    /// 指针 20x20（原版 320 帧裁掉全透明边）、每主题 2 帧
    /// （原版帧号 1/2 + 3*theme，导出后帧 = 2*主题序号 + 右缘）。
    notechart_pointer: Strip,
    /// G/F 谱号（各带原版原点，绘制封装里减掉）。
    gclef: Strip,
    fclef: Strip,
    /// 升 / 降号音符（49x150、原点 (30,74)，帧 = accidental + 2 * (key > 22)）。
    note_sharp: Strip,
    note_flat: Strip,
    /// 欢迎窗（draw_window_greeting）：logo（3 帧）、捐赠横幅（4 帧）、动作图标
    /// bigicons（Fluent 另有 _f/_d 两套）。原点 (28,32) 的 logo 在绘制封装里换算成左上角。
    logo: Strip,
    donate: Strip,
    bigicons: Strip,
    bigicons_f: Strip,
    bigicons_d: Strip,
    /// 动作按钮底图 spr_frame2 / 最近歌曲行 spr_frame5：15 帧横排会超纹理上限，
    /// 按主题方言拆成五条（每条 3 帧：常态 / 悬停 / 按下）。
    frame2: Strip,
    frame2_retro: Strip,
    frame2_dark: Strip,
    frame2_fluent: Strip,
    frame2_fluent_d: Strip,
    frame5: Strip,
    frame5_retro: Strip,
    frame5_dark: Strip,
    frame5_fluent: Strip,
    frame5_fluent_d: Strip,
    /// 主题色取色器（`draw_window_set_accent`）：色相/饱和方块 `spr_hsv` 187x225、
    /// 明度条 `spr_value` 240x8（整条按当前色相/饱和调制）、`spr_radiobox` 12x12
    /// 的两个游标（18 = 方块上的圈，21 = 明度条上的竖标）。
    hsv: Strip,
    value: Strip,
    radiobox: Strip,
    /// hires 档（原版 `hires = window_scale > 1.25`，`control_create.gml:110`，只在
    /// Fluent 主题生效）：画布内的六条换 4 倍源图。工具栏 / 弹窗属于 chrome 不缩放、
    /// 方块与乐器图标原版就不换，都不在这里。缺素材时为 None，绘制处退回普通条。
    frame4_hires: Option<Strip>,
    layer_fluent_hires: Option<Strip>,
    macro_ikon_hires: Option<Strip>,
    volume_fluent_hires: Option<Strip>,
    stereo_fluent_hires: Option<Strip>,
    tempobox_hires: Option<Strip>,
}

/// 三态：0 常态、1 悬停、2 悬停且按住。
fn pointer_state(hovered: bool, held: bool) -> usize {
    match (hovered, held) {
        (true, true) => 2,
        (true, false) => 1,
        _ => 0,
    }
}

/// 拖动按钮与绘制控件共用命中框，补足 egui 的近邻点击容差，不跨到相邻行或列。
pub(crate) fn layer_hit_rect(at: Pos2, size: f32, cell: f32, pitch: f32, radius: f32) -> Rect {
    let pad = |span: f32| ((span - size) * 0.5).clamp(0.0, radius);
    Rect::from_min_size(at, Vec2::splat(size)).expand2(Vec2::new(pad(pitch), pad(cell)))
}

/// 原版 `spr_frame4` / `draw_layericon` / `draw_macroicon` 的按钮边长。
const LAYER_ICON: f32 = 16.0;
/// 原版 `spr_volume` / `spr_stereo` 的字形尺寸。
const GLYPH_W: f32 = 12.0;
const GLYPH_H: f32 = 10.0;
/// 原版 `spr_layerbox`（256×34）里名称框那一格占的列：第 9..85 列，左右各一条 1px 竖线。
const LAYERBOX_BOX_LEFT: f32 = 9.0;
const LAYERBOX_BOX_RIGHT: f32 = 85.0;

fn theme_index(kind: ThemeKind) -> usize {
    match kind {
        ThemeKind::Aqua => 0,
        ThemeKind::Retro => 1,
        ThemeKind::Dark => 2,
        ThemeKind::Fluent => 3,
    }
}

/// 原版 `make_color_hsv(h, s, v)`，三个分量都是 0..=255。
fn hsv(h: u8, s: u8, v: u8) -> Color32 {
    let hf = h as f32 / 255.0 * 6.0;
    let sf = s as f32 / 255.0;
    let vf = v as f32 / 255.0;
    let i = hf.floor() as i32;
    let f = hf - hf.floor();
    let p = vf * (1.0 - sf);
    let q = vf * (1.0 - sf * f);
    let t = vf * (1.0 - sf * (1.0 - f));
    let (r, g, b) = match i % 6 {
        0 => (vf, t, p),
        1 => (q, vf, p),
        2 => (p, vf, t),
        3 => (p, q, vf),
        4 => (t, p, vf),
        _ => (vf, p, q),
    };
    Color32::from_rgb((r * 255.0) as u8, (g * 255.0) as u8, (b * 255.0) as u8)
}

/// 原版 `draw_sprite_ext(..., iconcolor, alpha)`：字形按主题染色（暗黑用白，其余用黑），
/// 再乘上精灵自身的透明度。
fn glyph_tint(th: &Theme, alpha: f32) -> Color32 {
    let base = if th.dark { Color32::from_gray(230) } else { Color32::BLACK };
    let (r, g, b, a) = base.to_tuple();
    Color32::from_rgba_unmultiplied(r, g, b, (a as f32 * alpha) as u8)
}

/// 乐器格子用哪一帧图标：原版 `draw_icon_insbox.gml:26` 的
/// `icons.INS_1 + min(i, first_custom_index)`，内置乐器按序号取，自定义乐器一律用通用图标。
fn instrument_frame(list_index: usize, first_custom: usize) -> usize {
    frame::INS_1 + list_index.min(first_custom)
}

/// 原版 `draw_icon_customins` 里按乐器名硬比的两个事件角标帧号：
/// 0 = Tempo Changer，1 = Sound Stopper；其余自定义乐器走两位数字。
/// 名字是用户自己填的，原版用 GML 的 `==`，区分大小写。
fn event_label_frame(name: &str) -> Option<usize> {
    if name == nbs_core::TEMPO_CHANGER_NAME {
        Some(0)
    } else if name == nbs_core::SOUND_STOPPER_NAME {
        Some(1)
    } else {
        None
    }
}

impl Bank {
    fn load(ctx: &Context, root: &Path) -> Option<Bank> {
        let strip = |dir: &str, w: u32, h: u32| Strip::load(ctx, &root.join(dir), w, h, false);
        let hires = |dir: &str, w: u32, h: u32| Strip::load(ctx, &root.join(dir), w, h, true);
        Some(Bank {
            icons: strip("icons_classic", 25, 25)?,
            icons_light: strip("icons_light", 25, 25)?,
            icons_dark: strip("icons_d", 25, 25)?,
            icons_accent: strip("icons_accent", 25, 25)?,
            layer: strip("layer_classic", 16, 16)?,
            layer_fluent: strip("layer_fluent", 16, 16)?,
            macro_ikon: strip("macro", 16, 16)?,
            frame1: strip("frame1", 25, 23)?,
            frame4: strip("frame4", 16, 16)?,
            songtab: strip("songtab", 4, 31)?,
            closetab: strip("closetab", 9, 9)?,
            newtab: strip("newtab", 15, 15)?,
            numbers: strip("numbers", 3, 5)?,
            minecraft: strip("minecraft", 20, 20)?,
            minecraft_fluent: strip("minecraft_fluent", 20, 20)?,
            yesno: strip("yesno", 32, 32)?,
            yesno_fluent: strip("yesno_f", 32, 32)?,
            volume: strip("volume", 12, 10)?,
            volume_fluent: strip("volume_fluent", 12, 10)?,
            stereo: strip("stereo", 12, 10)?,
            stereo_fluent: strip("stereo_fluent", 12, 10)?,
            tempobox: strip("tempobox", 74, 22)?,
            layerbox: strip("layerbox", 256, 34)?,
            iconbar: strip("iconbar", 2, 30)?,
            piano: strip("piano", 40, 121)?,
            block_color: strip("block_color", 32, 32)?,
            block_color_shape: strip("block_color_shape", 32, 32)?,
            block_shape: strip("block_shape", 32, 32)?,
            block: strip("block", 32, 32)?,
            block_sel: strip("block_sel", 32, 32)?,
            instrumenticons: strip("instrumenticons", 16, 16)?,
            numbers_mc: strip("numbers_mc", 5, 7)?,
            wall: strip("wall", 16, 1)?,
            tempo_label: strip("tempo_changer_label", 7, 7)?,
            tempo_label_mc: strip("tempo_changer_label_mc", 11, 11)?,
            interface: strip("interface1", 2, 2)?,
            marker: strip("marker", 16, 15)?,
            back: strip("back", 16, 16)?,
            button_arrow: strip("button_arrow", 17, 18)?,
            notechart: strip("notechart", 320, 320)?,
            notechart_pointer: strip("notechart_pointer", 20, 20)?,
            gclef: strip("gclef", 30, 82)?,
            fclef: strip("fclef", 40, 44)?,
            note_sharp: strip("note_sharp", 49, 150)?,
            note_flat: strip("note_flat", 49, 150)?,
            logo: strip("logo", 330, 330)?,
            donate: strip("donate", 150, 120)?,
            bigicons: strip("bigicons", 32, 32)?,
            bigicons_f: strip("bigicons_f", 32, 32)?,
            bigicons_d: strip("bigicons_d", 32, 32)?,
            frame2: strip("frame2", 224, 32)?,
            frame2_retro: strip("frame2_retro", 224, 32)?,
            frame2_dark: strip("frame2_dark", 224, 32)?,
            frame2_fluent: strip("frame2_fluent", 224, 32)?,
            frame2_fluent_d: strip("frame2_fluent_d", 224, 32)?,
            frame5: strip("frame5", 320, 16)?,
            frame5_retro: strip("frame5_retro", 320, 16)?,
            frame5_dark: strip("frame5_dark", 320, 16)?,
            frame5_fluent: strip("frame5_fluent", 320, 16)?,
            frame5_fluent_d: strip("frame5_fluent_d", 320, 16)?,
            hsv: strip("hsv", 187, 225)?,
            value: strip("value", 240, 8)?,
            radiobox: strip("radiobox", 12, 12)?,
            // hires 条不传播 None：缺素材时退普通条，只是放大后糊一点。
            frame4_hires: hires("frame4_hires", 64, 64),
            layer_fluent_hires: hires("layer_fluent_hires", 64, 64),
            macro_ikon_hires: hires("macroicons_hires", 64, 64),
            volume_fluent_hires: hires("volume_fluent_hires", 48, 40),
            stereo_fluent_hires: hires("stereo_fluent_hires", 48, 40),
            tempobox_hires: hires("tempobox_hires", 296, 88),
        })
    }

    /// 原版 `spr_frame1` / `spr_frame4` 每套主题 3 帧（常态 / 悬停 / 按下）。
    fn base(kind: ThemeKind) -> usize {
        3 * theme_index(kind)
    }

    /// frame4 按钮底图。Fluent+hires 时换 4 倍条 `spr_frame4_hires`——它只有 Fluent
    /// 的 6 帧，帧号去掉主题偏移 = `状态 + 3*暗色`（`draw_layericon.gml`）；缺素材
    /// 或非 hires 退回普通条（帧号 = 3*主题 + 状态）。
    pub(crate) fn frame4_blit(
        &self,
        p: &egui::Painter,
        at: Pos2,
        state: usize,
        size: Vec2,
        th: &Theme,
        hires: bool,
    ) {
        if hires && th.kind == ThemeKind::Fluent {
            if let Some(s) = &self.frame4_hires {
                s.blit(p, at, 3 * th.dark as usize + state, size, Color32::WHITE);
                return;
            }
        }
        self.frame4
            .blit(p, at, Self::base(th.kind) + state, size, Color32::WHITE);
    }

    pub(crate) fn songtab(
        &self,
        p: &egui::Painter,
        at: Pos2,
        frame: usize,
        size: Vec2,
        tint: Color32,
    ) {
        self.songtab.blit(p, at, frame, size, tint);
    }

    pub(crate) fn closetab(&self, p: &egui::Painter, at: Pos2, frame: usize, tint: Color32) {
        self.closetab.draw(p, at, frame, tint);
    }

    pub(crate) fn newtab(&self, p: &egui::Painter, at: Pos2, tint: Color32) {
        self.newtab.draw(p, at, 0, tint);
    }

    fn ptr(ui: &egui::Ui, rect: Rect, id: Id) -> (egui::Response, bool) {
        let resp = ui.interact(rect, id, Sense::click());
        let held = resp.hovered() && ui.input(|i| i.pointer.any_down());
        (resp, held)
    }

    /// 原版 `draw_icon(i, x, y, str, locked, pressed)`。
    pub fn icon(&self, ui: &mut egui::Ui, at: Pos2, index: usize, tooltip: &str, locked: bool, pressed: bool, th: &Theme) -> IconHit {
        let rect = Rect::from_min_size(at, Vec2::new(25.0, 25.0));
        let (resp, holding) = Self::ptr(ui, rect, Id::unique(("icon", index, tooltip)));
        let state = pointer_state(resp.hovered(), holding);
        let p = ui.painter();
        self.frame1.blit(p, at, Self::base(th.kind) + if pressed { 2 } else { state }, Vec2::new(25.0, 25.0), Color32::WHITE);
        let idx = index.saturating_sub(locked as usize);
        let fluent = th.kind == ThemeKind::Fluent;
        if fluent {
            // Fluent：悬停按下时字形原地缩小 20%，并叠一层强调色蒙版。
            let scale = if state == 2 { 0.8 } else { 1.0 };
            let off = Vec2::splat(2.5 * (1.0 - scale));
            let size = Vec2::splat(25.0 * scale);
            self.icons_light.blit(p, at + off, idx, size, Color32::WHITE);
            self.icons_accent.blit(p, at + off, idx, size, th.accent);
        } else {
            let push = if state == 2 || pressed { Vec2::splat(1.0) } else { Vec2::ZERO };
            self.icons.draw(p, at + push, idx, Color32::WHITE);
        }
        if pressed && fluent {
            // 原版按下时用 spr_tabsel 画一条强调色下划线。
            p.rect_filled(Rect::from_min_size(at + Vec2::new(5.0, 21.0), Vec2::new(16.0, 3.0)), 1.5, th.accent);
        }
        let resp = resp.on_hover_text(tooltip);
        IconHit { clicked: resp.clicked(), held: state == 2 }
    }

    /// 原版 `draw_window_preferences.gml:52-68`：Fluent 首选项左上角的返回按钮。
    /// 命中区 40×40，只有鼠标在上面才画圆角底（GameMaker `draw_roundrect` 的默认圆角半径
    /// 10，全工程没调过 `draw_set_roundrect_size`），字形是 `spr_back`
    /// （帧号 `fdark + 2 * 按住`），抬手即关窗。
    pub fn back_button(&self, ui: &mut egui::Ui, at: Pos2, th: &Theme) -> bool {
        let rect = Rect::from_min_size(at, Vec2::new(40.0, 40.0));
        let (resp, holding) = Self::ptr(ui, rect, Id::unique("prefs_back"));
        let p = ui.painter();
        if resp.hovered() {
            let v = match (th.fdark, holding) {
                (false, false) => 234, // $15395562
                (false, true) => 238,  // $15658734
                (true, false) => 69,   // $4539717
                (true, true) => 88,    // $5789784
            };
            p.rect_filled(
                Rect::from_min_size(at + Vec2::new(1.0, 1.0), Vec2::new(40.0, 36.0)),
                10.0,
                Color32::from_gray(v),
            );
        }
        self.back.draw(
            &p,
            at + Vec2::new(14.0, 12.0),
            usize::from(th.fdark) + 2 * usize::from(holding),
            Color32::WHITE,
        );
        resp.on_hover_text("返回").clicked()
    }

    /// 原版 `draw_abutton(x, y)`：下拉框右边的箭头，17×18，
    /// 帧号 `常态 / 悬停 / 按住 + 3 * 主题 (+ 3 * fdark)`。
    /// Id 带坐标：首选项一页上有主题和帧率两个下拉框，共用一个 Id 会互相抢悬停态。
    pub fn arrow_button(&self, ui: &mut egui::Ui, at: Pos2, th: &Theme) -> bool {
        let rect = Rect::from_min_size(at, Vec2::new(17.0, 18.0));
        let (resp, holding) = Self::ptr(ui, rect, Id::unique(("prefs_arrow", at.x as i32, at.y as i32)));
        let m = pointer_state(resp.hovered(), holding);
        let frame = m + 3 * theme_index(th.kind) + 3 * usize::from(th.fdark && th.kind == ThemeKind::Fluent);
        self.button_arrow.draw(&ui.painter(), at, frame, Color32::WHITE);
        resp.clicked()
    }

    /// 原版 `draw_icon_insbox()`：音色框里的按钮。自定义音色在原版里是
    /// 「内置图标（截到第 16 个）+ 角标 + 两位序号」，两个事件乐器换成专属角标。
    #[allow(clippy::too_many_arguments)]
    pub fn instrument_icon(
        &self,
        ui: &mut egui::Ui,
        at: Pos2,
        list_index: usize,
        first_custom: u8,
        name: &str,
        tooltip: &str,
        pressed: bool,
        th: &Theme,
    ) -> bool {
        let rect = Rect::from_min_size(at, Vec2::new(25.0, 25.0));
        let (resp, holding) = Self::ptr(ui, rect, Id::unique(("insicon", list_index, tooltip)));
        let state = pointer_state(resp.hovered(), holding);
        let p = ui.painter();
        self.frame1.blit(p, at, Self::base(th.kind) + if pressed { 2 } else { state }, Vec2::new(25.0, 25.0), Color32::WHITE);
        // 原版 `sprite = icons.INS_1 + min(i, first_custom_index)`：没有专属图标的乐器
        // 一律退回通用音色图标。本仓库的贴图表只画到 16 个内置乐器，铜块一族（16..19）
        // 没有帧，所以同样退回通用图标，而不是拿 UNDO/COPY 那类无关的 UI 帧凑数。
        let sprite = instrument_frame(list_index, first_custom as usize);
        let fluent = th.kind == ThemeKind::Fluent;
        if fluent {
            let scale = if state == 2 { 0.8 } else { 1.0 };
            let off = Vec2::splat(2.5 * (1.0 - scale));
            let size = Vec2::splat(25.0 * scale);
            self.icons_light.blit(p, at + off, sprite, size, Color32::WHITE);
            self.icons_accent.blit(p, at + off, sprite, size, th.accent);
        } else {
            let push = if state == 2 || pressed { Vec2::splat(1.0) } else { Vec2::ZERO };
            self.icons.draw(p, at + push, sprite, Color32::WHITE);
            if list_index >= first_custom as usize {
                self.custom_badge(p, at + push, list_index - first_custom as usize, name);
            }
        }
        if pressed && fluent {
            p.rect_filled(Rect::from_min_size(at + Vec2::new(5.0, 21.0), Vec2::new(16.0, 3.0)), 1.5, th.accent);
        }
        resp.on_hover_text(tooltip).clicked()
    }

    /// 动作类图标（展开 / 收起音色框），用 `icons` 里的高帧号。
    pub fn action_icon(&self, ui: &mut egui::Ui, at: Pos2, index: usize, tooltip: &str, pressed: bool, th: &Theme) -> bool {
        let rect = Rect::from_min_size(at, Vec2::new(25.0, 25.0));
        let (resp, holding) = Self::ptr(ui, rect, Id::unique(("actionicon", index, tooltip)));
        let state = pointer_state(resp.hovered(), holding);
        let p = ui.painter();
        self.frame1.blit(p, at, Self::base(th.kind) + if pressed { 2 } else { state }, Vec2::new(25.0, 25.0), Color32::WHITE);
        let fluent = th.kind == ThemeKind::Fluent;
        if fluent {
            self.icons_light.blit(p, at, index, Vec2::splat(25.0), Color32::WHITE);
            self.icons_accent.blit(p, at, index, Vec2::splat(25.0), th.accent);
        } else {
            let push = if state == 2 || pressed { Vec2::splat(1.0) } else { Vec2::ZERO };
            self.icons.draw(p, at + push, index, Color32::WHITE);
        }
        if pressed && fluent {
            p.rect_filled(Rect::from_min_size(at + Vec2::new(5.0, 21.0), Vec2::new(16.0, 3.0)), 1.5, th.accent);
        }
        resp.on_hover_text(tooltip).clicked()
    }

    /// 自定义音色角标：`spr_icons[CUSTOM_INS_OVERLAY]` 染色，再叠两位数字；
    /// 两个事件乐器换成 `spr_tempo_changer_label` 的专属角标。
    fn custom_badge(&self, p: &egui::Painter, at: Pos2, ins: usize, name: &str) {
        let c1 = hsv(((ins * 16) % 256) as u8, 192, 255);
        let c2 = hsv(((ins * 16) % 256) as u8, 255, 128);
        self.icons.draw(p, at, frame::CUSTOM_INS_OVERLAY, c1);
        if let Some(f) = event_label_frame(name) {
            let size = Vec2::new(self.tempo_label.fw, self.tempo_label.fh);
            self.tempo_label.blit(p, at + Vec2::new(12.0, 12.0), f, size, c2);
            self.tempo_label.blit(p, at + Vec2::new(11.0, 11.0), f, size, Color32::WHITE);
            return;
        }
        let digits = (ins + 1) % 100;
        for (d, dx) in [(digits / 10, 11.0), (digits % 10, 15.0)] {
            self.numbers.draw(p, at + Vec2::new(dx + 1.0, 2.0), d, c2);
            self.numbers.draw(p, at + Vec2::new(dx, 1.0), d, Color32::WHITE);
        }
    }

    /// 原版 `draw_layericon()`：图层行里的 16×16 按钮（尺寸乘 `scale`）。`hires`
    /// 且 Fluent 时换 4 倍贴图。`row` 用来给每行的同一个按钮生成不同的 widget id。
    /// 返回值对应原版的 `mouse_entered || (a && mouse_check_button_pressed)`：
    /// 按下那一刻、或按住左键从别的行划进来都算一次触发（原版靠这个跨行批量操作）。
    #[allow(clippy::too_many_arguments)]
    pub fn layer_button(
        &self,
        ui: &mut egui::Ui,
        at: Pos2,
        index: usize,
        row: u32,
        tooltip: &str,
        pressed: bool,
        th: &Theme,
        scale: f32,
        cell: f32,
        hires: bool,
    ) -> bool {
        let size = Vec2::splat(LAYER_ICON * scale);
        let stroke = row != u32::MAX && index <= layer::SELECT;
        let rect = if stroke {
            layer_hit_rect(at, size.x, cell, crate::layers_panel::BTN_PITCH, ui.style().interaction.interact_radius)
        } else {
            Rect::from_min_size(at, size)
        };
        let id = Id::unique(("layericon", index, row));
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        let hovered = resp.hovered() && (!stroke || ui.rect_contains_pointer(rect));
        let down = ui.input(|i| i.pointer.button_down(egui::PointerButton::Primary));
        let press_now = ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary));
        // 划进来：上一帧划过的是别的按钮，这一帧在本按钮上且按着左键。
        let prev = ui.ctx().data(|d| d.get_temp::<Id>(Id::unique("layericon_prev_hover")));
        let entered = hovered && down && prev != Some(id);
        if hovered {
            ui.ctx()
                .data_mut(|d| d.insert_temp(Id::unique("layericon_prev_hover"), id));
        }
        // 批量按钮的按下外观只由实际图层状态决定，拖过相邻列也不会显示假按下。
        let state = pointer_state(hovered, !stroke && hovered && down);
        let p = ui.painter();
        self.frame4_blit(p, at, if pressed { 2 } else { state }, size, th, hires);
        let push = if state == 2 || pressed { Vec2::splat(scale) } else { Vec2::ZERO };
        let at = at + push;
        if th.kind == ThemeKind::Fluent {
            let strip = if hires {
                self.layer_fluent_hires
                    .as_ref()
                    .unwrap_or(&self.layer_fluent)
            } else {
                &self.layer_fluent
            };
            strip.blit(p, at, index + 9, size, Color32::WHITE);
            strip.blit(p, at, index + 18, size, th.accent);
        } else {
            // 原版：非 Fluent 用 c_black，暗黑主题用 c_white，透明度 0.7。
            self.layer.blit(p, at, index, size, glyph_tint(th, 0.7));
        }
        resp.on_hover_text(tooltip);
        entered || (hovered && press_now)
    }

    /// 原版 `draw_macroicon()`：宏条里的 16×16 按钮（间距 25，尺寸乘 `scale`）。
    /// `hires` 且 Fluent 时换 4 倍贴图。
    pub fn macro_button(
        &self,
        ui: &mut egui::Ui,
        at: Pos2,
        index: usize,
        tooltip: &str,
        th: &Theme,
        scale: f32,
        hires: bool,
    ) -> bool {
        let size = Vec2::splat(LAYER_ICON * scale);
        let rect = Rect::from_min_size(at, size);
        let (resp, holding) = Self::ptr(ui, rect, Id::unique(("macroicon", index, tooltip)));
        let state = pointer_state(resp.hovered(), holding);
        let p = ui.painter();
        self.frame4_blit(p, at, state, size, th, hires);
        let push = if state == 2 { Vec2::splat(scale) } else { Vec2::ZERO };
        let strip = if hires {
            self.macro_ikon_hires.as_ref().unwrap_or(&self.macro_ikon)
        } else {
            &self.macro_ikon
        };
        strip.blit(p, at + push, index, size, glyph_tint(th, 0.7));
        resp.on_hover_text(tooltip).clicked()
    }

    /// 原版 `spr_volume[a / 30]`（12×10），悬停时字形上移 5px；尺寸乘 `scale`。
    /// `hires` 且 Fluent 时换 4 倍贴图（帧号同普通条）。
    pub fn volume_glyph(
        &self,
        p: &egui::Painter,
        at: Pos2,
        value: u8,
        hovered: bool,
        th: &Theme,
        scale: f32,
        hires: bool,
    ) {
        let at = at - Vec2::new(0.0, if hovered { 5.0 * scale } else { 0.0 });
        let size = Vec2::new(GLYPH_W * scale, GLYPH_H * scale);
        if th.kind == ThemeKind::Fluent {
            let strip = if hires {
                self.volume_fluent_hires
                    .as_ref()
                    .unwrap_or(&self.volume_fluent)
            } else {
                &self.volume_fluent
            };
            // 原版 Fluent 用 `!fdark` 那一帧当底，再叠一格强调色进度。
            strip.blit(p, at, if th.dark { 0 } else { 1 }, size, Color32::WHITE);
            strip.blit(p, at, (value / 30) as usize + 2, size, th.accent);
        } else {
            self.volume.blit(p, at, (value / 30) as usize, size, glyph_tint(th, 0.7));
        }
    }

    /// 原版 `spr_stereo[a / 50]`（12×10），悬停时字形上移 5px；尺寸乘 `scale`。
    /// `hires` 且 Fluent 时换 4 倍贴图（帧号同普通条）。
    pub fn stereo_glyph(
        &self,
        p: &egui::Painter,
        at: Pos2,
        value: u8,
        hovered: bool,
        th: &Theme,
        scale: f32,
        hires: bool,
    ) {
        let at = at - Vec2::new(0.0, if hovered { 5.0 * scale } else { 0.0 });
        let size = Vec2::new(GLYPH_W * scale, GLYPH_H * scale);
        if th.kind == ThemeKind::Fluent {
            let strip = if hires {
                self.stereo_fluent_hires
                    .as_ref()
                    .unwrap_or(&self.stereo_fluent)
            } else {
                &self.stereo_fluent
            };
            strip.blit(p, at, if th.dark { 0 } else { 1 }, size, Color32::WHITE);
            strip.blit(p, at, (value / 50) as usize + 2, size, th.accent);
        } else {
            self.stereo.blit(p, at, (value / 50) as usize, size, glyph_tint(th, 0.7));
        }
    }

    /// 原版 `spr_tempobox`：0/1 = 经典 t/s / BPM，2/3 = Fluent t/s / BPM，4/5 = Fluent 暗黑。
    /// 原生 74×22，尺寸乘 `scale`（缩放后跟图层栏其他内容一起放大）；`hires` 且
    /// Fluent 时换 4 倍的 `spr_tempobox_hires`，帧号与普通条一致。
    pub fn tempo_box(
        &self,
        p: &egui::Painter,
        at: Pos2,
        bpm: bool,
        th: &Theme,
        scale: f32,
        hires: bool,
    ) {
        let base = match th.kind {
            ThemeKind::Fluent => 2 + if th.dark { 2 } else { 0 },
            _ => 0,
        };
        let size = Vec2::new(self.tempobox.fw * scale, self.tempobox.fh * scale);
        if hires && th.kind == ThemeKind::Fluent {
            if let Some(s) = &self.tempobox_hires {
                s.blit(p, at, base + bpm as usize, size, Color32::WHITE);
                return;
            }
        }
        self.tempobox
            .blit(p, at, base + bpm as usize, size, Color32::WHITE);
    }

    /// 原版 `spr_layerbox` 的行底：0 经典浅色、1 经典暗黑、2/3 Fluent 浅/深。
    /// 原始图 256×34，比行高多出的 2px 是原版自带的下边压痕。
    ///
    /// 侧栏宽度可以拖（#108），所以按列分三段画：源图第 0..9 列是左边框、第 9..85 列是
    /// 名称框那一格、第 85..256 列是右边空白加右边框。整张一起拉会把名称框一起拉长，
    /// 分段拉才是「名称框变宽、右边空白跟着变宽」。`w = 256`、`box_right = 85` 就是原版。
    pub fn layer_row(
        &self,
        p: &egui::Painter,
        at: Pos2,
        w: f32,
        box_right: f32,
        h: f32,
        th: &Theme,
    ) {
        let index = match th.kind {
            ThemeKind::Dark => 1,
            ThemeKind::Fluent => 2 + th.dark as usize,
            _ => 0,
        };
        let box_right = box_right.clamp(LAYERBOX_BOX_LEFT, LAYERBOX_BOX_RIGHT.min(w));
        let tint = Color32::WHITE;
        self.layerbox.blit_cols(
            p,
            Rect::from_min_size(at, Vec2::new(9.0, h)),
            index,
            (0.0, LAYERBOX_BOX_LEFT),
            tint,
        );
        self.layerbox.blit_cols(
            p,
            Rect::from_min_size(
                pos2(at.x + LAYERBOX_BOX_LEFT, at.y),
                Vec2::new(box_right - LAYERBOX_BOX_LEFT, h),
            ),
            index,
            (LAYERBOX_BOX_LEFT, LAYERBOX_BOX_RIGHT),
            tint,
        );
        self.layerbox.blit_cols(
            p,
            Rect::from_min_size(pos2(at.x + box_right, at.y), Vec2::new(w - box_right, h)),
            index,
            (LAYERBOX_BOX_RIGHT, 256.0),
            tint,
        );
    }

    /// 原版 `spr_iconbar`：工具栏底的左右端帽 + 横向拉伸的中间条
    /// （`draw_sprite(0, 0, 20)` / `draw_sprite_ext(1, 2, 20, rw - 4, 1)` / `draw_sprite(2, rw - 2, 20)`）。
    /// Fluent 主题原版不画这条，调用方自己判断。
    pub fn icon_strip_bg(&self, p: &egui::Painter, rect: Rect) {
        let h = rect.height();
        self.iconbar.blit(p, rect.min, 0, Vec2::new(2.0, h), Color32::WHITE);
        self.iconbar.blit(
            p,
            pos2(rect.min.x + 2.0, rect.min.y),
            1,
            Vec2::new((rect.width() - 4.0).max(0.0), h),
            Color32::WHITE,
        );
        self.iconbar.blit(
            p,
            pos2(rect.max.x - 2.0, rect.min.y),
            2,
            Vec2::new(2.0, h),
            Color32::WHITE,
        );
    }

    /// 原版右上角的兼容性图标：0 = 通过，1 = 仅数据包，2 = 不通过。
    pub fn compat_icon(&self, p: &egui::Painter, at: Pos2, state: usize, th: &Theme) {
        if th.kind == ThemeKind::Fluent {
            // 原版：底图 `fdark * 3 + 状态`，再叠一层 `6 + 状态` 的白色蒙版染上强调色。
            self.minecraft_fluent.draw(p, at, state + 3 * th.fdark as usize, Color32::WHITE);
            self.minecraft_fluent.draw(p, at, state + 6, th.accent);
        } else {
            self.minecraft.draw(p, at, state, Color32::WHITE);
        }
    }

    /// 原版 `draw_sprite(spr_yesno, 状态, cx, cy)`：兼容性窗口每一条检查前面的图标。
    /// 0 = 红叉（不通过）、1 = 绿勾（通过）、2 = 橙勾（能用但不理想）。
    /// 这两套精灵的原点在中心（`xorigin/yorigin = 16`），所以传的是图标中心而不是左上角，
    /// 和 `compat_icon`（原点在左上角）不一样。
    pub fn yesno(&self, p: &egui::Painter, center: Pos2, state: usize, th: &Theme) {
        let at = center - Vec2::splat(16.0);
        if th.kind == ThemeKind::Fluent {
            self.yesno_fluent.draw(p, at, state + 3 * th.fdark as usize, Color32::WHITE);
            self.yesno_fluent.draw(p, at, state + 6, th.accent);
        } else {
            self.yesno.draw(p, at, state, Color32::WHITE);
        }
    }

    /// 原版 `draw_separator(xx, yy + 3)`：1px 竖线，高 18，灰色。
    /// （原版只在 Fluent 深色模式下换成白线，我们没有那个开关。）
    pub fn separator(p: &egui::Painter, at: Pos2, _th: &Theme) {
        p.rect_filled(Rect::from_min_size(at, Vec2::new(1.0, 18.0)), 0.0, Color32::from_gray(128));
    }

    /// 只画字形、不画按钮框：原版拖条手柄就是 `draw_sprite(spr_icons, 9, …)`。
    pub fn icon_glyph(&self, p: &egui::Painter, at: Pos2, index: usize) {
        self.icons.draw(p, at, index, Color32::WHITE);
    }

    /// 原版 `menu_draw` 菜单行的图标槽：`draw_sprite(spr_icons, 帧, dx + 2, 行顶 - 1)`，
    /// 25×25 的帧画在 36 像素的左边距里。非 Fluent 只有经典精灵（勾本身是黑字，
    /// Dark 主题换 48 帧的白字，箭头是白字蒙版所以要染色）。Fluent 按原版的
    /// `light_icons = 选中 || fdark` 取字形集合：浅色用 `spr_icons_f`（深字），
    /// 深色或选中用 `spr_icons_d`（浅字），再叠一层 `spr_icons_col` 的强调色。
    /// `tint` 就是原版 `draw_sprite_ext` 的那个乘色，`accent` 传 `None` 就不叠强调层。
    pub fn menu_icon(
        &self,
        p: &egui::Painter,
        at: Pos2,
        index: usize,
        tint: Color32,
        accent: Option<Color32>,
        th: &Theme,
    ) {
        if th.kind == ThemeKind::Fluent {
            let strip = if th.fdark { &self.icons_dark } else { &self.icons_light };
            strip.draw(p, at, index, tint);
        } else {
            self.icons.draw(p, at, index, tint);
        }
        if let Some(c) = accent {
            self.icons_accent.draw(p, at, index, c);
        }
    }

    /// 原版 `draw_piano_key` 的 `draw_sprite_ext(spr_piano, n, xx, yy, 1, 1, 0, col, a)`。
    /// `index` 是已经加上 `sprite_offset + dark` 的绝对帧号；淡出蒙版传
    /// `window_background` 和 `0.8 - alpha / 3`。`u` 是琴键面板独立缩放（端口自加）。
    pub fn piano_key(&self, p: &egui::Painter, at: Pos2, index: usize, u: f32, tint: Color32) {
        self.piano.blit(
            p,
            at,
            index,
            Vec2::new(self.piano.fw * u, self.piano.fh * u),
            tint,
        );
    }


    /// 原版 `draw_block` 的方块精灵：`draw_sprite_ext(sprite, frame, xx, yy, 1, 1, 0, -1, alpha)`。
    /// 颜色不染色（-1），只按 `alpha` 乘透明度；帧号就是乐器在列表里的下标。
    fn block_strip(&self, set: BlockSet) -> &Strip {
        match set {
            BlockSet::Color => &self.block_color,
            BlockSet::ColorShape => &self.block_color_shape,
            BlockSet::Shape => &self.block_shape,
            BlockSet::Plain => &self.block,
        }
    }

    pub(crate) fn block_texture(&self, set: BlockSet) -> egui::TextureId {
        self.block_strip(set).tex.id()
    }

    pub(crate) fn block_slices(&self, set: BlockSet, size: Vec2) -> BlockSlices {
        let strip = self.block_strip(set);
        let parts = if size.x < size.y { 3 } else { 1 };
        let edge = (size.y * 3.0 / 32.0).min(size.x * 0.25);
        let xs = [0.0, edge, size.x - edge, size.x];
        let us = [0.0, 3.0 / 32.0, 29.0 / 32.0, 1.0];
        let slices = (0..strip.count).map(|frame| {
            let u = |i: usize| (frame as f32 + us[i]) / strip.count as f32;
            if parts == 1 {
                let dst = Rect::from_min_size(Pos2::ZERO, size);
                let uv = Rect::from_min_max(pos2(u(0), 0.0), pos2(u(3), 1.0));
                return [(dst, uv); 3];
            }
            std::array::from_fn(|i| (
                Rect::from_min_max(pos2(xs[i], 0.0), pos2(xs[i + 1], size.y)),
                Rect::from_min_max(pos2(u(i), 0.0), pos2(u(i + 1), 1.0)),
            ))
        }).collect();
        BlockSlices { slices, texture: strip.tex.id(), parts }
    }

    pub fn block(&self, p: &egui::Painter, at: Pos2, set: BlockSet, frame: usize, size: Vec2, alpha: f32) {
        let strip = self.block_strip(set);
        strip.blit(p, at, frame, size, alpha_tint(alpha));
    }

    /// 原版 `draw_sprite_ext(spr_block_sel, 0, xx, yy, …, salpha)`：选中叠层。
    pub fn block_sel(&self, p: &egui::Painter, at: Pos2, size: Vec2, alpha: f32) {
        self.block_sel.blit(p, at, 0, size, alpha_tint(alpha));
    }

    /// 原版 `draw_sprite_ext(spr_instrumenticons, index, xx + 16, yy + 16, 1, 1, 0, -1, alpha)`。
    pub fn instrument_glyph(&self, p: &egui::Painter, at: Pos2, index: usize, size: Vec2, alpha: f32) {
        self.instrumenticons.blit(p, at, index, size, alpha_tint(alpha));
    }

    pub(crate) fn compressed_custom_glyph(
        &self, p: &egui::Painter, at: Pos2, index: usize, name: &str, side: f32, alpha: f32,
    ) {
        let first = nbs_core::model::FIRST_CUSTOM_INDEX as usize;
        self.draw_custom_glyph(p, at, index - first, first, name, Vec2::splat(side), alpha, side / 16.0);
    }

    /// 原版 `draw_icon_customins(..., large = true)` 里自定义乐器的方块图标：
    /// 通用帧（`spr_instrumenticons` 的第 `first_custom` 帧）染色，再叠角标 ——
    /// 普通乐器是两位 Minecraft 体数字（先暗后亮，各偏 1px），
    /// 两个事件乐器换成 `spr_tempo_changer_label_mc` 的专属角标。
    pub fn custom_block_glyph(
        &self,
        p: &egui::Painter,
        at: Pos2,
        ins: usize,
        first_custom: usize,
        name: &str,
        size: Vec2,
        alpha: f32,
    ) {
        self.draw_custom_glyph(p, at, ins, first_custom, name, size, alpha, 1.0);
    }

    fn draw_custom_glyph(
        &self,
        p: &egui::Painter,
        at: Pos2,
        ins: usize,
        first_custom: usize,
        name: &str,
        size: Vec2,
        alpha: f32,
        scale: f32,
    ) {
        let display = (ins + 1) % 100;
        let c1 = hsv(((ins * 16) % 256) as u8, 192, 255);
        let c2 = hsv(((ins * 16) % 256) as u8, 255, 128);
        self.instrumenticons.blit(p, at, first_custom, size, multiply(c1, alpha));
        // 原版对这两个事件乐器不画两位数字，改画一套专属角标（帧 0 = 速度调节器、1 = 消音器），
        // 同样是「先染 color2 偏 1px、再不染」的两层阴影写法。
        if let Some(event) = event_label_frame(name) {
            let esize = Vec2::new(self.tempo_label_mc.fw, self.tempo_label_mc.fh) * scale;
            self.tempo_label_mc.blit(p, at + Vec2::new(3.0, 3.0) * scale, event, esize, multiply(c2, alpha));
            self.tempo_label_mc.blit(p, at + Vec2::new(2.0, 2.0) * scale, event, esize, alpha_tint(alpha));
            return;
        }
        let dsize = Vec2::new(self.numbers_mc.fw, self.numbers_mc.fh) * scale;
        for (d, dx) in [(display / 10, 3.0), (display % 10, 9.0)] {
            self.numbers_mc.blit(p, at + Vec2::new(dx, 5.0) * scale, d, dsize, multiply(c2, alpha));
            self.numbers_mc.blit(p, at + Vec2::new(dx - 1.0, 4.0) * scale, d, dsize, alpha_tint(alpha));
        }
    }

    /// 原版 `draw_sound_stopper_guide`：把 `spr_wall` 那一行渐变纵向拉成一条带子。
    /// 精灵原点 x = 1，所以贴图横坐标是 `_x - 1 - 1`（偏移乘 `scale`）；原版手工裁
    /// source 矩形来避开编辑器左边界，我们交给 egui 的图层裁剪，画出来的像素一样。
    pub fn stopper_wall(
        &self,
        p: &egui::Painter,
        cell_left: f32,
        top: f32,
        height: f32,
        dark: bool,
        scale: f32,
    ) {
        let at = pos2(cell_left - 2.0 * scale, top);
        let size = Vec2::new(self.wall.fw * scale, height);
        self.wall.blit(p, at, dark as usize, size, Color32::WHITE);
    }

    /// 原版 `draw_area(x1, y1, x2, y2)` 的非 hires 分支：`spr_interface1` 的
    /// 0/2/4/6 帧是四个角，1/3/5/7 是左/下/右/上边，每个主题占 8 帧（Fluent 深色再 +8）。
    /// 角/边的 2px 随 `scale` 走（BPM 盒在缩放画面里整个等比放大）。
    pub fn area(&self, p: &egui::Painter, r: Rect, th: &Theme, scale: f32) {
        let f = 8 * theme_index(th.kind)
            + 8 * (th.kind == ThemeKind::Fluent && th.fdark) as usize;
        let corner = Vec2::splat(2.0 * scale);
        let c2 = 2.0 * scale;
        self.interface.blit(p, pos2(r.min.x, r.min.y), f, corner, Color32::WHITE);
        self.interface
            .blit(p, pos2(r.min.x, r.max.y - c2), f + 2, corner, Color32::WHITE);
        self.interface
            .blit(p, pos2(r.max.x - c2, r.max.y - c2), f + 4, corner, Color32::WHITE);
        self.interface
            .blit(p, pos2(r.max.x - c2, r.min.y), f + 6, corner, Color32::WHITE);
        let mid_v = Vec2::new(c2, ((r.height() - 4.0 * scale).max(0.0)) / 2.0);
        self.interface
            .blit(p, pos2(r.min.x, r.min.y + c2), f + 1, mid_v, Color32::WHITE);
        self.interface
            .blit(p, pos2(r.max.x - c2, r.min.y + c2), f + 5, mid_v, Color32::WHITE);
        let mid_h = Vec2::new(((r.width() - 4.0 * scale).max(0.0)) / 2.0, c2);
        self.interface
            .blit(p, pos2(r.min.x + c2, r.max.y - c2), f + 3, mid_h, Color32::WHITE);
        self.interface
            .blit(p, pos2(r.min.x + c2, r.min.y), f + 7, mid_h, Color32::WHITE);
    }

    /// 原版 `draw_sprite_ext(spr_marker, 0/1, x, y, 1, (totalrows + 1) * 32 / 15, …)`：
    /// 播放头是「箭头 + 一条纵向拉伸的细身」，`index` 是原帧号（0/1 浅色、6/7 深色、
    /// 8/9 Fluent；区间两端用 2..5）。
    /// `at` 就是原版传给 `draw_sprite` 的那个坐标：`spr_marker.yy` 的 `"origin": 1`
    /// 是顶边中点（`xorig = 8`），贴图左上角要往左让这 8px，否则箭头和竖线整体
    /// 右移半格（16px 帧里的线在第 7-8 像素）。
    pub fn marker(&self, p: &egui::Painter, at: Pos2, index: usize, size: Vec2, tint: Color32) {
        // 原点偏移 8px 是精灵空间里的量，跟着 size 等比走（size.x ÷ 原生帧宽 16）。
        let s = size.x / 16.0;
        self.marker
            .blit(p, at - Vec2::new(8.0 * s, 0.0), index, size, tint);
    }

    /// 原版 `draw_sprite(spr_notechart, 0 + 3*theme, xx, yy-320+1)`：
    /// 五线谱面板，原点 (0,0)，`at` 就是面板左上角；导出只留了 4 个面板帧，
    /// 帧号 = 主题序号。
    pub fn notechart_panel(&self, p: &egui::Painter, at: Pos2, kind: ThemeKind, u: f32) {
        self.notechart
            .draw_scaled(p, at, theme_index(kind), u, Color32::WHITE);
    }

    /// 原版 `draw_sprite(spr_notechart, 1 + (x1 > rw-250) + 3*theme, x1 - 16*(右缘), yy)`：
    /// 指针帧裁成 20x20（内容贴左上角，画法不变），帧 = 2 * 主题序号 + 右缘。
    pub fn notechart_pointer(&self, p: &egui::Painter, at: Pos2, kind: ThemeKind, right: bool, u: f32) {
        self.notechart_pointer.draw_scaled(
            p,
            at,
            2 * theme_index(kind) + right as usize,
            u,
            Color32::WHITE,
        );
    }

    /// 原版 `draw_sprite(spr_Gclef, 0, xx+58, yy-250+48)`：原点 (18,50)。
    pub fn gclef(&self, p: &egui::Painter, anchor: Pos2, u: f32) {
        self.gclef.draw_scaled(
            p,
            pos2(anchor.x - 18.0 * u, anchor.y - 50.0 * u),
            0,
            u,
            Color32::WHITE,
        );
    }

    /// 原版 `draw_sprite(spr_Fclef, 0, xx+48, yy-250+112)`：原点 (8,13)。
    pub fn fclef(&self, p: &egui::Painter, anchor: Pos2, u: f32) {
        self.fclef.draw_scaled(
            p,
            pos2(anchor.x - 8.0 * u, anchor.y - 13.0 * u),
            0,
            u,
            Color32::WHITE,
        );
    }

    /// 原版 `draw_sprite(spr_note_sharp/flat, accidental + 2*(key>22), xx+152, yy-250-8*(key-33))`：
    /// 原点 (30,74)。`flat_sprite` 按 keynames_flat 选 spr_note_flat / spr_note_sharp；
    /// `accidental`（悬停黑键时为真）选变化音贴图帧；`upper` = `key > 22` 选上段音区帧。
    pub fn note_accidental(
        &self,
        p: &egui::Painter,
        anchor: Pos2,
        flat_sprite: bool,
        accidental: bool,
        upper: bool,
        u: f32,
    ) {
        let index = if accidental { 1 } else { 0 } + if upper { 2 } else { 0 };
        let strip = if flat_sprite { &self.note_flat } else { &self.note_sharp };
        strip.draw_scaled(
            p,
            pos2(anchor.x - 30.0 * u, anchor.y - 74.0 * u),
            index,
            u,
            Color32::WHITE,
        );
    }


    /// 欢迎窗动作按钮底图 spr_frame2 按主题方言取哪条：原版帧号
    /// `m + 3*theme + 3*(fdark && theme=3)`，拆条后每条 3 帧，m 直接当帧号。
    fn frame2_strip(&self, th: &Theme) -> &Strip {
        if th.kind == ThemeKind::Fluent {
            return if th.fdark { &self.frame2_fluent_d } else { &self.frame2_fluent };
        }
        match th.kind {
            ThemeKind::Aqua => &self.frame2,
            ThemeKind::Retro => &self.frame2_retro,
            ThemeKind::Dark => &self.frame2_dark,
            ThemeKind::Fluent => unreachable!(),
        }
    }

    /// 最近歌曲行底图 spr_frame5，同 frame2 的方言规则。
    fn frame5_strip(&self, th: &Theme) -> &Strip {
        if th.kind == ThemeKind::Fluent {
            return if th.fdark { &self.frame5_fluent_d } else { &self.frame5_fluent };
        }
        match th.kind {
            ThemeKind::Aqua => &self.frame5,
            ThemeKind::Retro => &self.frame5_retro,
            ThemeKind::Dark => &self.frame5_dark,
            ThemeKind::Fluent => unreachable!(),
        }
    }

    /// 原版 `draw_sprite_ext(spr_logo, icon_index, x1+N, y1+50, 0.5, 0.5, …)`：
    /// 原点 (28,32) 缩半后对齐锚点，欢迎窗给 (x1+64, y1+50)、关于窗给 (x1+80, y1+50)。
    /// `icon_index = window_icon + (window_icon && fdark)`（两处同一个算式）。
    pub fn window_logo(&self, p: &egui::Painter, anchor: Pos2, custom_icon: bool, fdark: bool) {
        let frame = usize::from(custom_icon) + usize::from(custom_icon && fdark);
        let size = Vec2::new(self.logo.fw * 0.5, self.logo.fh * 0.5);
        self.logo
            .blit(p, pos2(anchor.x - 14.0, anchor.y - 16.0), frame, size, Color32::WHITE);
    }

    /// 原版 draw_window_greeting.gml:16-17：先画 X 覆盖层（帧 = 悬停 ? 1 : 0），再画
    /// 文字层（中文帧 3 / 英文帧 2）盖在上面；两层都画在横幅左上角，X 位于帧内 (120,3)。
    pub fn donate_banner(&self, p: &egui::Painter, at: Pos2, hover_x: bool, lang_cn: bool) {
        self.donate.draw(p, at, hover_x as usize, Color32::WHITE);
        self.donate.draw(p, at, if lang_cn { 3 } else { 2 }, Color32::WHITE);
    }

    /// 取色器的色相/饱和方块：`draw_sprite(spr_hsv, 0, x1 + 20, y1 + 43)`，
    /// 原点 0、187x225，正好就是原版那两块拖拽判定区的大小。
    pub fn hsv_square(&self, p: &egui::Painter, at: Pos2) {
        self.hsv.draw(p, at, 0, Color32::WHITE);
    }

    /// 明度条：`draw_sprite_ext(spr_value, 0, …, make_color_hsv(h / 360 * 255,
    /// s * 2.55, 255), alpha)`。
    /// egui 的 image tint 和 GameMaker 的 modulate 都是「贴图 × 颜色」，同一套算法。
    pub fn value_bar(&self, p: &egui::Painter, at: Pos2, tint: Color32) {
        self.value.draw(p, at, 0, tint);
    }

    /// 取色器游标 `spr_radiobox`（12x12）：18 = 方块上那个圈，21 = 明度条上的竖标。
    pub fn picker_cursor(&self, p: &egui::Painter, at: Pos2, frame: usize) {
        self.radiobox.draw(p, at, frame, Color32::WHITE);
    }

    /// 欢迎窗动作按钮的图标：普通主题用 spr_bigicons，Fluent 按深浅用 _f/_d；
    /// 按下时整体右移 1px（原版 `b + (a > 1)`）。
    pub fn big_icon(&self, p: &egui::Painter, at: Pos2, th: &Theme, index: usize, pressed: bool) {
        let strip = if th.kind == ThemeKind::Fluent {
            if th.fdark { &self.bigicons_d } else { &self.bigicons_f }
        } else {
            &self.bigicons
        };
        strip.draw(p, at + if pressed { Vec2::splat(1.0) } else { Vec2::ZERO }, index, Color32::WHITE);
    }

    /// 欢迎窗动作按钮底图（224x32，m = 0 常态 / 1 悬停 / 2 按下）。
    pub fn frame2_button(&self, p: &egui::Painter, at: Pos2, th: &Theme, m: usize) {
        self.frame2_strip(th).draw(p, at, m, Color32::WHITE);
    }

    /// Note Block World 按钮：底图横向拉伸 1.5 倍（336x32），高度不变。
    pub fn frame2_button_wide(&self, p: &egui::Painter, at: Pos2, th: &Theme, m: usize) {
        let s = self.frame2_strip(th);
        s.blit(p, at, m, Vec2::new(s.fw * 1.5, s.fh), Color32::WHITE);
    }

    /// 最近歌曲行底图（320x16，m 同上）。
    pub fn frame5_row(&self, p: &egui::Painter, at: Pos2, th: &Theme, m: usize) {
        self.frame5_strip(th).draw(p, at, m, Color32::WHITE);
    }
}

/// 原版 `draw_sprite_ext(..., -1, alpha)`：不染色，只乘透明度。
pub(crate) fn alpha_tint(alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(255, 255, 255, (alpha.clamp(0.0, 1.0) * 255.0) as u8)
}

/// 原版 `draw_sprite_ext(..., color, alpha)`：既染色又乘透明度。
fn multiply(c: Color32, alpha: f32) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), (c.a() as f32 * alpha.clamp(0.0, 1.0)) as u8)
}

/// 挂在 `EditorState` 上的懒加载精灵缓存。
#[derive(Clone, Default)]
pub struct Icons {
    bank: Option<Arc<Bank>>,
    /// 已经找过一遍但资源缺失：不再每帧重新读盘。
    missing: bool,
    /// 首选项「旧图标」要换的两个窗口图标，下标就是原版的 `window_icon`。
    /// `None` = 还没试过；试过后每个槽位各自记录有没有读到。
    window: Option<[Option<Arc<egui::IconData>>; 2]>,
}

impl Icons {
    pub fn ensure(&mut self, ctx: &Context) {
        if self.bank.is_some() || self.missing {
            return;
        }
        let Some(root) = asset_root() else {
            self.missing = true;
            return;
        };
        match Bank::load(ctx, &root) {
            Some(bank) => self.bank = Some(Arc::new(bank)),
            None => {
                self.missing = true;
                eprintln!("nbs-editor: 图标资源 {root:?} 不完整，工具栏退回文字按钮");
            }
        }
    }

    pub fn bank(&self) -> Option<Arc<Bank>> {
        self.bank.clone()
    }


    /// 原版 `control_create.gml:59-60` + `control_draw.gml:27-31`：`window_icon` 为真时把窗口
    /// 图标换成 `Data\icon.ico`，为假时还原成程序自带的那份。读不到文件就返回 `None`，
    /// 调用方保持系统默认图标 —— 不换，而不是换一张假的。
    pub fn window_icon(&mut self, old: bool) -> Option<Arc<egui::IconData>> {
        if self.window.is_none() {
            self.window = Some(
                ["new", "old"].map(|n| load_window_icon(n).map(Arc::new)),
            );
        }
        self.window.as_ref()?[old as usize].clone()
    }
}

/// 与 `nbs-audio` 找采样同样的搜索顺序：可执行文件旁 → 工作目录。两边都按相对层级往上找，
/// 不把编译期的绝对路径写进二进制，换台机器/换个目录放 exe 也还能找到资源。
pub(crate) fn asset_root() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for up in ["", "..", "../..", "../../.."] {
                candidates.push(dir.join(up).join("assets/icons"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for up in ["", "..", "../.."] {
            candidates.push(cwd.join(up).join("assets/icons"));
        }
    }
    candidates.into_iter().find(|p| p.join("icons_classic").is_dir())
}

/// `assets/icons/window/<name>.png` 读成窗口图标。这两张是 256x256 的 RGBA PNG，
/// 也就是原版那两个 `.ico` 里唯一的一条图元（`icon.ico` 只有 256 一档）。
/// `pub` 是给入口 crate 用的：eframe 只在启动那一次会把图标同时发给标题栏和任务栏，
/// 所以 `NativeOptions` 里要按当前设置先选一张。
pub fn load_window_icon(name: &str) -> Option<egui::IconData> {
    let root = asset_root()?;
    let img = image::open(root.join("window").join(format!("{name}.png"))).ok()?;
    let (width, height) = (img.width(), img.height());
    Some(egui::IconData { rgba: img.into_rgba8().into_raw(), width, height })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 装机版 3.12 的内置乐器图标是 `spr_icons` 帧 10..29（铜块一族占 26..29），
    /// 第 20 号往后一律用通用图标帧，不能滑到 UNDO/COPY 那些 UI 帧上。
    #[test]
    fn instrument_frames_never_point_at_unrelated_icons() {
        for i in 0..frame::BUILTIN_ICON_FRAMES {
            assert_eq!(instrument_frame(i, 20), frame::INS_1 + i, "内置乐器 {i}");
        }
        for i in 20..40 {
            assert_eq!(
                instrument_frame(i, 20),
                frame::CUSTOM_INS_BASE,
                "索引 {i} 应退回通用图标帧"
            );
        }
        // 用到的帧必须真的在贴图表里（00..63）。
        for i in 0..=255u8 {
            let f = instrument_frame(i as usize, 20);
            assert!(f <= frame::INSBOX_COLLAPSE, "索引 {i} 取到不存在的帧 {f}");
        }
    }

    /// `Strip::blit` 对越界帧号是静默夹到最后一帧，画错了也不会报错。
    /// 3.11 的贴图目录比 3.12 少 4 帧，自定义乐器 `(i - 20) % 18 + 20` 取到 34..37 时
    /// 就全被夹成 33，音符盒的形状和颜色一起走样 —— 所以帧数必须钉在装机版的值上。
    #[test]
    fn block_and_icon_strips_have_every_frame() {
        let root = asset_root().expect("找不到 assets/icons");
        for (dir, want) in [
            ("block_color", 38),
            ("block_color_shape", 38),
            ("block_shape", 38),
            ("block", 1),
            ("block_sel", 1),
            ("instrumenticons", 21),
            ("notechart", 4),
            ("notechart_pointer", 8),
            ("gclef", 2),
            ("fclef", 1),
            ("note_sharp", 4),
            ("note_flat", 4),
            ("logo", 3),
            ("donate", 4),
            ("bigicons", 8),
            ("bigicons_f", 8),
            ("bigicons_d", 8),
            ("frame2", 3),
            ("frame2_retro", 3),
            ("frame2_dark", 3),
            ("frame2_fluent", 3),
            ("frame2_fluent_d", 3),
            ("frame5", 3),
            ("frame5_retro", 3),
            ("frame5_dark", 3),
            ("frame5_fluent", 3),
            ("frame5_fluent_d", 3),
            ("hsv", 1),
            ("value", 1),
            ("radiobox", 30),
        ] {
            let got = std::fs::read_dir(root.join(dir))
                .unwrap_or_else(|e| panic!("{dir} 目录读不到：{e}"))
                .filter_map(|e| e.ok())
                .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("png"))
                .count();
            assert_eq!(got, want, "{dir} 帧数不对，音符盒会画到错误的形状上");
        }
    }

    /// `spr_marker` 的「细身」帧（播放头 1/7/9，区间边界 3/5）实测只有 x=7、x=8 两根
    /// 完全不透明的列，另外 14 列整列透明。贴图原点取 x=8，所以指针落在整像素上时
    /// 屏幕上正好是 2 根实列 —— `grid.rs` 那条线宽断言和「落点必须吸附到整物理像素」
    /// 的修法都以这两根实列为前提（不吸附时 LINEAR 会把它摊成 3~4 列渐变，即用户实测
    /// 的「指针后面跟着一条浅蓝色的线」）。换贴图必须同步改那边，故钉在这里。
    #[test]
    fn the_marker_body_is_exactly_two_solid_columns() {
        let root = asset_root().expect("找不到 assets/icons");
        for frame in [1, 3, 5, 7, 9] {
            let path = root.join("marker").join(format!("{frame:02}.png"));
            let img = image::open(&path)
                .unwrap_or_else(|e| panic!("{} 读不到：{e}", path.display()))
                .into_rgba8();
            assert_eq!((img.width(), img.height()), (16, 15), "帧 {frame} 尺寸变了");
            let mut solid: Vec<u32> = Vec::new();
            let mut faded = 0usize;
            for x in 0..16u32 {
                let mut all_opaque = true;
                let mut any_partial = false;
                for y in 0..15u32 {
                    let a = img.get_pixel(x, y).0[3];
                    all_opaque &= a == 255;
                    any_partial |= a > 0 && a < 255;
                }
                if all_opaque {
                    solid.push(x);
                }
                if any_partial {
                    faded += 1;
                }
            }
            assert_eq!(
                solid,
                vec![7, 8],
                "帧 {frame} 的不透明列变了，指针线宽跟着变"
            );
            assert_eq!(faded, 0, "帧 {frame} 有半透明列，指针会拖出一条浅色影");
        }
    }
}
