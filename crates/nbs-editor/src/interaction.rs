//! 交互状态机（对应原版 `window` + `select` + `select_press*` 那一组变量）。
//!
//! 原版把输入与绘制混在 `control_draw()` 的一帧里；这里拆成
//! `InputSnapshot → 状态迁移 → 绘制`，但保留同一套语义：
//! 框选(1) / 减选(2)、浮动选区拖拽、修饰键、边缘自动滚动。

use egui::{CursorIcon, Pos2, Ui, Vec2};
use nbs_core::selection::SelectionSnapshot;

#[derive(Clone, Debug, PartialEq)]
pub enum DragMode {
    None,
    /// 左键拖框 = 加选，右键拖框 = 减选。
    BoxSelect {
        anchor: (i64, i64),
        subtract: bool,
        alt_copy: bool,
    },
    /// 按住浮动选区里的音符拖动。
    MoveSelection {
        grab: (i64, i64),
        origin: (i64, i64),
        before: SelectionSnapshot,
    },
    /// 中键 / 空格拖动画布。记的是**含亚格**的真实位置，否则拖完松手会被拽回整格。
    PanView {
        start: Pos2,
        start_tick: f64,
        start_layer: f64,
    },
    DragScrollbarH { grab: f32 },
    DragScrollbarV { grab: f32 },
    DragMarker { marker_start: f64, pointer_start: f64 },
    /// 原版 `timeline_pressa >= 0`：在标尺空白处按下、还没横向拖开。
    /// 拖开 → 画一段区间（[`DragMode::DragSectionEnd`]）；原地松开 → 播放头跳过去。
    PressTimeline {
        pressa: i64,
    },
    /// 原版 `w_dragsection_start`：拖区间左边界（`control_draw.gml:1102-1110`）。
    DragSectionStart,
    /// 原版 `w_dragsection_end`：拖区间右边界（`control_draw.gml:1112-1120`），
    /// 在标尺上横向拖出新段时也用它。
    DragSectionEnd,
}

#[derive(Clone, Debug)]
pub struct Interaction {
    pub mode: DragMode,
    pub pressed_cell: Option<(i64, i64)>,
    pub pressed_pos: Option<Pos2>,
    /// 本帧指针最新位置（`InputSnapshot::pointer` 的镜像），
    /// 供绘制阶段画框选矩形用 —— `draw_grid` 不直接读输入。
    pub latest_pos: Option<Pos2>,
    pub hover: Option<(i64, i64)>,
    /// 上一次边缘滚动的时间，离开热区或结束拖动后清空。
    pub edge_scroll_time: Option<f64>,
    /// 正在进行的这一轮滚动（见 `grid::scroll_gesture`）。`None` = 轮与轮之间。
    pub scroll_gesture: Option<ScrollGesture>,
    pub(crate) wheel_pan: [Option<crate::grid::WheelPan>; 2],
    pub cursor: CursorIcon,
    /// 本帧点击是否发生在网格区域（阻止弹窗误吞输入）。
    pub click_in_grid: bool,
    /// 右键已弹出上下文菜单，松开时不要再删除音符。
    pub suppress_next_click: bool,
    pub ctrl_at_press: bool,
    pub alt_at_press: bool,
    pub secondary_at_press: bool,
    /// 本帧绘制的可见音符数（状态栏性能显示）。
    pub visible_notes: usize,
}

impl Default for Interaction {
    fn default() -> Self {
        Self {
            mode: DragMode::None,
            pressed_cell: None,
            pressed_pos: None,
            latest_pos: None,
            hover: None,
            edge_scroll_time: None,
            scroll_gesture: None,
            wheel_pan: [None; 2],
            cursor: CursorIcon::Default,
            click_in_grid: false,
            suppress_next_click: false,
            ctrl_at_press: false,
            alt_at_press: false,
            secondary_at_press: false,
            visible_notes: 0,
        }
    }
}

impl Interaction {
    /// 网格式拖拽（框选 / 移选区 / 平移）是否在进行中。标尺那三种状态
    /// （按下待判定、拖区间两端）由 `grid::handle_timeline_input` 自己收尾，
    /// 不归这里 —— 原版 `w_dragsection_*` 也只在松开左键时才结束，
    /// 和鼠标跑没跑出编辑区无关。
    pub fn is_dragging(&self) -> bool {
        !matches!(
            self.mode,
            DragMode::None
                | DragMode::PressTimeline { .. }
                | DragMode::DragSectionStart
                | DragMode::DragSectionEnd
        )
    }
    pub fn reset(&mut self) {
        self.mode = DragMode::None;
        self.pressed_cell = None;
        self.pressed_pos = None;
        self.edge_scroll_time = None;
        self.cursor = CursorIcon::Default;
        self.ctrl_at_press = false;
        self.alt_at_press = false;
        self.secondary_at_press = false;
    }
}

/// 一轮连续滚动开始时定下的动作，整轮沿用，中途不改道（见 `grid::scroll_gesture`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrollAction {
    /// 平移视口。
    Pan,
    /// 改这颗音符的属性（原版 `exist && changepitch`）。
    Note(i64, i64),
    /// 原版 `mousewheel = 1`：轮换音色。
    Instrument,
    /// 原版 `mousewheel = 2`：轮换键。
    Key,
}

/// 正在进行的这一轮滚动。触控板一轮 = 手指按下到抬起，可能几十帧；
/// 期间指针底下的格子会随画面移动而变，所以判定必须在轮开始时钉住。
///
/// 这里**不再记输入源**：步长由「这一笔是不是整格」当场决定（`grid::scroll_bars`），
/// 抬手后漏桶剩下的量一律不读 —— 惯性已按 2026-12-14 的拍板整条作废。
#[derive(Clone, Copy, Debug)]
pub struct ScrollGesture {
    pub action: ScrollAction,
    /// 最近一次看到这轮输入的 egui 时间（秒），超过 `grid::SCROLL_STREAM_GAP` 就算新一轮。
    pub seen_at: f64,
}

/// 一帧输入快照，避免在绘制过程中反复借用 `InputState`。
#[derive(Clone, Debug, Default)]
pub struct InputSnapshot {
    pub hover: Option<Pos2>,
    pub pointer: Option<Pos2>,
    pub primary_pressed: bool,
    pub primary_down: bool,
    pub primary_released: bool,
    pub secondary_pressed: bool,
    pub secondary_down: bool,
    pub secondary_released: bool,
    pub middle_pressed: bool,
    pub middle_down: bool,
    pub middle_released: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    /// `raw_scroll_delta`：本帧到达的滚轮量，单位是逻辑像素。
    /// **刻意不读 `smooth_scroll_delta`**：那是 egui 漏桶的输出，对鼠标滚轮同样生效
    /// （`is_smooth` 只在 `Point` 且不足 8px 时才为真，`Line` 一律进桶），
    /// 拿它当触控板判据会把鼠标带进亚格路径。本机实测一格的尾巴长 154.6 / 227.4 / 246.3 ms。
    /// 一格滚轮在这里是 `grid::NOTCH_PX`（40）像素。
    pub scroll: Vec2,
    /// 仅明确的鼠标滚轮或 Windows 未标来源的整格滚轮启用平滑平移。
    pub mouse_wheel: bool,
    /// `InputState::time`：给滚轮流定超时用（反应式渲染下帧数不能当时间用）。
    pub time: f64,
}

impl InputSnapshot {
    pub fn read(ui: &Ui) -> Self {
        ui.input(|i| Self {
            hover: i.pointer.hover_pos(),
            pointer: i.pointer.latest_pos(),
            primary_pressed: i.pointer.button_pressed(egui::PointerButton::Primary),
            primary_down: i.pointer.primary_down(),
            primary_released: i.pointer.button_released(egui::PointerButton::Primary),
            secondary_pressed: i.pointer.button_pressed(egui::PointerButton::Secondary),
            secondary_down: i.pointer.secondary_down(),
            secondary_released: i.pointer.button_released(egui::PointerButton::Secondary),
            middle_pressed: i.pointer.button_pressed(egui::PointerButton::Middle),
            middle_down: i.pointer.middle_down(),
            middle_released: i.pointer.button_released(egui::PointerButton::Middle),
            ctrl: i.modifiers.ctrl,
            shift: i.modifiers.shift,
            alt: i.modifiers.alt,
            // 滚轮事件可能比帧末的 Ctrl 松开更早，不能再把缩放输入交给平移或改音高。
            scroll: if i.events.iter().any(|event| matches!(event,
                egui::Event::MouseWheel { modifiers, .. } if modifiers.ctrl || modifiers.command
            )) {
                egui::Vec2::ZERO
            } else {
                crate::wheel_delta(i)
            },
            mouse_wheel: crate::grid::mouse_wheel_input(i),
            time: i.time,
        })
    }
}
