//! 视口与坐标换算 —— 视口剔除（culling）的所在地。
//!
//! 原版每格固定 32px（`draw_block(x1 + 2 + 32 * a - note_offset, y1 + 34 + 32 * b, …)`），
//! 缩放靠整窗口的 `window_scale`（GM 画面整体放大，工具栏 / 钢琴栏跟着变大）。
//! 端口按用户要求改成「只缩放画布」：`window_scale` 只落到 [`Viewport::scale`]，
//! 每格 `32 × scale` px，菜单 / 工具栏 / 状态栏 / 钢琴栏保持系统原生尺寸不动。
//! 所有绘制只遍历 `[start_tick, start_tick+cols)`，与歌曲总长度无关。

use egui::{Pos2, Rect, Vec2};

/// 原版每格 32px。
pub const BASE_CELL: f32 = 32.0;
/// 原版时间轴带：y1+2 .. y1+34（画布内，跟缩放走）。
pub const TIMELINE_HEIGHT: f32 = 32.0;
/// 原版滚动条厚度 32（画布内，跟缩放走）。
pub const SCROLLBAR_SIZE: f32 = 32.0;
/// 滚动条专用的固定缩放（偏离原版，用户要求 #88）：原版把 `window_scale` 整体乘到
/// 画布上，缩到 10% 时 32px 的条只剩 3px，抓不住。钉在 67% 档的尺寸。
pub const BAR_SCALE: f32 = 0.67;
/// 时间轴带专用的固定缩放（偏离原版，用户要求 #90）：同样钉死，指针的箭头帽、
/// 竖线、刻度数字和进度栏保持 100% 档大小，缩小界面时指针不会细到看不见。
pub const RULER_SCALE: f32 = 1.0;
/// 原版白键高 128，上方留 2px。
pub const PIANO_HEIGHT: f32 = 130.0;
/// 原版状态栏分隔线在 `rh - 24`。
pub const STATUS_HEIGHT: f32 = 24.0;
/// 原版菜单标签 y = 1，高 18 → 整条 20。
pub const MENU_HEIGHT: f32 = 20.0;
/// 原版图标条 y = 20..49（`spr_iconbar` 高 30），下方 4px 是窗口底色空带：
/// 网格带顶在 `y1 + 2 = 52`，图层面板头部带顶在 `54`。
/// 整条取 34 是为了让面板高度之和 = 54，时间轴带和第一行正好落在原版像素上。
pub const TOOLBAR_HEIGHT: f32 = 34.0;
/// 原版图标条自身的可见高度。
pub const TOOLBAR_STRIP_HEIGHT: f32 = 30.0;

/// 时间轴带的屏幕高度。网格的 `split()` 和图层栏都用它——两边算出的行数、
/// 宏条位置才对得上，所以只允许从这一处取。
pub fn timeline_band() -> f32 {
    TIMELINE_HEIGHT * RULER_SCALE
}

/// 滚动条的屏幕厚度。同上，网格和图层栏共用一个数。
pub fn bar_thickness() -> f32 {
    SCROLLBAR_SIZE * BAR_SCALE
}

#[derive(Clone, Debug)]
pub struct Viewport {
    /// 左上角可见 tick（原版 `starta`）。画布真实的横向位置是 [`Self::view_tick`]。
    pub start_tick: u32,
    /// 横向亚格偏移 ∈ `[0,1)`，单位是**格**而不是像素 —— 换缩放档不会漂，
    /// 绘制时统一乘 [`Self::cell`]。写入只走 [`Self::set_view_tick`]。
    pub sub_tick: f32,
    /// 左上角可见 layer（原版 `startb`）。
    pub start_layer: u32,
    /// 纵向亚格偏移，同 [`Self::sub_tick`]。原版没有这一项（`startb` 也是整数），
    /// 端口加它是为了让触控板慢滑 / 中键拖动不被取整吞掉 —— 见 `grid::scroll_bars`。
    pub sub_layer: f32,
    /// 网格区域左上角（屏幕坐标），每帧由布局计算。
    pub origin: Pos2,
    /// 网格区域尺寸。
    pub size: Vec2,
    /// 播放跟随时的亚 tick 平滑偏移（原版 `note_offset`），单位像素。
    /// 与 `sub_tick` 是两回事：这一项归播放跟随，滚动通路绝不写它。
    pub note_offset: f32,
    /// 网格缩放倍率：原版 `window_scale` 相对系统 DPI 的比值（出厂恒 1）。
    /// 只作用于画布（格距、标尺带、图层面板），chrome 不缩放。
    pub scale: f32,
    /// 时间轴相对行高的压缩比例，独立于歌曲数据。
    pub horizontal_ratio: f32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            start_tick: 0,
            sub_tick: 0.0,
            start_layer: 0,
            sub_layer: 0.0,
            origin: Pos2::ZERO,
            size: egui::vec2(800.0, 400.0),
            note_offset: 0.0,
            scale: 1.0,
            horizontal_ratio: 1.0,
        }
    }
}

impl Viewport {
    /// 每格像素：原版 32 × 缩放。
    pub fn cell(&self) -> f32 {
        BASE_CELL * self.scale
    }

    pub fn cell_width(&self) -> f32 {
        BASE_CELL * (self.scale * self.horizontal_ratio).max(0.01)
    }

    pub fn cell_size(&self) -> Vec2 {
        Vec2::new(self.cell_width(), self.cell())
    }

    /// 画布内的原版像素 → 屏幕像素的换算系数（就是 [`Self::scale`] 的别名，
    /// 让「带内装饰 16px」这类常量的换算点写起来短）。
    pub fn u(&self) -> f32 {
        self.scale
    }

    /// 画布真实的横向位置（刻，含亚刻）：`start_tick + sub_tick`。
    pub fn view_tick(&self) -> f64 {
        self.start_tick as f64 + self.sub_tick as f64
    }

    /// 画布真实的纵向位置（层，含亚层）。
    pub fn view_layer(&self) -> f64 {
        self.start_layer as f64 + self.sub_layer as f64
    }

    /// 写横向位置的**唯一**入口：把连续格坐标拆成「整数起点 + 亚格」。
    ///
    /// 取 `floor` 而不是 `trunc`，往回滚才会从 `0.3` 收到 `0` 而不是跳到 `1`；
    /// 传整数进来就等于清掉亚格 —— 「定位」语义的写入（跳区间、Home/End/PageUp、
    /// 撤销定位、播放跟随、拖滑块）都传整数，只有滚动和中键拖动传连续值。
    pub fn set_view_tick(&mut self, v: f64) {
        if v <= 0.0 {
            self.start_tick = 0;
            self.sub_tick = 0.0;
            return;
        }
        let whole = v.floor();
        self.start_tick = whole.max(0.0) as u32;
        self.sub_tick = (v - whole) as f32;
    }

    /// 写纵向位置的唯一入口，同 [`Self::set_view_tick`]。
    pub fn set_view_layer(&mut self, v: f64) {
        if v <= 0.0 {
            self.start_layer = 0;
            self.sub_layer = 0.0;
            return;
        }
        let whole = v.floor();
        self.start_layer = whole.max(0.0) as u32;
        self.sub_layer = (v - whole) as f32;
    }

    /// 可见列数（多算 1 列给平滑滚动留余量）。
    pub fn columns(&self) -> u32 {
        (self.size.x / self.cell_width()).ceil() as u32 + 1
    }

    pub fn rows(&self) -> u32 {
        (self.size.y / self.cell()).ceil() as u32 + 1
    }

    pub fn tick_x(&self, tick: i64) -> f32 {
        let c = self.cell_width();
        self.origin.x + (tick - self.start_tick as i64) as f32 * c - self.sub_tick * c
            - self.note_offset
    }

    pub fn layer_y(&self, layer: i64) -> f32 {
        let c = self.cell();
        self.origin.y + (layer - self.start_layer as i64) as f32 * c - self.sub_layer * c
    }

    /// 屏幕 x → 刻号。必须先加完亚格再 `floor`，否则半格偏移会让整列错一位。
    pub fn x_tick(&self, x: f32) -> i64 {
        let c = self.cell_width() as f64;
        (self.view_tick() + ((x as f64 + self.note_offset as f64 - self.origin.x as f64) / c)).floor()
            as i64
    }

    pub fn y_layer(&self, y: f32) -> i64 {
        let c = self.cell() as f64;
        (self.view_layer() + ((y as f64 - self.origin.y as f64) / c)).floor() as i64
    }

    /// 屏幕坐标 → 绝对格坐标，超出网格返回 None。
    pub fn cell_at(&self, pos: Pos2) -> Option<(u32, u32)> {
        if !Rect::from_min_size(self.origin, self.size).contains(pos) {
            return None;
        }
        let t = self.x_tick(pos.x);
        let l = self.y_layer(pos.y);
        if t < 0 || l < 0 {
            return None;
        }
        Some((t as u32, l as u32))
    }

    pub fn cell_rect(&self, tick: i64, layer: i64) -> Rect {
        let x = self.tick_x(tick);
        let y = self.layer_y(layer);
        Rect::from_min_size(Pos2::new(x, y), self.cell_size())
    }

    /// 可见范围（半开区间），供 `Song::notes_in_view` 使用。
    /// **绝不会返回整首歌的范围** —— 这是 culling 的硬约束。
    pub fn visible_range(&self) -> (u32, u32, u32, u32) {
        let t0 = self.start_tick;
        let t1 = t0 + self.columns();
        let l0 = self.start_layer;
        let l1 = l0 + self.rows();
        (t0, t1, l0, l1)
    }

    /// 是否落在可见矩形内（选区/播放头的整体剔除）。
    pub fn rect_intersects(&self, x0: i64, y0: i64, x1: i64, y1: i64) -> bool {
        let (t0, t1, l0, l1) = self.visible_range();
        x1 >= t0 as i64 && x0 <= t1 as i64 && y1 >= l0 as i64 && y0 <= l1 as i64
    }

    /// 端口自加（撤销定位）：把闭区间格子范围平移进视野。已经全看得见就一动不动，
    /// 看不见也只推到刚好露出边缘，范围比视野还宽时对齐到左上角。
    /// 原版 `action_undo()` 完全不碰 `starta/startb`，所以这里不复用
    /// [`Self::follow_marker`] 的翻页档位，避免跳成「整页翻」那种大动作。
    /// 返回是否真的动了视口。
    pub fn reveal_range(&mut self, tick0: u32, layer0: u32, tick1: u32, layer1: u32) -> bool {
        // 首帧还没布局时 size 为 0，下面的 `max(1.0)` 会把视野当成只有一格，
        // 任何稍大点的范围都被判定成「放不下」而甩到左上角对齐，这里直接不动。
        if self.size.x <= 0.0 || self.size.y <= 0.0 {
            return false;
        }
        // 用完整可见的格数（同 follow_marker），带余量的 columns() 会晚一列才判定为看不见。
        let cols = (self.size.x / self.cell_width()).floor().max(1.0) as i64;
        let rows = (self.size.y / self.cell()).floor().max(1.0) as i64;
        let before = (self.start_tick, self.start_layer);
        let fit = |start: u32, lo: u32, hi: u32, span_view: i64| -> u32 {
            let (lo, hi, start) = (lo as i64, hi as i64, start as i64);
            let span = hi - lo + 1;
            let next = if span >= span_view {
                lo
            } else if lo < start {
                lo
            } else if hi >= start + span_view {
                hi + 1 - span_view
            } else {
                start
            };
            next.max(0) as u32
        };
        let nt = fit(self.start_tick, tick0, tick1, cols);
        let nl = fit(self.start_layer, layer0, layer1, rows);
        // 「定位」语义：真把视口推走了才清亚格。范围全在视野里时一动不动，
        // 这时清亚格等于让画布凭空跳半格。
        if nt != self.start_tick {
            self.set_view_tick(nt as f64);
        }
        if nl != self.start_layer {
            self.set_view_layer(nl as f64);
        }
        before != (self.start_tick, self.start_layer)
    }

    /// 播放头滚动跟随，对应原版 `marker_pagebypage` 的三档
    /// （`control_draw.gml:1090-1106` + `:375`）。
    /// `backward` 就是原版的 `forward = -1`（按住 ← 或快退按钮）。
    ///
    /// 跟随属于「定位」语义：每次推整数起点都把 `sub_tick` 归零（亚层不受影响，
    /// 纵向滚动照样保留）。所以播放中横向滚出的那半格活不过下一帧 —— 这和改之前
    /// 一致（旧代码同样每帧重写整数起点），本轮没有动播放手感。
    pub fn follow_marker(&mut self, marker: f64, mode: u8, backward: bool) {
        // 原版用的是 `totalcols`（完整可见的列数）；`columns()` 为平滑滚动多算了 1 列，
        // 用它翻页会晚一列触发、居中也会偏一列。
        let cols = (self.size.x / self.cell_width()).floor().max(1.0) as f64;
        let m = marker.max(0.0);
        if mode == 1 {
            let start = self.view_tick();
            // 按页：只有播放头跑出可视页才翻页，翻完播放头落在第 2 列（`starta = marker_pos - 1`）。
            if m.floor() >= start + cols - 1.0 {
                self.set_view_tick((m - 1.0).max(0.0).floor());
            } else if m.floor() < start + 1.0 && backward {
                // 原版 1098 行：往回翻页只在按住 ← / 快进快退的「退」那一侧时才发生。
                self.set_view_tick((m.floor() - cols + 1.0).max(0.0));
            }
            self.note_offset = 0.0;
        } else {
            let target = (m - (cols / 2.0).ceil()).max(0.0);
            self.set_view_tick(target.floor());
            // 原版 `note_offset` 只在按帧（=2）时才有亚刻位移；按刻（=0）整刻对齐。
            // 刻意偏离：原版 `control_draw.gml:307` 外面还套了一层 `floor(...)`，位移只到整
            // 逻辑像素（画布再整体缩放到屏幕）；这里保留小数，播放头才能按帧连续走。代价是
            // 网格线落点变成亚像素，由 `grid.rs` 画竖线时统一吸附到物理像素格子上。
            self.note_offset = if mode == 2 {
                (target.fract() * self.cell_width() as f64) as f32
            } else {
                0.0
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nbs_core::model::Song;

    #[test]
    fn coordinate_roundtrip() {
        let mut v = Viewport::default();
        v.origin = Pos2::new(100.0, 60.0);
        v.size = egui::vec2(640.0, 320.0);
        v.start_tick = 37;
        v.start_layer = 4;
        assert_eq!(v.x_tick(v.tick_x(52)), 52);
        assert_eq!(v.y_layer(v.layer_y(9)), 9);
        assert_eq!(v.cell_at(Pos2::new(100.0, 60.0)), Some((37, 4)));
        assert_eq!(v.cell_at(Pos2::new(10.0, 10.0)), None);
    }

    /// 缩放只改格距，坐标换算必须两边都对得上（画布缩放的根基）。
    #[test]
    fn scale_multiplies_the_cell() {
        let mut v = Viewport::default();
        v.origin = Pos2::new(100.0, 60.0);
        v.size = egui::vec2(640.0, 320.0);
        v.scale = 2.0;
        assert_eq!(v.cell(), 64.0);
        assert_eq!(v.x_tick(v.tick_x(52)), 52);
        assert_eq!(v.y_layer(v.layer_y(9)), 9);
        // origin 右下 63.9px 还在第 0 格（格宽 64），跨过 64 就是下一格。
        assert_eq!(v.cell_at(Pos2::new(163.9, 123.9)), Some((0, 0)));
        assert_eq!(v.cell_at(Pos2::new(164.1, 60.0)), Some((1, 0)));
    }

    #[test]
    fn visible_range_is_bounded_by_screen() {
        let mut v = Viewport::default();
        v.size = egui::vec2(640.0, 320.0);
        let (t0, t1, l0, l1) = v.visible_range();
        assert!(t1 - t0 <= 21);
        assert!(l1 - l0 <= 11);
        let song = Song::demo();
        assert_eq!(song.notes_in_view(t0, t1, l0, l1).len() <= 22 * 12, true);
    }

    /// 亚格：写入取 `floor`、负方向落回 0、正反换算两边都对得上。
    /// 断言里的落点是半格偏移后的真实边界（`origin` 那个像素已经是第 12 列的第二半）。
    #[test]
    fn sub_cells_split_and_rejoin_without_drift() {
        let mut v = Viewport::default();
        v.origin = Pos2::new(100.0, 60.0);
        v.size = egui::vec2(640.0, 320.0);

        v.set_view_tick(12.5);
        assert_eq!((v.start_tick, v.sub_tick), (12, 0.5));
        assert!((v.view_tick() - 12.5).abs() < 1e-6);
        // 第 12 列的左边缘被亚格推到 origin 左边半格（100 − 16 = 84）。
        assert!((v.tick_x(12) - 84.0).abs() < 0.01);
        assert_eq!(v.x_tick(83.9), 11, "84 之前还是上一列");
        assert_eq!(v.x_tick(84.0), 12, "恰好压在列边界上算这一列");
        assert_eq!(v.x_tick(100.0), 12, "origin 落在这列的第二半");
        assert_eq!(v.x_tick(115.9), 12);
        assert_eq!(v.x_tick(116.0), 13);

        // 传整数就等于清亚格（所有「定位」语义的写入靠这一点）。
        v.set_view_tick(30.0);
        assert_eq!((v.start_tick, v.sub_tick), (30, 0.0));
        // 往回滚过原点：0.3 → 落回 0，不许跳到 1。
        v.set_view_tick(0.3);
        assert_eq!((v.start_tick, v.sub_tick), (0, 0.3));
        v.set_view_tick(-0.2);
        assert_eq!((v.start_tick, v.sub_tick), (0, 0.0));

        // 层方向同形：第 4 层顶边被推到 52。
        v.set_view_layer(4.25);
        assert_eq!((v.start_layer, v.sub_layer), (4, 0.25));
        assert!((v.layer_y(4) - 52.0).abs() < 0.01);
        assert_eq!(v.y_layer(51.9), 3);
        assert_eq!(v.y_layer(52.0), 4);
    }

    /// 亚格存的是「格」而不是像素：换缩放档时它自动跟着格距走，不需要换算。
    #[test]
    fn sub_cells_follow_the_cell_size_not_the_pixel_count() {
        let mut v = Viewport::default();
        v.origin = Pos2::ZERO;
        v.set_view_tick(0.5);
        assert!((v.tick_x(0) + 16.0).abs() < 0.01, "100% 档半格 = 16px");
        v.scale = 2.0;
        assert!((v.tick_x(0) + 32.0).abs() < 0.01, "200% 档半格 = 32px");
        assert_eq!(v.x_tick(-32.0), 0);
        assert_eq!(v.x_tick(-33.0), -1);
    }

    /// 原版 `marker_pagebypage` 的三档必须互相有真实差别。
    #[test]
    fn follow_marker_has_three_modes() {
        let mut v = Viewport::default();
        v.size = egui::vec2(640.0, 320.0); // 原版 totalcols = 640 / 32 = 20
        v.start_tick = 0;
        v.follow_marker(10.0, 1, false);
        assert_eq!((v.start_tick, v.note_offset), (0, 0.0), "按页：没跑出可视页就不动");
        v.follow_marker(20.0, 1, false);
        assert_eq!((v.start_tick, v.note_offset), (19, 0.0), "按页：翻过后播放头落在第 2 列");
        v.follow_marker(5.0, 1, false);
        assert_eq!(v.start_tick, 19, "按页：不按住 ← 不会自己往回翻页");
        v.follow_marker(5.0, 1, true);
        assert_eq!(v.start_tick, 0, "按页：按住 ← 倒回左边界外时回到它自己那页");
        v.start_tick = 0;
        v.follow_marker(24.5, 0, false);
        assert_eq!((v.start_tick, v.note_offset), (14, 0.0), "按刻：居中但整刻对齐");
        v.start_tick = 0;
        v.follow_marker(24.5, 2, false);
        assert_eq!((v.start_tick, v.note_offset), (14, 16.0), "按帧：居中且带半刻位移");

        // 跟随是「定位」语义：写整数起点的那一帧必须把亚刻归零，否则两处亚刻相加双计。
        v.start_tick = 0;
        v.sub_tick = 0.5;
        v.follow_marker(24.5, 2, false);
        assert_eq!(v.sub_tick, 0.0, "居中跟随每帧重写起点，亚刻该归零");
        // 按页档在页内根本不重写 → 播放中滚出的那半格留在原处。
        v.start_tick = 0;
        v.sub_tick = 0.5;
        v.note_offset = 0.0;
        v.follow_marker(10.0, 1, false);
        assert_eq!((v.start_tick, v.sub_tick), (0, 0.5), "没翻页就不碰视口");
    }

    /// 撤销定位（端口自加）：看得见绝不动，看不见只推到刚好露出，范围比视野宽才左上对齐。
    #[test]
    fn reveal_range_pans_the_minimum_amount() {
        let mut v = Viewport::default();
        v.size = egui::vec2(0.0, 0.0);
        assert!(
            !v.reveal_range(500, 3, 505, 4),
            "还没布局就把视口甩进了范围左上角"
        );
        assert_eq!((v.start_tick, v.start_layer), (0, 0));

        v.size = egui::vec2(640.0, 320.0); // 20 列 × 10 行
        v.note_offset = 7.0;
        v.start_tick = 100;
        v.start_layer = 5;
        v.sub_tick = 0.5;
        v.sub_layer = 0.5;
        assert!(!v.reveal_range(105, 6, 108, 8), "全在视野里还推视口");
        assert_eq!((v.start_tick, v.start_layer), (100, 5));
        assert_eq!(v.note_offset, 7.0, "定位不碰亚刻偏移");
        assert_eq!(
            (v.sub_tick, v.sub_layer),
            (0.5, 0.5),
            "没推动视口就不该顺手清亚格（那会让画布凭空跳半格）"
        );

        assert!(v.reveal_range(40, 6, 45, 8), "左侧看不见要往前推");
        assert_eq!(v.sub_tick, 0.0, "推走的那一轴清亚格（定位语义）");
        assert_eq!(v.sub_layer, 0.5, "没动的那一轴保留亚层");
        assert_eq!(
            (v.start_tick, v.start_layer),
            (40, 5),
            "往左推贴住左边界，行不动"
        );

        v.start_tick = 100;
        assert!(v.reveal_range(130, 6, 139, 8), "右侧看不见要往后推");
        assert_eq!(v.start_tick, 120, "推到 120..139 刚好 20 列");

        v.start_tick = 0;
        assert!(v.reveal_range(300, 0, 340, 3), "范围比视野宽要左上对齐");
        assert_eq!(v.start_tick, 300);

        v.start_tick = 0;
        v.start_layer = 0;
        assert!(v.reveal_range(0, 20, 1, 24), "行方向同理");
        assert_eq!(
            (v.start_tick, v.start_layer),
            (0, 15),
            "推到 15..24 刚好 10 行"
        );
    }
}
