//! 文档 = 歌曲 + 浮动选区 + 历史 + 剪贴板。
//! 所有编辑命令都通过 `Tx`（事务）执行：事务声明要监视的单元格，
//! 命令随意改动歌曲/图层/元数据，提交时自动求出紧凑 diff 并压入历史。

use std::collections::BTreeSet;

use crate::history::{CellDelta, Edit, History, LayerDelta, MetaDelta};
use crate::history_labels::{Description, count, rows};
use crate::model::{
    short_to_panning_velocity, Layer, LockMode, Note, Song, SongMeta, FIRST_CUSTOM_INDEX, MC_KEY_MAX,
    MC_KEY_MIN,
};
use crate::selection::{collect_rect, Selection, SelectionNote, SelectionSnapshot};

pub struct Document {
    pub song: Song,
    pub selection: Selection,
    pub history: History,
    pub clipboard: Vec<SelectionNote>,
    pub clipboard_text: String,
}

impl Default for Document {
    fn default() -> Self {
        Self::new()
    }
}

pub struct Tx<'a> {
    doc: &'a mut Document,
    label: String,
    description: Description,
    keys: BTreeSet<(u32, u32)>,
    before: Vec<(u32, u32, Option<Note>)>,
    layers_before: Option<Vec<Layer>>,
    meta_before: Option<SongMeta>,
    selection_before: SelectionSnapshot,
    track_sel: bool,
}

impl<'a> Tx<'a> {
    /// 声明一个会被改动的格子；重复声明自动去重。
    pub fn watch(&mut self, tick: u32, layer: u32) {
        if self.keys.insert((tick, layer)) {
            self.before
                .push((tick, layer, self.doc.song.get(tick, layer)));
        }
    }

    pub fn watch_notes(&mut self, notes: &[(u32, u32, Note)]) {
        for (t, l, _) in notes {
            self.watch(*t, *l);
        }
    }

    /// 只监视矩形内**已有音符**的格子（避免全选时遍历 10 万 × 100 个空格）。
    pub fn watch_rect_existing(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        if x1 < x0 || y1 < y0 {
            return;
        }
        let cells: Vec<(u32, u32, Note)> = self.doc.song.notes_in_rect(x0, y0, x1, y1);
        self.watch_notes(&cells);
    }

    pub fn track_layers(&mut self) {
        self.layers_before = Some(self.doc.song.layers.clone());
    }

    pub fn track_meta(&mut self) {
        self.meta_before = Some(self.doc.song.meta.clone());
    }

    pub fn track_selection(&mut self) {
        self.track_sel = true;
    }

    pub fn song(&mut self) -> &mut Song {
        &mut self.doc.song
    }

    pub fn read_song(&self) -> &Song {
        &self.doc.song
    }

    pub fn selection(&mut self) -> &mut Selection {
        &mut self.doc.selection
    }

    pub fn read_selection(&self) -> &Selection {
        &self.doc.selection
    }

    pub fn commit(self) {
        self.finish(false);
    }

    fn finish(self, extend_stroke: bool) {
        let cells: Vec<CellDelta> = self
            .before
            .iter()
            .map(|&(t, l, before)| CellDelta {
                tick: t,
                layer: l,
                before,
                after: self.doc.song.get(t, l),
            })
            .filter(|d| !d.is_noop())
            .collect();

        let layers = self
            .layers_before
            .filter(|old| *old != self.doc.song.layers)
            .map(|before| LayerDelta {
                stroke_rows: None,
                before,
                after: self.doc.song.layers.clone(),
            });
        let meta = self
            .meta_before
            .filter(|old| *old != self.doc.song.meta)
            .map(|before| MetaDelta {
                before,
                after: self.doc.song.meta.clone(),
            });
        let selection = (self.track_sel && self.selection_before != self.doc.selection)
            .then(|| (self.selection_before, self.doc.selection.clone()));

        let mut edit = Edit {
            label: self.label,
            cells,
            layers,
            meta,
            selection,
        };
        if edit.is_empty() {
            return;
        }
        edit.describe(self.description, &self.doc.song);
        self.doc.song.rev += 1;
        if extend_stroke {
            self.doc.history.extend_layer_stroke(edit);
        } else {
            self.doc.history.push(edit);
        }
    }
}

#[derive(Clone, Copy)]
pub enum LayerButton {
    Mute,
    Solo,
    Select,
}

/// 按下的行固定为起点，当前指针所在行是范围终点。
pub struct LayerStroke {
    button: LayerButton,
    enable: bool,
    anchor: u32,
    end: u32,
    dirty_before: bool,
    rev: u64,
    started: bool,
}

impl LayerStroke {
    pub fn start(doc: &mut Document, row: u32, button: LayerButton) -> Option<Self> {
        let layer = doc.song.layers.get(row as usize)?;
        let enable = match button {
            LayerButton::Mute => layer.lock != LockMode::Locked,
            LayerButton::Solo => layer.lock != LockMode::Solo,
            LayerButton::Select => {
                // 只有整行都已选中才取消，部分选中时补齐整行。
                !doc.selection
                    .notes
                    .iter()
                    .any(|n| doc.selection.y + n.dy as i64 == row as i64)
                    || doc
                        .song
                        .columns
                        .values()
                        .any(|col| col.notes.contains_key(&row))
            }
        };
        let mut stroke = Self {
            button,
            enable,
            anchor: row,
            end: row,
            dirty_before: doc.song.dirty,
            rev: doc.song.rev,
            started: false,
        };
        stroke.apply(doc, row, row);
        Some(stroke)
    }

    pub fn sweep(&mut self, doc: &mut Document, row: u32) -> bool {
        // 切换文档、撤销或其他编辑不能并入上一笔。
        if doc.song.rev != self.rev || row >= doc.song.layer_count() {
            return false;
        }
        if row == self.end {
            return true;
        }
        if row < self.end && self.end <= self.anchor {
            self.apply(doc, row, self.end - 1);
        } else if row > self.end && self.end >= self.anchor {
            self.apply(doc, self.end + 1, row);
        } else {
            // 从拖动前的快照重算，保留范围外原有的独奏、静音和部分选区。
            if self.started {
                if !doc.history.retract_layer_stroke(&mut doc.song, &mut doc.selection) {
                    return false;
                }
                doc.song.dirty = self.dirty_before;
                self.rev = doc.song.rev;
                self.started = false;
            }
            self.apply(doc, row.min(self.anchor), row.max(self.anchor));
        }
        self.end = row;
        true
    }

    fn apply(&mut self, doc: &mut Document, lo: u32, hi: u32) {
        let action = match (self.button, self.enable) {
            (LayerButton::Mute, true) => crate::tr("Mute", "静音图层"),
            (LayerButton::Mute, false) => crate::tr("Unmute", "取消静音"),
            (LayerButton::Solo, true) => crate::tr("Solo", "独奏图层"),
            (LayerButton::Solo, false) => crate::tr("Unsolo", "取消独奏"),
            (LayerButton::Select, true) => crate::tr("Select notes", "选中图层音符"),
            (LayerButton::Select, false) => crate::tr("Deselect notes", "取消图层音符选择"),
        };
        let range = (lo.min(self.anchor), hi.max(self.anchor));
        let label = format!("{action} · {}", rows(range.0, range.1));
        match self.button {
            LayerButton::Mute | LayerButton::Solo => {
                let mode = match self.button {
                    LayerButton::Mute => LockMode::Locked,
                    _ => LockMode::Solo,
                };
                let mut tx = doc.begin(&label);
                tx.track_layers();
                let mut changed = false;
                for layer in &mut tx.song().layers[lo as usize..=hi as usize] {
                    if (layer.lock == mode) != self.enable {
                        layer.lock = if self.enable { mode } else { LockMode::Normal };
                        changed = true;
                    }
                }
                if !changed {
                    if self.started {
                        doc.history.describe_stroke(label, range);
                    }
                    return;
                }
                tx.song().dirty = true;
                tx.finish(self.started);
            }
            LayerButton::Select => {
                let mut tx = doc.begin(&label);
                tx.track_selection();
                if self.enable {
                    let end = tx.read_song().enda;
                    let notes = collect_rect(tx.read_song(), 0, lo, end, hi, false);
                    if notes.is_empty() {
                        if self.started {
                            doc.history.describe_stroke(label, range);
                        }
                        return;
                    }
                    tx.watch_notes(&notes);
                    for &(t, l, _) in &notes {
                        tx.song().remove(t, l);
                    }
                    tx.selection().merge_absolute(&notes);
                } else {
                    let notes = tx.selection().remove_rect(0, lo, u32::MAX, hi);
                    if notes.is_empty() {
                        if self.started {
                            doc.history.describe_stroke(label, range);
                        }
                        return;
                    }
                    tx.watch_notes(&notes);
                    for (t, l, n) in notes {
                        tx.song().set(t, l, n);
                    }
                }
                tx.finish(self.started);
            }
        }
        doc.history.describe_stroke(label, range);
        self.rev = doc.song.rev;
        self.started = true;
    }
}

/// 原版 `selection_change.gml` 的 `property` 参数（`macros.gml` 里 m_key/m_vel/m_pan/m_pit）：
/// 四种编辑模式各自要改的那一条属性。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SelProp {
    Key,
    Velocity,
    Panning,
    Pitch,
}

impl Document {
    pub fn new() -> Self {
        Self {
            song: Song::new(),
            selection: Selection::new(),
            history: History::default(),
            clipboard: Vec::new(),
            clipboard_text: String::new(),
        }
    }

    pub fn with_song(song: Song) -> Self {
        Self {
            song,
            ..Self::new()
        }
    }

    /// 「从没动过的空白标签」：载入文件 / 导入 MIDI 时优先复用这种格子，不再另开标签。
    ///
    /// 三条都要满足：没有音符、没落过盘（`filename` 为空）、撤销栈一条不剩。
    /// 护栏用撤销栈而不是 `song.dirty`：`dirty` 只被音符增删置真（`model.rs` 的
    /// `set` / `remove`），改 tempo、改图层、改歌曲信息那一类只进历史不置 `dirty`，
    /// 光看 `dirty` 会把「一个音符没敲但配好了层和速度」的格子当空白吞掉。
    pub fn is_untouched_blank(&self) -> bool {
        self.song.total_blocks == 0 && self.song.filename.is_none() && self.history.is_empty()
    }

    pub fn begin(&mut self, label: impl Into<String>) -> Tx<'_> {
        Tx {
            selection_before: self.selection.clone(),
            doc: self,
            label: label.into(),
            description: Description::Literal,
            keys: BTreeSet::new(),
            before: Vec::new(),
            layers_before: None,
            meta_before: None,
            track_sel: false,
        }
    }

    // ---------------------------------------------------------------- 音符

    pub fn place_note(&mut self, tick: u32, layer: u32, note: Note) {
        let mut tx = self.begin(crate::tr("Place note", "放置音符"));
        tx.description = Description::Cell;
        tx.watch(tick, layer);
        tx.song().set(tick, layer, note.clamped());
        tx.commit();
    }

    pub fn remove_note(&mut self, tick: u32, layer: u32) {
        if self.song.get(tick, layer).is_none() {
            return;
        }
        let mut tx = self.begin(crate::tr("Delete note", "删除音符"));
        tx.description = Description::Cell;
        tx.watch(tick, layer);
        tx.song().remove(tick, layer);
        tx.commit();
    }

    /// 点击已有音符：用当前画笔覆盖其属性。
    pub fn change_note(&mut self, tick: u32, layer: u32, note: Note) {
        let mut tx = self.begin(crate::tr("Modify note", "修改音符"));
        tx.description = Description::Cell;
        tx.watch(tick, layer);
        tx.song().set(tick, layer, note.clamped());
        tx.commit();
    }

    /// 事件乐器（速度变换 / 消音器）落格：pit 直接是 BPM / 起始层号，远超音符
    /// 微调的 ±1200，不能走 [`Note::clamped`]（原版 `add_block_manual` 就是直接赋值）。
    pub fn place_note_raw(&mut self, tick: u32, layer: u32, note: Note) {
        let mut tx = self.begin(crate::tr("Place note", "放置音符"));
        tx.description = Description::Cell;
        tx.watch(tick, layer);
        tx.song().set(tick, layer, note);
        tx.commit();
    }

    /// 同 [`Self::place_note_raw`]：覆盖已有事件乐器的属性，历史标签用「修改音符」。
    pub fn change_note_raw(&mut self, tick: u32, layer: u32, note: Note) {
        let mut tx = self.begin(crate::tr("Modify note", "修改音符"));
        tx.description = Description::Cell;
        tx.watch(tick, layer);
        tx.song().set(tick, layer, note);
        tx.commit();
    }

    /// 编辑窗口「确定」（原版 `h_changeblock`）：速度变换只改 pit，
    /// key / 力度 / 声像保持原样。
    pub fn set_event_tempo(&mut self, tick: u32, layer: u32, bpm: i64) {
        let mut tx = self.begin(format!(
            "{} · {bpm} BPM",
            crate::tr("Tempo change", "修改变速器")
        ));
        tx.watch(tick, layer);
        if let Some(mut note) = tx.song().get(tick, layer) {
            note.pitch = bpm as i16;
            tx.song().set(tick, layer, note);
        }
        tx.commit();
    }

    /// 编辑窗口「确定」：消音器写起始层（pit）和终止层（pan+vel 短编码）。
    pub fn set_event_stopper(&mut self, tick: u32, layer: u32, start: i64, until: u64) {
        let mut tx = self.begin(format!(
            "{} · {start}–{until}",
            crate::tr("Set stopper", "设置消音范围")
        ));
        tx.watch(tick, layer);
        if let Some(mut note) = tx.song().get(tick, layer) {
            note.pitch = start as i16;
            let (pan, vel) = short_to_panning_velocity(until as u32);
            note.panning = pan;
            note.velocity = vel;
            tx.song().set(tick, layer, note);
        }
        tx.commit();
    }

    pub fn clear_all_notes(&mut self) {
        if self.song.total_blocks == 0 {
            return;
        }
        let mut tx = self.begin(crate::tr("Clear all notes", "清空所有音符"));
        let all: Vec<_> = tx.read_song().iter_notes().collect();
        tx.watch_notes(&all);
        for (t, l, _) in all {
            tx.song().remove(t, l);
        }
        tx.commit();
    }

    // ---------------------------------------------------------------- 浮动选区

    /// 把浮动选区落回歌曲（目标格原有音符会被覆盖）。
    pub fn place_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        let mut tx = self.begin(count(
            crate::tr("Deselect", "取消选择"),
            self.selection.len(),
        ));
        tx.track_selection();
        place_selection_in_tx(&mut tx);
        tx.commit();
    }

    pub fn deselect(&mut self) {
        self.place_selection();
    }

    /// 矩形框选。`copy = true` 时只复制不摘出（Alt 框选）。
    /// `additive = true` 时合并进已有选区（Ctrl 加选）。
    pub fn select_rect(
        &mut self,
        x0: u32,
        y0: u32,
        x1: u32,
        y1: u32,
        copy: bool,
        additive: bool,
        include_locked: bool,
    ) {
        let (ax, ay, bx, by) = (
            x0.min(x1),
            y0.min(y1),
            x0.max(x1).min(self.song.enda),
            y0.max(y1).min(
                self.song
                    .endb
                    .max(self.song.layer_count().saturating_sub(1)),
            ),
        );
        if ax > bx || ay > by {
            return;
        }
        let mut tx = self.begin(String::new());
        tx.track_selection();

        // 非加选时，先把旧浮动选区落回歌曲，保证新框选的坐标是对的。
        // 顺序与原版一致：selection_place() 之后再扫描矩形。
        if !additive && !tx.read_selection().is_empty() {
            place_selection_in_tx(&mut tx);
        }
        tx.watch_rect_existing(ax, ay, bx, by);
        let collected = collect_rect(tx.read_song(), ax, ay, bx, by, include_locked);

        if collected.is_empty() {
            tx.label = count(crate::tr("Deselect", "取消选择"), tx.selection_before.len());
            // 空矩形：仅落定已有选区（等价「取消选择」），仍要提交事务。
            tx.commit();
            return;
        }

        if !copy {
            for (t, l, _) in &collected {
                tx.song().remove(*t, *l);
            }
        }
        let action = if copy {
            crate::tr("Copy selection", "复制框选音符")
        } else if additive {
            crate::tr("Extend selection", "追加选择")
        } else if include_locked
            && ax == 0
            && ay == 0
            && bx >= tx.read_song().enda
            && by >= tx.read_song().endb
        {
            crate::tr("Select all", "全选音符")
        } else {
            crate::tr("Select notes", "框选音符")
        };
        tx.label = count(action, collected.len());
        tx.selection().merge_absolute(&collected);
        tx.commit();
    }

    pub fn select_all(&mut self) {
        if self.song.total_blocks == 0 {
            return;
        }
        let enda = self.song.enda;
        let endb = self.song.endb;
        self.select_rect(0, 0, enda, endb, false, false, true);
    }

    /// 按乐器选择全部音符。`invert = true` 对应原版的「选择除该乐器之外的全部」。
    /// 语义与 select_rect 一致：选中即摘出为浮动选区。
    pub fn select_by_instrument(&mut self, instrument: u8, invert: bool) {
        let action = if invert {
            crate::tr("Select all but this instrument", "选择除该乐器")
        } else {
            crate::tr("Select by instrument", "按乐器选择")
        };
        self.select_where(
            &format!("{action} · {}", self.song.instrument_name(instrument)),
            |n| (n.instrument == instrument) != invert,
        );
    }

    /// 原版 `select_outside(lower, higher)`：把 Minecraft 两个八度之外
    /// （`key < 33` 算过低、`key > 57` 算过高）的音符摘成浮动选区。
    /// 兼容性窗口「选择过低的音符 / 选择过高的音符」两个按钮走的就是它。
    pub fn select_outside(&mut self, lower: bool, higher: bool) {
        self.select_where(
            match (lower, higher) {
                (true, false) => crate::tr("Select low notes", "选择过低音符"),
                (false, true) => crate::tr("Select high notes", "选择过高音符"),
                _ => crate::tr("Select notes outside range", "选择范围外的音符"),
            },
            |n| (lower && n.key < MC_KEY_MIN) || (higher && n.key > MC_KEY_MAX),
        );
    }

    /// 原版 `select_custom()`：把用了自定义音色的音符摘成浮动选区。
    pub fn select_custom(&mut self) {
        self.select_where(
            crate::tr("Select custom-instrument notes", "选择自定义音色的音符"),
            |n| n.instrument >= FIRST_CUSTOM_INDEX,
        );
    }

    /// 原版 `select_by_instrument` / `select_outside` / `select_custom` 的共同骨架：
    /// 先把旧选区落回歌曲，再把整首歌里满足条件的那批音符摘出来。
    fn select_where(&mut self, label: &str, keep_if: impl Fn(&Note) -> bool) {
        let mut tx = self.begin(label);
        tx.track_selection();
        if !tx.read_selection().is_empty() {
            place_selection_in_tx(&mut tx);
        }
        let keep: Vec<(u32, u32, Note)> = tx
            .read_song()
            .iter_notes()
            .filter(|(_, _, n)| keep_if(n))
            .collect();
        if keep.is_empty() {
            tx.commit();
            return;
        }
        tx.watch_notes(&keep);
        for (t, l, _) in &keep {
            tx.song().remove(*t, *l);
        }
        tx.label = count(label, keep.len());
        tx.selection().merge_absolute(&keep);
        tx.commit();
    }

    /// 原版 `selection_transpose()`：把浮动选区里超出两个八度的音符按 ±12 折回
    /// `33..57`，返回改了多少个（原版把这个数字报在「notes were edited.」里）。
    /// 选区为空时原版 `if (selected = 0) return 0` 直接退出、连提示都不弹，这里用
    /// `None` 表示同一件事。调用方负责前面的 `select_all` 和后面的落回，
    /// 历史记录才和原版一样分成「选择」+「更改选择」两步。
    pub fn fold_keys_to_minecraft(&mut self) -> Option<usize> {
        if self.selection.is_empty() {
            return None;
        }
        let mut changed = 0usize;
        let mut tx = self.begin(crate::tr("Convert notes", "转换音符"));
        tx.track_selection();
        tx.selection().change_all(|n| {
            let out_of_range = n.key < MC_KEY_MIN || n.key > MC_KEY_MAX;
            while n.key < MC_KEY_MIN {
                n.key += 12;
            }
            while n.key > MC_KEY_MAX {
                n.key -= 12;
            }
            if out_of_range {
                changed += 1;
            }
        });
        tx.commit();
        Some(changed)
    }

    pub fn select_invert(&mut self) {
        let old_abs: BTreeSet<(i64, i64)> = self
            .selection
            .notes
            .iter()
            .map(|n| {
                (
                    self.selection.x + n.dx as i64,
                    self.selection.y + n.dy as i64,
                )
            })
            .collect();
        let mut tx = self.begin(crate::tr("Invert selection", "反选"));
        tx.track_selection();
        // 先把旧选区落回，再重新摘出「不在旧集合」的音符。
        if !tx.read_selection().is_empty() {
            place_selection_in_tx(&mut tx);
        }
        let all: Vec<(u32, u32, Note)> = tx.read_song().iter_notes().collect();
        let keep: Vec<(u32, u32, Note)> = all
            .iter()
            .copied()
            .filter(|(t, l, _)| !old_abs.contains(&(*t as i64, *l as i64)))
            .collect();
        tx.watch_notes(&keep);
        for (t, l, _) in &keep {
            tx.song().remove(*t, *l);
        }
        *tx.selection() = Selection::from_absolute(0, 0, &keep);
        tx.commit();
    }

    pub fn delete_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        self.remove_selection(crate::tr("Delete notes", "删除音符"));
    }

    fn remove_selection(&mut self, action: &str) {
        let mut tx = self.begin(count(action, self.selection.len()));
        tx.track_selection();
        *tx.selection() = Selection::new();
        tx.commit();
    }

    /// 拖拽过程中调用：只移动浮动层，不写历史。
    pub fn set_selection_origin(&mut self, x: i64, y: i64) {
        self.selection.set_origin(x, y);
    }

    /// 松开鼠标时调用：把拖拽前/后的选区状态记成一条历史。
    pub fn commit_selection_move(&mut self, before: SelectionSnapshot) {
        self.selection.clamp_origin();
        let after = self.selection.clone();
        let copied = before.notes.first().is_some_and(|n| {
            let t = before.x + n.dx as i64;
            let l = before.y + n.dy as i64;
            t >= 0 && l >= 0 && self.song.get(t as u32, l as u32) == Some(n.note)
        });
        let mut tx = self.begin(crate::history_labels::movement(&before, &after, copied));
        tx.track_selection();
        // 覆盖事务捕获的 before（begin 时捕获的是当前值）。
        tx.selection_before = before;
        *tx.selection() = after;
        tx.commit();
    }

    /// 从选区中减去一个矩形，被减掉的音符写回歌曲。
    pub fn selection_remove_rect(&mut self, x0: u32, y0: u32, x1: u32, y1: u32) {
        if self.selection.is_empty() {
            return;
        }
        let mut tx = self.begin(crate::tr("Compress selection", "减少选区"));
        tx.track_selection();
        let (ax, ay, bx, by) = (x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1));
        let removed = tx.selection().remove_rect(ax, ay, bx, by);
        tx.label = count(crate::tr("Deselect notes", "移出选区"), removed.len());
        for (t, l, _) in &removed {
            tx.watch(*t, *l);
        }
        for (t, l, n) in removed {
            tx.song().set(t, l, n);
        }
        tx.commit();
    }

    // ---------------------------------------------------------------- 剪贴板

    pub fn copy_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        self.clipboard = self.selection.notes.clone();
        self.clipboard_text = self.selection.encode_rle();
    }

    pub fn cut_selection(&mut self) {
        if self.selection.is_empty() {
            return;
        }
        self.copy_selection();
        self.remove_selection(crate::tr("Cut notes", "剪切音符"));
    }

    /// 粘贴到 `(x, y)`：先落定旧选区，再生成一个新的浮动选区。
    pub fn paste(&mut self, x: i64, y: i64) {
        let mut items = self.clipboard.clone();
        let Some(first) = items.first() else { return };
        // 减选和外部剪贴板可能留有前导空行、空列。两轴的最小值可来自不同音符。
        let (left, top) = items.iter().fold((first.dx, first.dy), |(x, y), n| {
            (x.min(n.dx), y.min(n.dy))
        });
        for n in &mut items {
            n.dx -= left;
            n.dy -= top;
        }
        let mut tx = self.begin(count(crate::tr("Paste notes", "粘贴音符"), items.len()));
        tx.track_selection();
        place_selection_in_tx(&mut tx);

        // 目标格原有音符会被新选区覆盖：先监视再移除。
        for n in &items {
            let ax = (x + n.dx as i64).max(0) as u32;
            let ay = (y + n.dy as i64).max(0) as u32;
            tx.watch(ax, ay);
        }
        for n in &items {
            let ax = (x + n.dx as i64).max(0) as u32;
            let ay = (y + n.dy as i64).max(0) as u32;
            tx.song().remove(ax, ay);
        }
        let mut sel = Selection {
            x,
            y,
            notes: items,
            ..Default::default()
        };
        sel.recalc_size();
        sel.clamp_origin();
        *tx.selection() = sel;
        tx.commit();
    }

    /// 从 OpenNBS 文本粘贴（跨程序互通）。
    pub fn paste_text(&mut self, code: &str, x: i64, y: i64) {
        let decoded = Selection::decode_rle(code);
        if decoded.is_empty() {
            return;
        }
        self.clipboard = decoded.notes;
        self.clipboard_text = code.to_string();
        self.paste(x, y);
    }

    // ---------------------------------------------------------------- 批量属性

    /// 对浮动选区批量修改属性，等价于原版 `selection_change` 系。空选区直接忽略、
    /// 不进历史 —— 原版 `selection_change.gml:8` 一句 `if (selected = 0) return 0`，
    /// 所有批量属性入口（宏 / 批量窗口 / 模式操作）共用这一条闸门。
    pub fn batch_change(&mut self, label: impl Into<String>, mut f: impl FnMut(&mut Note)) {
        let label = label.into();
        if self.selection.is_empty() {
            return;
        }
        let mut tx = self.begin(label);
        tx.track_selection();
        tx.description = Description::Batch;
        tx.selection().change_all(|n| f(n));
        tx.commit();
    }

    /// 原版 `selection_change(property, amount, add)`（`selection_change.gml:11-55`）：
    /// 逐条把选区里的某个属性「加上 amount」或「直接设成 amount」。
    /// 关键是**算出界的那条保持原值**：源码是 `if (val >= 0 && val <= 87)` 才写回，
    /// 不是夹到边界 —— 一支 95 音量的音符按「+10」之后还是 95，不是 100。
    /// 整批只进一次历史（原版末尾一句 `history_set`），空选区由 `batch_change` 挡住。
    pub fn selection_change(&mut self, prop: SelProp, amount: i32, add: bool) {
        let label = match prop {
            SelProp::Key => crate::tr("Change key", "改音高"),
            SelProp::Velocity => crate::tr("Change velocity", "改力度"),
            SelProp::Panning => crate::tr("Change panning", "改声像"),
            SelProp::Pitch => crate::tr("Change pitch", "改微调"),
        };
        let pit = crate::model::PIT_MAX as i32;
        self.batch_change(label, |n| {
            let (cur, min, max) = match prop {
                SelProp::Key => (n.key as i32, 0, crate::model::KEY_MAX as i32),
                SelProp::Velocity => (n.velocity as i32, 0, crate::model::VEL_MAX as i32),
                SelProp::Panning => (n.panning as i32, 0, crate::model::PAN_MAX as i32),
                SelProp::Pitch => (n.pitch as i32, -pit, pit),
            };
            let next = if add { cur + amount } else { amount };
            if next < min || next > max {
                return;
            }
            match prop {
                SelProp::Key => n.key = next as u8,
                SelProp::Velocity => n.velocity = next as u8,
                SelProp::Panning => n.panning = next as u8,
                SelProp::Pitch => n.pitch = next as i16,
            }
        });
    }

    pub fn transpose(&mut self, semitones: i32) {
        self.batch_change(crate::tr("Transpose", "移调"), |n| {
            n.key = (n.key as i32 + semitones).clamp(0, 87) as u8;
        });
    }

    pub fn set_instrument_all(&mut self, instrument: u8) {
        self.batch_change(crate::tr("Change instrument", "更改音色"), |n| {
            n.instrument = instrument
        });
    }

    // ---------------------------------------------------------------- 图层

    pub fn insert_layer(&mut self, at: u32) {
        let at = at.min(self.song.layers.len() as u32);
        let mut tx = self.begin(format!(
            "{} · {}",
            crate::tr("Add layer", "添加图层"),
            rows(at, at)
        ));
        tx.track_layers();
        remap_layers(&mut tx, at, |l| Some(l + 1));
        tx.song().layers.insert(at as usize, Layer::default());
        tx.commit();
    }

    pub fn append_layer(&mut self) {
        let at = self.song.layers.len() as u32;
        self.insert_layer(at);
    }

    pub fn remove_layer(&mut self, at: u32) {
        if self.song.layers.len() <= 1 || at as usize >= self.song.layers.len() {
            return;
        }
        let mut tx = self.begin(format!(
            "{} · {}",
            crate::tr("Delete layer", "删除图层"),
            rows(at, at)
        ));
        tx.track_layers();
        // 先把浮动选区落定，避免层号变化后选区错位。
        place_selection_in_tx(&mut tx);
        tx.track_selection();
        remap_layers(&mut tx, at, |l| if l == at { None } else { Some(l - 1) });
        tx.song().layers.remove(at as usize);
        tx.commit();
    }

    pub fn swap_layers(&mut self, a: u32, b: u32) {
        if a == b || a as usize >= self.song.layers.len() || b as usize >= self.song.layers.len() {
            return;
        }
        let from = a.min(b);
        let mut tx = self.begin(format!(
            "{} · {} ↔ {}",
            crate::tr("Swap layers", "交换图层"),
            a + 1,
            b + 1
        ));
        tx.track_layers();
        remap_layers(&mut tx, from, |l| {
            if l == a {
                Some(b)
            } else if l == b {
                Some(a)
            } else {
                Some(l)
            }
        });
        tx.song().layers.swap(a as usize, b as usize);
        tx.commit();
    }

    /// 把 `from` 层整体挪到 `to` 位，中间的层顺延；一条事务 = 一次撤销。
    /// 和 `swap_layers`（界面上移/下移一格）不是一回事：那只是两层互换，
    /// 这里是「删一层再插一层」合成一次，所以层号映射要按方向分开算。
    pub fn move_layer(&mut self, from: u32, to: u32) {
        let len = self.song.layers.len() as u32;
        if from == to || from >= len || to >= len {
            return;
        }
        let lo = from.min(to);
        let mut tx = self.begin(format!(
            "{} · {} → {}",
            crate::tr("Move layer", "移动图层"),
            from + 1,
            to + 1
        ));
        tx.track_layers();
        // 先落定浮动选区：层号一顺延，还挂在选区里的音符会对不上原来的层。
        place_selection_in_tx(&mut tx);
        tx.track_selection();
        remap_layers(&mut tx, lo, |l| {
            if l == from {
                Some(to)
            } else if from > to {
                // 上移：夹在 to..from 之间的层各往下让一格。
                if l >= lo && l < from {
                    Some(l + 1)
                } else {
                    Some(l)
                }
            } else if l > from && l <= to {
                // 下移：夹在 from..=to 之间的层各往上让一格。
                Some(l - 1)
            } else {
                Some(l)
            }
        });
        let layer = tx.song().layers.remove(from as usize);
        tx.song().layers.insert(to as usize, layer);
        tx.commit();
    }

    pub fn set_layer(&mut self, index: u32, f: impl Fn(&mut Layer)) {
        if index as usize >= self.song.layers.len() {
            return;
        }
        let mut tx = self.begin(crate::tr("Modify layer", "修改图层"));
        tx.description = Description::Layer;
        tx.track_layers();
        if let Some(layer) = tx.song().layers.get_mut(index as usize) {
            f(layer);
        }
        tx.commit();
    }

    // ---------------------------------------------------------------- 元数据

    pub fn edit_meta(&mut self, label: impl Into<String>, f: impl Fn(&mut SongMeta)) {
        let mut tx = self.begin(label);
        tx.track_meta();
        f(&mut tx.song().meta);
        tx.commit();
    }

    /// 原版「循环结束刻」：`.nbs` 里没有 loop_end 字段，循环终点就是歌曲长度，
    /// 所以把结尾延长到 `loop_end` 靠的是在 (loop_end-1, 0) 放一个 0 音量音符
    /// （原版 `add_block(loopend - 1, 0, instrument_list[| 0], 45, 0, 100, 0)`）。
    /// 只延长、不缩短：缩短需要先删掉结尾音符，原版同样不允许。
    pub fn extend_loop_end(&mut self, loop_end: u32) {
        if loop_end == 0 || self.song.song_length() >= loop_end {
            return;
        }
        let tick = loop_end - 1;
        let mut tx = self.begin(crate::tr("Extend loop end", "延长循环结尾"));
        tx.watch(tick, 0);
        tx.song().set(
            tick,
            0,
            Note {
                instrument: 0,
                key: 45,
                velocity: 0,
                panning: 100,
                pitch: 0,
            },
        );
        tx.commit();
    }

    // ---------------------------------------------------------------- 历史

    pub fn undo(&mut self) -> bool {
        self.history.undo(&mut self.song, &mut self.selection)
    }

    pub fn redo(&mut self) -> bool {
        self.history.redo(&mut self.song, &mut self.selection)
    }

    /// 跳到「前 `target` 条已应用」的状态（口径同 `History::cursor`），见
    /// [`History::jump_to`](crate::history::History::jump_to)。
    /// 返回最后一次实际应用的条目下标，已经在位或越界时返回 `None`。
    pub fn jump_history(&mut self, target: usize) -> Option<usize> {
        self.history
            .jump_to(target, &mut self.song, &mut self.selection)
    }

    pub fn replace_song(&mut self, song: Song) {
        // rev 只增不减，且换歌也要推进它（在旧值上 +1，而不是沿用载入值）：两首新载入的
        // 歌都带 rev=0，沿用就会撞在同一个数上，凡是拿 rev 当缓存键的下游（右上角兼容
        // 徽标、特效时间轴、导出方块表、MCP 的 expect_rev）都会把上一首的结论留给下一首
        // ——特效那条最显眼：开机烘的是演示曲，开档后于是一直在画演示曲的音符。
        let next = self.song.rev.saturating_add(1);
        self.song = song;
        self.song.rev = next;
        self.selection = Selection::new();
        self.history.clear();
    }
}

/// 事务内落定浮动选区。
fn place_selection_in_tx(tx: &mut Tx<'_>) {
    let sel = tx.read_selection().clone();
    if sel.is_empty() {
        return;
    }
    for n in &sel.notes {
        let ax = (sel.x + n.dx as i64).max(0) as u32;
        let ay = (sel.y + n.dy as i64).max(0) as u32;
        tx.watch(ax, ay);
    }
    for n in &sel.notes {
        let ax = (sel.x + n.dx as i64).max(0) as u32;
        let ay = (sel.y + n.dy as i64).max(0) as u32;
        tx.song().set(ax, ay, n.note);
    }
    *tx.selection() = Selection::new();
}

/// 把 `l >= from` 的音符按 `map` 重新映射到新层号；None 表示丢弃。
fn remap_layers(tx: &mut Tx<'_>, from: u32, map: impl Fn(u32) -> Option<u32>) {
    let all: Vec<(u32, u32, Note)> = tx
        .read_song()
        .iter_notes()
        .filter(|(_, l, _)| *l >= from)
        .collect();
    tx.watch_notes(&all);
    for (t, l, _) in &all {
        if let Some(nl) = map(*l) {
            tx.watch(*t, nl);
        }
    }
    let mut moved = Vec::with_capacity(all.len());
    for (t, l, n) in all {
        tx.song().remove(t, l);
        if let Some(nl) = map(l) {
            moved.push((t, nl, n));
        }
    }
    for (t, l, n) in moved {
        tx.song().set(t, l, n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extend_loop_end_adds_one_silent_note_like_original() {
        let mut doc = Document::new();
        doc.place_note(3, 0, Note::new(0, 45));
        assert_eq!(doc.song.song_length(), 4);
        doc.extend_loop_end(10);
        assert_eq!(doc.song.song_length(), 10);
        assert_eq!(
            doc.song.get(9, 0),
            Some(Note {
                instrument: 0,
                key: 45,
                velocity: 0,
                panning: 100,
                pitch: 0
            })
        );
        // 不缩短、不重复加：与原版 median(enda + 1, …) 的单向语义一致。
        doc.extend_loop_end(6);
        assert_eq!(doc.song.song_length(), 10);
        doc.extend_loop_end(10);
        assert_eq!(doc.song.total_blocks, 2);
        assert!(doc.undo(), "延长结尾应是一条可撤销的历史");
        assert_eq!(doc.song.song_length(), 4);
    }

    #[test]
    fn floating_selection_roundtrip() {
        let mut doc = Document::new();
        doc.place_note(5, 0, Note::new(0, 45));
        doc.place_note(6, 0, Note::new(0, 47));
        doc.select_rect(5, 0, 6, 0, false, false, false);
        assert_eq!(doc.selection.len(), 2);
        assert_eq!(doc.song.total_blocks, 0, "选中后音符应从歌曲摘出");
        doc.set_selection_origin(10, 0);
        doc.commit_selection_move(Selection::from_absolute(
            5,
            0,
            &[(5, 0, Note::new(0, 45)), (6, 0, Note::new(0, 47))],
        ));
        doc.place_selection();
        assert_eq!(doc.song.get(10, 0), Some(Note::new(0, 45)));
        assert_eq!(doc.song.get(11, 0), Some(Note::new(0, 47)));
    }

    #[test]
    fn paste_anchors_sparse_notes_after_removing_the_original_corner() {
        let mut doc = Document::new();
        doc.place_note(0, 0, Note::new(0, 40));
        doc.place_note(2, 4, Note::new(0, 42));
        doc.place_note(11, 1, Note::new(0, 43));
        doc.select_all();
        doc.selection_remove_rect(0, 0, 0, 0);
        doc.copy_selection();
        let text = doc.clipboard_text.clone();
        doc.paste(50, 8);
        assert_eq!(doc.selection.bounds(), Some((50, 8, 59, 11)));
        assert!(doc.selection.contains(50, 11) && doc.selection.contains(59, 8));
        assert!(!doc.selection.contains(50, 8));
        doc.paste_text(&text, 70, 12);
        assert_eq!(doc.selection.bounds(), Some((70, 12, 79, 15)));
        assert!(doc.selection.contains(70, 15) && doc.selection.contains(79, 12));
    }

    #[test]
    fn copy_paste_does_not_destroy_original() {
        let mut doc = Document::new();
        doc.place_note(2, 0, Note::new(0, 45));
        doc.select_rect(2, 0, 2, 0, true, false, false);
        doc.copy_selection();
        doc.place_selection();
        doc.paste(20, 0);
        doc.place_selection();
        assert_eq!(doc.song.get(2, 0), Some(Note::new(0, 45)));
        assert_eq!(doc.song.get(20, 0), Some(Note::new(0, 45)));
    }

    #[test]
    fn insert_layer_shifts_blocks_and_undo_restores() {
        let mut doc = Document::new();
        doc.place_note(3, 0, Note::new(0, 45));
        doc.place_note(3, 1, Note::new(1, 40));
        doc.insert_layer(0);
        assert_eq!(doc.song.get(3, 1), Some(Note::new(0, 45)));
        assert_eq!(doc.song.get(3, 2), Some(Note::new(1, 40)));
        assert_eq!(doc.song.layers.len(), 2);
        assert!(doc.undo());
        assert_eq!(doc.song.get(3, 0), Some(Note::new(0, 45)));
        assert_eq!(doc.song.get(3, 1), Some(Note::new(1, 40)));
        assert_eq!(doc.song.layers.len(), 1);
    }

    /// `move_layer` 的下移方向：夹在中间的层各让一格，音符跟着层号走。
    #[test]
    fn move_layer_down_shifts_range_and_carries_notes() {
        let mut doc = Document::new();
        doc.append_layer();
        doc.append_layer();
        doc.place_note(3, 0, Note::new(0, 45));
        doc.place_note(3, 1, Note::new(1, 40));
        doc.place_note(3, 2, Note::new(2, 38));
        let before = doc.history.len();
        doc.move_layer(0, 2);
        // 一次调用 = 一条历史：层表变更和整列音符搬移不能拆成两笔。
        assert_eq!(doc.history.len(), before + 1);
        assert_eq!(doc.song.get(3, 2), Some(Note::new(0, 45)));
        assert_eq!(doc.song.get(3, 0), Some(Note::new(1, 40)));
        assert_eq!(doc.song.get(3, 1), Some(Note::new(2, 38)));
        assert!(doc.undo());
        assert_eq!(doc.song.get(3, 0), Some(Note::new(0, 45)));
        assert_eq!(doc.song.get(3, 1), Some(Note::new(1, 40)));
        assert_eq!(doc.song.get(3, 2), Some(Note::new(2, 38)));
    }

    /// 上移方向 + 浮动选区：选区里的音符不在网格上，必须先把它们落回原层再搬，
    /// 否则层号一顺延，那枚音符会掉在错的层里。
    #[test]
    fn move_layer_up_places_floating_selection_first() {
        let mut doc = Document::new();
        doc.append_layer();
        doc.append_layer();
        doc.place_note(3, 0, Note::new(0, 45));
        doc.place_note(3, 2, Note::new(2, 38));
        // 选中即摘出：这一刻 (3,2) 在歌曲里是空的。
        doc.select_rect(3, 2, 3, 2, false, false, false);
        assert_eq!(doc.song.get(3, 2), None);
        doc.move_layer(2, 0);
        assert!(doc.selection.is_empty(), "落定后选区清空");
        assert_eq!(doc.song.get(3, 0), Some(Note::new(2, 38)));
        assert_eq!(doc.song.get(3, 1), Some(Note::new(0, 45)));
        assert_eq!(doc.song.get(3, 2), None);
    }

    #[test]
    fn move_layer_noop_does_not_touch_history() {
        let mut doc = Document::new();
        doc.append_layer();
        let before = doc.history.len();
        doc.move_layer(1, 1);
        doc.move_layer(0, 9);
        doc.move_layer(9, 0);
        assert_eq!(
            doc.history.len(),
            before,
            "原地不动和越界都不该留一条空历史"
        );
        assert_eq!(doc.song.layers.len(), 2);
    }

    #[test]
    fn batch_change_is_one_history_entry() {
        let mut doc = Document::new();
        for i in 0..50u32 {
            doc.place_note(i, 0, Note::new(0, 45));
        }
        doc.select_rect(0, 0, 49, 0, false, false, false);
        let before = doc.history.len();
        doc.batch_change("升八度", |n| n.key += 12);
        assert_eq!(doc.history.len(), before + 1);
        assert_eq!(doc.selection.at(0, 0).unwrap().key, 57);
    }

    /// 用户要求 #120a：`selection_change` 的出界语义是「保原值」而不是夹到边界
    /// （原版 `selection_change.gml:22` 的 `if (val >= 0 && val <= 100)` 才写回）。
    #[test]
    fn selection_change_keeps_out_of_range_notes() {
        let mut doc = Document::new();
        let mut hot = Note::new(0, 48);
        hot.velocity = 95;
        let mut cool = Note::new(0, 50);
        cool.velocity = 50;
        doc.place_note(0, 0, hot);
        doc.place_note(1, 0, cool);
        doc.select_rect(0, 0, 1, 0, false, false, false);
        let before = doc.history.len();
        doc.selection_change(SelProp::Velocity, 10, true);
        assert_eq!(
            doc.selection.at(0, 0).unwrap().velocity,
            95,
            "95 + 10 出界，原版保持 95 而不是夹成 100"
        );
        assert_eq!(doc.selection.at(1, 0).unwrap().velocity, 60);
        assert_eq!(doc.history.len(), before + 1, "整批改动只进一次历史");
        // add = false 是「直接设成」：界内照改，出界同样保原值。
        doc.selection_change(SelProp::Velocity, 30, false);
        assert_eq!(doc.selection.at(0, 0).unwrap().velocity, 30);
        assert_eq!(doc.selection.at(1, 0).unwrap().velocity, 30);
        doc.selection_change(SelProp::Velocity, 250, false);
        assert_eq!(
            doc.selection.at(0, 0).unwrap().velocity,
            30,
            "250 超出 100 上限，两条都不该动"
        );
        // 微调的界是 ±1200：越下界也一样保原值。
        doc.selection_change(SelProp::Pitch, -1195, true);
        assert_eq!(doc.selection.at(0, 0).unwrap().pitch, -1195);
        doc.selection_change(SelProp::Pitch, -20, true);
        assert_eq!(
            doc.selection.at(0, 0).unwrap().pitch,
            -1195,
            "-1215 越下界，该保持不动"
        );
        // 空选区不进历史（与批量入口同一道闸）。
        doc.deselect();
        let n = doc.history.len();
        doc.selection_change(SelProp::Velocity, 10, true);
        assert_eq!(doc.history.len(), n, "空选区不该留下一步记录");
    }

    /// 原版 `selection_change.gml:8`：`if (selected = 0) return 0`。空选区时
    /// 批量属性操作必须完全无效 —— 不改音符、不进历史。旧行为「无选区就对
    /// 全曲生效」是原版没有的增强，Ctrl+G 空选区会把整首歌力度清成 100。
    #[test]
    fn batch_change_without_selection_is_a_noop() {
        let mut doc = Document::new();
        doc.place_note(0, 0, Note::new(0, 45));
        let before = doc.history.len();
        doc.batch_change("批量设置力度", |n| n.velocity = 30);
        doc.transpose(12);
        doc.set_instrument_all(3);
        assert_eq!(doc.history.len(), before);
        let n = doc.song.get(0, 0).unwrap();
        assert_eq!(n.velocity, 100);
        assert_eq!(n.key, 45);
        assert_eq!(n.instrument, 0);
    }

    /// 兼容性窗口那三个按钮的后半截：`select_outside` / `select_custom` 摘音符，
    /// `selection_transpose` 折音高并报数。判据全部来自原版 GML。
    #[test]
    fn compat_select_and_transpose_follow_original() {
        let mut doc = Document::new();
        doc.place_note(0, 0, Note::new(0, 21)); // 低了一个八度
        doc.place_note(1, 0, Note::new(0, 45)); // 范围内
        doc.place_note(2, 0, Note::new(0, 70)); // 高出一个八度多

        assert_eq!(
            doc.fold_keys_to_minecraft(),
            None,
            "空选区时原版直接 return，连提示都不弹"
        );

        // select_outside(true, false)：只摘 key < 33。
        doc.select_outside(true, false);
        assert_eq!(doc.selection.len(), 1);
        assert_eq!(doc.song.get(0, 0), None);
        assert_eq!(doc.song.total_blocks, 2);
        doc.place_selection();
        assert_eq!(doc.song.get(0, 0).unwrap().key, 21);

        // select_outside(false, true)：只摘 key > 57。
        doc.select_outside(false, true);
        assert_eq!(doc.selection.len(), 1);
        assert_eq!(doc.song.get(2, 0), None);
        doc.place_selection();

        // select_custom()：判据是 ins.user，也就是 instrument >= 20。
        doc.place_note(3, 0, Note::new(FIRST_CUSTOM_INDEX, 45));
        doc.select_custom();
        assert_eq!(doc.selection.len(), 1);
        assert_eq!(doc.song.total_blocks, 3);
        doc.place_selection();

        // selection_transpose()：±12 折回 33..57，21 → 33、70 → 58 → 46，报 2 个。
        doc.select_all();
        assert_eq!(doc.fold_keys_to_minecraft(), Some(2));
        doc.place_selection();
        assert_eq!(doc.song.get(0, 0).unwrap().key, 33);
        assert_eq!(doc.song.get(1, 0).unwrap().key, 45);
        assert_eq!(doc.song.get(2, 0).unwrap().key, 46);
    }

    /// 换歌 = 内容变了：`rev` 必须递增，否则按 rev 缓存的东西（特效时间轴）会留着上一首。
    /// 解析出来的曲子 rev 恒为 0，这里不递增就撞车。
    #[test]
    fn replacing_the_song_moves_rev() {
        let mut doc = Document::new();
        assert_eq!(doc.song.rev, 0);
        let mut loaded = Song::new();
        loaded.set(2, 0, Note::new(3, 50));
        loaded.recalculate();
        doc.replace_song(loaded);
        assert_eq!(doc.song.rev, 1, "开档后要和开档前区分得开");
        doc.replace_song(Song::new());
        assert_eq!(doc.song.rev, 2, "连续换歌每首都得是自己的版本号");
        doc.place_note(0, 0, Note::new(0, 45));
        assert_eq!(doc.song.rev, 3, "换歌之后照常继续递增");
    }
}
