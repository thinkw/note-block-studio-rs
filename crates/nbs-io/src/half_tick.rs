//! 自家 20Hz 七区直轨：恒定 91 列、31 根组列，一根组列管三格音槽，
//! 两条 10Hz 排（y=2 收偶数 game tick、y=6 收奇数）共用同一条 z=5 输入总线。
//!
//! 空间感用「一颗音符盒离听者多远」近似：音量 `100·(48−d)/48`，声道
//! `−100·rel/√(rel²+16)`；听者脚位 y=3、耳位 4.6、正中立在 x=45。七个区只是组列的
//! 分组，区界放中继器并给该区一个 0..3 格的延迟——外侧区信号要穿过更多区界中继器，
//! 所以自己不用再加延迟，中央区反而要挪后三格。
//!
//! 坐标沿用用户游戏内改好的那版 index 系：粘贴时 x 轴与文件相反，而 `facing` 是绝对
//! 世界方向、不会被镜像。所以文件里「朝向进线柱」= 游戏里「朝外侧轨道」，整机不做
//! [`SpongeSchematic::mirrored_x`]。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use nbs_core::model::Song;

use crate::machine::{by_game_tick, Event, EventPlane};
use crate::schematic::INS_NAMES;
use crate::sponge::{SpongeSchematic, DATA_VERSION_4903};

const WIDTH: i32 = 91;
const GROUP_PITCH: i32 = 3;
const SLOT_DX: [i32; 3] = [-1, 0, 1];
const CENTRE_X: i32 = 45;
const SWITCH_X: i32 = CENTRE_X - 14;
const ROW_EVEN_Y: i32 = 2;
const ROW_ODD_Y: i32 = 6;
const INPUT_Z: i32 = 5;
const FIRST_REPEATER_Z: i32 = 6;
const FIRST_NOTE_Z: i32 = 7;
const DUST_BUDGET: usize = 15;
/// 到这个距离就完全听不见了，音量公式的零点。
const SILENT_DISTANCE: f64 = 48.0;
const EAR_Y: f64 = 4.6;

const DEFAULT_FRAMEWORK_BLOCK: &str = "minecraft:smooth_stone";
const SWITCH_BUTTON: &str = "minecraft:oak_button[face=wall,facing=west,powered=false]";
const SWITCH_PISTON: &str = "minecraft:sticky_piston[facing=south,extended=false]";
const SWITCH_REDSTONE_BLOCK: &str = "minecraft:redstone_block";

/// 一个声像区：组列起点、组列数，以及整区往曲末方向挪几格。
struct Zone {
    first_group: i32,
    groups: i32,
    delay: usize,
}

/// 31 根组列按 3 格等距铺开，七区只是分组；中央最远、两侧对称。
const ZONES: [Zone; 7] = [
    Zone { first_group: 0, groups: 3, delay: 0 },
    Zone { first_group: 3, groups: 5, delay: 1 },
    Zone { first_group: 8, groups: 5, delay: 2 },
    Zone { first_group: 13, groups: 5, delay: 3 },
    Zone { first_group: 18, groups: 5, delay: 2 },
    Zone { first_group: 23, groups: 5, delay: 1 },
    Zone { first_group: 28, groups: 3, delay: 0 },
];

/// 抢不到槽位时按哪一维挑：另一维完全忽略。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SlotScore {
    /// 默认：谁的音量更接近目标就用谁，声道不保证。
    #[default]
    Volume,
    /// 谁的声道更接近目标就用谁，音量可能差很多。
    Pan,
}

impl SlotScore {
    fn zh(self) -> &'static str {
        if self == SlotScore::Volume { "保音量" } else { "保声道" }
    }

    fn en(self) -> &'static str {
        if self == SlotScore::Volume { "keep volume" } else { "keep panning" }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HalfTickOptions {
    pub include_locked: bool,
    pub framework_block: String,
    pub slot_score: SlotScore,
}

impl Default for HalfTickOptions {
    fn default() -> Self {
        Self {
            include_locked: false,
            framework_block: DEFAULT_FRAMEWORK_BLOCK.to_string(),
            slot_score: SlotScore::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HalfTickReport {
    pub size: [i32; 3],
    pub placed: usize,
    pub palette_len: usize,
    pub notes: usize,
    pub voices: usize,
    pub zones: usize,
    pub groups: i32,
    pub slots_per_tick: usize,
    pub compensation_cells: usize,
    pub lead_in_gt: i64,
    pub slot_score: SlotScore,
    pub framework_block: String,
    pub input_y: [i32; 2],
    pub input_z: i32,
    pub input_x: i32,
    pub bus_repeaters: usize,
    pub switch_buttons: usize,
    pub switch_pistons: usize,
    pub switch_redstone_blocks: usize,
    pub switch_repeaters: usize,
    pub wire_cells: usize,
    pub longest_wire: usize,
    pub repeaters: usize,
    pub notes_with_trigger: usize,
    pub notes_missing_trigger: usize,
    pub notes_with_instrument: usize,
    pub notes_missing_instrument: usize,
    pub notes_with_support: usize,
    pub notes_missing_support: usize,
    pub mean_volume_error: f64,
    pub mean_pan_error: f64,
    pub side_mismatch: usize,
    pub centre_mean_abs_x: f64,
    pub dropped_out_of_range: usize,
    pub dropped_locked: usize,
    pub dropped_no_slot: usize,
    pub mapped_custom: usize,
    pub pitched_ignored: usize,
}

impl HalfTickReport {
    pub fn lines(&self) -> Vec<String> {
        let mut zh = vec![
            format!("20Hz 七区直轨：{}×{}×{}，{} 个非空气方块，{} 种状态。", self.size[0], self.size[1], self.size[2], self.placed, self.palette_len),
            format!("{} 个声像区、{} 根组列，一根组列管三格音槽（每个 game tick {} 槽）；最大复音 {}，抢不到槽丢弃 {}。", self.zones, self.groups, self.slots_per_tick, self.voices, self.dropped_no_slot),
            format!("抢槽口径：{}（另一维完全忽略）。", self.slot_score.zh()),
            format!("框架方块：{}（乐器方块除外）。", self.framework_block),
            format!("共用输入总线 y={}/{}、z={}，进线柱在正中列 x={}；区界中继器 {} 颗，文件里一律朝向进线柱（游戏里朝外侧轨道）。", self.input_y[0], self.input_y[1], self.input_z, self.input_x, self.bus_repeaters),
            format!("区界延迟最深 {} 格，等长轨道补偿 {} game tick。", self.compensation_cells, self.lead_in_gt),
            format!("开关：按钮 {}、粘性活塞 {}、红石块 {}、开关中继器 {}。", self.switch_buttons, self.switch_pistons, self.switch_redstone_blocks, self.switch_repeaters),
            format!("放下音符盒 {} 颗；中继器 {}。", self.notes, self.repeaters),
            format!("红石粉 {} 格，最长连续段 {} 格（预算 {}）。", self.wire_cells, self.longest_wire, DUST_BUDGET),
            format!("空间兑现：平均音量误差 {:.1}、平均声道误差 {:.1}、左右翻反 {} 颗；谱面居中的音符平均偏离中列 {:.1} 格。", self.mean_volume_error, self.mean_pan_error, self.side_mismatch, self.centre_mean_abs_x),
            format!("触发链自检：{} / {}，缺 {}；乐器块 {} / {}，缺 {}；石头支撑 {} / {}，缺 {}。", self.notes_with_trigger, self.notes, self.notes_missing_trigger, self.notes_with_instrument, self.notes, self.notes_missing_instrument, self.notes_with_support, self.notes, self.notes_missing_support),
            "音量与 |声道| 绑在同一个横距上，两个目标不可能同时准：误差是按这份谱面量出来的，换谱会变。".into(),
        ];
        let mut en = vec![
            format!("20Hz seven-zone straight layout: {}x{}x{}, {} non-air blocks, {} states.", self.size[0], self.size[1], self.size[2], self.placed, self.palette_len),
            format!("{} pan zones, {} group columns, three slots per column ({} slots per game tick); maximum polyphony {}, {} notes dropped for want of a slot.", self.zones, self.groups, self.slots_per_tick, self.voices, self.dropped_no_slot),
            format!("Slot choice: {} (the other dimension is ignored).", self.slot_score.en()),
            format!("Framework block: {} (instrument blocks stay fixed).", self.framework_block),
            format!("Shared bus at y={}/{}, z={}, feed column x={} in the middle; {} seam repeaters, all facing the feed column in file space (outward in-game).", self.input_y[0], self.input_y[1], self.input_z, self.input_x, self.bus_repeaters),
            format!("Deepest zone delay is {} cells, so the equal-length track compensates {} game ticks.", self.compensation_cells, self.lead_in_gt),
            format!("Switch: {} buttons, {} sticky pistons, {} redstone blocks, {} switch repeaters.", self.switch_buttons, self.switch_pistons, self.switch_redstone_blocks, self.switch_repeaters),
            format!("{} note blocks; {} repeaters.", self.notes, self.repeaters),
            format!("{} redstone dust cells; longest continuous run {} (budget {}).", self.wire_cells, self.longest_wire, DUST_BUDGET),
            format!("Spatial result: mean volume error {:.1}, mean panning error {:.1}, {} notes on the wrong side; centred notes sit {:.1} columns off middle.", self.mean_volume_error, self.mean_pan_error, self.side_mismatch, self.centre_mean_abs_x),
            format!("Trigger-chain check: {} / {}, missing {}; instrument blocks {} / {}, missing {}; stone supports {} / {}, missing {}.", self.notes_with_trigger, self.notes, self.notes_missing_trigger, self.notes_with_instrument, self.notes, self.notes_missing_instrument, self.notes_with_support, self.notes, self.notes_missing_support),
            "Volume and |panning| share one lateral distance, so both can never be exact; these errors were measured on this song.".into(),
        ];
        if self.longest_wire > DUST_BUDGET {
            zh.push(format!("警告：最长红石粉段 {} 格，超过 {} 格预算。", self.longest_wire, DUST_BUDGET));
            en.push(format!("Warning: longest dust run is {}, above the {}-cell budget.", self.longest_wire, DUST_BUDGET));
        }
        if self.notes_missing_trigger + self.notes_missing_instrument + self.notes_missing_support > 0 {
            zh.push(format!("警告：触发链缺 {}、乐器块缺 {}、支撑缺 {}。", self.notes_missing_trigger, self.notes_missing_instrument, self.notes_missing_support));
            en.push(format!("Warning: missing trigger paths {}, instrument blocks {}, supports {}.", self.notes_missing_trigger, self.notes_missing_instrument, self.notes_missing_support));
        }
        if self.dropped_no_slot > 0 {
            zh.push(format!("警告：{} 颗音符抢不到音槽（同一刻超过 {} 颗，或区界延迟让它撞上了更早的音符）。", self.dropped_no_slot, self.slots_per_tick));
            en.push(format!("Warning: {} notes found no slot (more than {} in one game tick, or the delayed cell already held an earlier note).", self.dropped_no_slot, self.slots_per_tick));
        }
        if self.dropped_out_of_range + self.dropped_locked + self.mapped_custom + self.pitched_ignored > 0 {
            zh.push(format!("输入取舍：音域越界丢弃 {}、锁定层丢弃 {}、自定义乐器按 harp {}、微调取整 {}。", self.dropped_out_of_range, self.dropped_locked, self.mapped_custom, self.pitched_ignored));
            en.push(format!("Input changes: {} out-of-range dropped, {} locked-layer dropped, {} custom instruments mapped to harp, {} pitch offsets rounded.", self.dropped_out_of_range, self.dropped_locked, self.mapped_custom, self.pitched_ignored));
        }
        if crate::lang() == 1 { zh } else { en }
    }
}

#[derive(Clone, Copy)]
struct Slot {
    zone: usize,
    x: i32,
    odd: bool,
    volume: f64,
    pan: f64,
}

#[derive(Default)]
struct Allocation {
    placed: usize,
    volume_error: f64,
    pan_error: f64,
    side_mismatch: usize,
    centre_shift: i64,
    centre_notes: usize,
    dropped_no_slot: usize,
}

impl Allocation {
    fn absorb(&mut self, slot: &Slot, want_volume: f64, want_pan: f64) {
        self.placed += 1;
        self.volume_error += (slot.volume - want_volume).abs();
        self.pan_error += (slot.pan - want_pan).abs();
        if slot.pan.signum() != want_pan.signum() && want_pan.abs() > 10.0 && slot.pan.abs() > 10.0 {
            self.side_mismatch += 1;
        }
        if want_pan.abs() <= 10.0 {
            self.centre_shift += (slot.x - CENTRE_X).abs() as i64;
            self.centre_notes += 1;
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Pos {
    x: i32,
    y: i32,
    z: i32,
}

impl Pos {
    const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Link {
    None,
    Side,
    Up,
}

impl Link {
    const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Side => "side",
            Self::Up => "up",
        }
    }
}

#[derive(Default)]
struct Census {
    bus_repeaters: usize,
    switch_buttons: usize,
    switch_pistons: usize,
    switch_redstone_blocks: usize,
    switch_repeaters: usize,
    wire_cells: usize,
    longest_wire: usize,
    repeaters: usize,
    notes_with_trigger: usize,
    notes_missing_trigger: usize,
    notes_with_instrument: usize,
    notes_missing_instrument: usize,
    notes_with_support: usize,
    notes_missing_support: usize,
}

fn valid_block_id(id: &str) -> bool {
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.'))
}

fn normalize_framework_block(raw: &str) -> Result<String, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('[') || raw.contains(']') {
        return Err(crate::tr(
            "Framework block must be a block ID such as minecraft:smooth_stone, without [properties].",
            "框架方块请填方块 ID，例如 minecraft:smooth_stone，不要带 [属性]。",
        )
        .to_string());
    }
    let (namespace, path) = match raw.split_once(':') {
        Some((namespace, path)) => (namespace, path),
        None => ("minecraft", raw),
    };
    if !valid_block_id(namespace) || !valid_block_id(path) {
        return Err(crate::tr(
            "Framework block ID contains invalid characters.",
            "框架方块 ID 含非法字符。",
        )
        .to_string());
    }
    let id = format!("{namespace}:{path}");
    if id == "minecraft:air" {
        return Err(crate::tr(
            "Framework block cannot be air.",
            "框架方块不能是空气。",
        )
        .to_string());
    }
    Ok(id)
}

pub fn build(song: &Song, opts: &HalfTickOptions) -> Result<(HalfTickReport, SpongeSchematic), String> {
    let framework = normalize_framework_block(&opts.framework_block)?;
    let plane = EventPlane::build(song, opts.include_locked);
    let ticks = by_game_tick(&plane.events);
    let voices = ticks.iter().map(|(_, notes)| notes.len()).max().unwrap_or(0);
    let compensation_cells = ZONES.iter().map(|z| z.delay).max().unwrap_or(0);
    let total_cells = (plane.last_gt as usize / 2 + 1).max(1);
    let cells = total_cells + compensation_cells;
    let height = ROW_ODD_Y + 1;
    let length = FIRST_NOTE_Z + 2 * (cells as i32 - 1) + 1;
    let mut schem = SpongeSchematic::new(WIDTH, length, height)?
        .with_data_version(DATA_VERSION_4903);

    build_input_buses(&mut schem, &framework)?;
    build_switch(&mut schem, &framework)?;
    build_backbone(&mut schem, cells, &framework)?;

    let slots = build_slots();
    let mut alloc = Allocation::default();
    // 区界延迟会把不同 game tick 的音符推到同一格，所以占格得跨刻记。
    let mut taken: HashSet<(i32, i32, i32)> = HashSet::new();
    for (gt, notes) in &ticks {
        let base_cell = (*gt / 2) as usize;
        let odd = *gt % 2 == 1;
        // 音槽是按 game tick 复用的：上一刻用过不等于这一刻也占着。
        let mut free = vec![true; slots.len()];
        let note_z = |slot: &Slot| FIRST_NOTE_Z + 2 * (base_cell + ZONES[slot.zone].delay) as i32;
        // 先给谱面居中的音符挑槽：它们最能当中列用，晚了只剩边上的槽。
        let mut order: Vec<usize> = (0..notes.len()).collect();
        order.sort_by(|&a, &b| {
            target_pan(song, notes[a])
                .abs()
                .partial_cmp(&target_pan(song, notes[b]).abs())
                .unwrap_or(Ordering::Equal)
        });
        for index in order {
            let note = notes[index];
            if note.velocity == 0 {
                continue;
            }
            let want_volume = target_volume(song, note);
            let want_pan = target_pan(song, note);
            let picked = slots.iter().enumerate().filter(|(i, s)| {
                let cell = (s.x, if s.odd { ROW_ODD_Y } else { ROW_EVEN_Y }, note_z(s));
                free[*i] && s.odd == odd && !taken.contains(&cell)
            }).min_by(|(_, a), (_, b)| {
                let (va, vb) = ((a.volume - want_volume).abs(), (b.volume - want_volume).abs());
                let (pa, pb) = ((a.pan - want_pan).abs(), (b.pan - want_pan).abs());
                match opts.slot_score {
                    SlotScore::Volume => va.partial_cmp(&vb).unwrap_or(Ordering::Equal),
                    SlotScore::Pan => pa.partial_cmp(&pb).unwrap_or(Ordering::Equal),
                }
            });
            let Some((slot_index, slot)) = picked else {
                alloc.dropped_no_slot += 1;
                continue;
            };
            free[slot_index] = false;
            let y = if slot.odd { ROW_ODD_Y } else { ROW_EVEN_Y };
            let z = note_z(slot);
            taken.insert((slot.x, y, z));
            set(&mut schem, Pos::new(slot.x, y, z), &note_state(note))?;
            set(&mut schem, Pos::new(slot.x, y - 1, z), instrument_block(note.instrument))?;
            set(&mut schem, Pos::new(slot.x, y - 2, z), &framework)?;
            alloc.absorb(slot, want_volume, want_pan);
        }
    }

    let stats = census(&schem, &framework);
    let placed = alloc.placed.max(1) as f64;
    let report = HalfTickReport {
        size: [WIDTH, height, length],
        placed: schem.placed(),
        palette_len: schem.palette_len(),
        notes: plane.events.len(),
        voices,
        zones: ZONES.len(),
        groups: ZONES.iter().map(|z| z.groups).sum(),
        slots_per_tick: slots.len() / 2,
        compensation_cells,
        lead_in_gt: (compensation_cells * 2) as i64,
        slot_score: opts.slot_score,
        framework_block: framework.clone(),
        input_y: [ROW_EVEN_Y, ROW_ODD_Y],
        input_z: INPUT_Z,
        input_x: CENTRE_X,
        bus_repeaters: stats.bus_repeaters,
        switch_buttons: stats.switch_buttons,
        switch_pistons: stats.switch_pistons,
        switch_redstone_blocks: stats.switch_redstone_blocks,
        switch_repeaters: stats.switch_repeaters,
        wire_cells: stats.wire_cells,
        longest_wire: stats.longest_wire,
        repeaters: stats.repeaters,
        notes_with_trigger: stats.notes_with_trigger,
        notes_missing_trigger: stats.notes_missing_trigger,
        notes_with_instrument: stats.notes_with_instrument,
        notes_missing_instrument: stats.notes_missing_instrument,
        notes_with_support: stats.notes_with_support,
        notes_missing_support: stats.notes_missing_support,
        mean_volume_error: alloc.volume_error / placed,
        mean_pan_error: alloc.pan_error / placed,
        side_mismatch: alloc.side_mismatch,
        centre_mean_abs_x: alloc.centre_shift as f64 / alloc.centre_notes.max(1) as f64,
        dropped_out_of_range: plane.dropped_out_of_range,
        dropped_locked: plane.dropped_locked,
        dropped_no_slot: alloc.dropped_no_slot,
        mapped_custom: plane.mapped_custom,
        pitched_ignored: plane.pitched_ignored,
    };
    Ok((report, schem))
}

pub fn preview(song: &Song, opts: &HalfTickOptions) -> Result<HalfTickReport, String> {
    build(song, opts).map(|(report, _)| report)
}

pub fn export(song: &Song, path: &Path, opts: &HalfTickOptions) -> Result<HalfTickReport, String> {
    let (report, schem) = build(song, opts)?;
    schem.write_to(path)?;
    Ok(report)
}

/// 每个 game tick 可用的音槽：31 根组列 × 3 格 × 两条排。最外侧那格越出 91 列，
/// 直接删掉（用户游戏里也是删的），所以是 91 槽而不是 93。
fn build_slots() -> Vec<Slot> {
    let mut out = Vec::new();
    for (zone_index, zone) in ZONES.iter().enumerate() {
        for group in zone.first_group..zone.first_group + zone.groups {
            for dx in SLOT_DX {
                let x = GROUP_PITCH * group + dx;
                if x < 0 || x >= WIDTH {
                    continue;
                }
                let rel = x - CENTRE_X;
                for odd in [false, true] {
                    let y = if odd { ROW_ODD_Y } else { ROW_EVEN_Y };
                    let dy = y as f64 + 0.5 - EAR_Y;
                    let distance = ((rel * rel) as f64 + dy * dy).sqrt();
                    out.push(Slot {
                        zone: zone_index,
                        x,
                        odd,
                        volume: (100.0 * (SILENT_DISTANCE - distance) / SILENT_DISTANCE).clamp(0.0, 100.0),
                        pan: -(rel as f64) * 100.0 / ((rel * rel + 16) as f64).sqrt(),
                    });
                }
            }
        }
    }
    out
}

/// 区界落在相邻两区之间靠进线柱的那一列，朝向进线柱。
fn seams() -> Vec<(i32, &'static str)> {
    let mut out = Vec::new();
    for pair in ZONES.windows(2) {
        let left_last = pair[0].first_group + pair[0].groups - 1;
        let right_first = pair[1].first_group;
        let candidates = [GROUP_PITCH * left_last + 1, GROUP_PITCH * right_first - 1];
        let x = *candidates.iter().min_by_key(|x| (**x - CENTRE_X).abs()).unwrap();
        out.push((x, if x < CENTRE_X { "east" } else { "west" }));
    }
    out
}

/// 总线是一整条横贯 91 列的粉带：区界换成中继器，只有组列那一格接向南边。
fn build_input_buses(s: &mut SpongeSchematic, framework: &str) -> Result<(), String> {
    let seams = seams();
    for y in [ROW_EVEN_Y, ROW_ODD_Y] {
        for x in 0..WIDTH {
            set(s, Pos::new(x, y - 1, INPUT_Z), framework)?;
            if let Some((_, facing)) = seams.iter().find(|(sx, _)| *sx == x) {
                set(s, Pos::new(x, y, INPUT_Z), &repeater(facing))?;
                continue;
            }
            let north = x == CENTRE_X && y == ROW_EVEN_Y;
            let south = x % GROUP_PITCH == 0;
            let east = if x + 1 < WIDTH { Link::Side } else { Link::None };
            let west = if x > 0 { Link::Side } else { Link::None };
            set(
                s,
                Pos::new(x, y, INPUT_Z),
                &wire_links(east, if north { Link::Side } else { Link::None }, if south { Link::Side } else { Link::None }, west),
            )?;
        }
    }
    Ok(())
}

/// 样板 local x=14 是进线柱，只做平移把它落到正中列；不翻面，翻面会把按钮和垫块拆散。
fn switch_pos(x: i32, y: i32, z: i32) -> Pos {
    Pos::new(x + SWITCH_X, y + 1, z)
}

fn put_switch(s: &mut SpongeSchematic, x: i32, y: i32, z: i32, state: &str) -> Result<(), String> {
    set(s, switch_pos(x, y, z), state)
}

fn put_switch_wire(
    s: &mut SpongeSchematic,
    x: i32,
    y: i32,
    z: i32,
    east: Link,
    north: Link,
    south: Link,
    west: Link,
) -> Result<(), String> {
    set(s, switch_pos(x, y, z), &wire_links(east, north, south, west))
}

fn build_switch(s: &mut SpongeSchematic, framework: &str) -> Result<(), String> {
    for z in 0..5 {
        put_switch(s, 14, 0, z, framework)?;
    }
    put_switch(s, 12, 1, 1, SWITCH_BUTTON)?;
    put_switch(s, 13, 1, 1, framework)?;
    put_switch_wire(s, 14, 1, 1, Link::None, Link::None, Link::Side, Link::Up)?;
    put_switch_wire(s, 14, 1, 2, Link::None, Link::Side, Link::Side, Link::None)?;
    put_switch_wire(s, 14, 1, 3, Link::None, Link::Side, Link::Side, Link::None)?;
    put_switch(s, 14, 1, 4, &repeater("north"))?;

    put_switch(s, 13, 2, 0, framework)?;
    put_switch_wire(s, 13, 2, 1, Link::Side, Link::Up, Link::None, Link::None)?;
    put_switch_wire(s, 13, 3, 0, Link::Up, Link::None, Link::Side, Link::None)?;
    put_switch(s, 14, 3, 0, framework)?;
    put_switch_wire(s, 14, 4, 0, Link::None, Link::None, Link::Up, Link::Side)?;
    for z in 1..5 {
        put_switch(s, 14, 4, z, framework)?;
    }

    put_switch_wire(s, 14, 5, 1, Link::None, Link::Side, Link::Side, Link::None)?;
    put_switch(s, 14, 5, 2, SWITCH_PISTON)?;
    put_switch(s, 14, 5, 3, SWITCH_REDSTONE_BLOCK)?;
    Ok(())
}

fn build_backbone(s: &mut SpongeSchematic, cells: usize, framework: &str) -> Result<(), String> {
    for zone in &ZONES {
        for cell in 0..cells {
            let repeater_z = FIRST_REPEATER_Z + 2 * cell as i32;
            let note_z = FIRST_NOTE_Z + 2 * cell as i32;
            for y in [ROW_EVEN_Y, ROW_ODD_Y] {
                for group in zone.first_group..zone.first_group + zone.groups {
                    let x = GROUP_PITCH * group;
                    set(s, Pos::new(x, y - 1, repeater_z), framework)?;
                    set(s, Pos::new(x, y, repeater_z), &repeater("north"))?;
                    set(s, Pos::new(x, y, note_z), framework)?;
                }
            }
        }
    }
    Ok(())
}

fn set(s: &mut SpongeSchematic, p: Pos, state: &str) -> Result<(), String> {
    s.set(crate::sponge::Pos::new(p.x, p.y, p.z), state)
}

fn repeater(facing: &str) -> String {
    format!("minecraft:repeater[delay=1,facing={facing},locked=false,powered=false]")
}

fn wire_links(east: Link, north: Link, south: Link, west: Link) -> String {
    format!(
        "minecraft:redstone_wire[east={},north={},south={},west={},power=0]",
        east.as_str(),
        north.as_str(),
        south.as_str(),
        west.as_str()
    )
}

/// 谱面这一颗该有多响：层音量 × 音符力度，百分比。
fn target_volume(song: &Song, note: &Event) -> f64 {
    song.layers
        .get(note.layer as usize)
        .map(|l| l.volume as f64 / 100.0)
        .unwrap_or(1.0)
        * note.velocity as f64
}

/// 谱面这一颗该在哪一边：层立体声与音符声像各占一半，中央为 0。
fn target_pan(song: &Song, note: &Event) -> f64 {
    let stereo = song
        .layers
        .get(note.layer as usize)
        .map(|l| l.stereo as f64)
        .unwrap_or(100.0);
    let panning = song
        .get(note.tick, note.layer)
        .map(|n| n.panning as f64)
        .unwrap_or(100.0);
    (stereo + panning) / 2.0 - 100.0
}

fn note_state(note: &Event) -> String {
    let instrument = INS_NAMES.get(note.instrument as usize).copied().unwrap_or("harp");
    format!("minecraft:note_block[note={},powered=false,instrument={instrument}]", note.key - 33)
}

fn instrument_block(instrument: u8) -> &'static str {
    match instrument {
        0 => "minecraft:dirt",
        1 => "minecraft:oak_planks",
        2 => "minecraft:stone",
        3 => "minecraft:sand",
        4 => "minecraft:glass",
        5 => "minecraft:white_wool",
        6 => "minecraft:clay",
        7 => "minecraft:gold_block",
        8 => "minecraft:packed_ice",
        9 => "minecraft:bone_block",
        10 => "minecraft:iron_block",
        11 => "minecraft:soul_sand",
        12 => "minecraft:pumpkin",
        13 => "minecraft:emerald_block",
        14 => "minecraft:hay_block",
        15 => "minecraft:glowstone",
        16..=19 => crate::schematic::COPPER_INS_BLOCKS[(instrument - 16) as usize],
        _ => "minecraft:dirt",
    }
}

fn instrument_block_name(instrument: &str) -> &'static str {
    match instrument {
        "harp" => "minecraft:dirt",
        "bass" => "minecraft:oak_planks",
        "basedrum" => "minecraft:stone",
        "snare" => "minecraft:sand",
        "hat" => "minecraft:glass",
        "guitar" => "minecraft:white_wool",
        "flute" => "minecraft:clay",
        "bell" => "minecraft:gold_block",
        "chime" => "minecraft:packed_ice",
        "xylophone" => "minecraft:bone_block",
        "iron_xylophone" => "minecraft:iron_block",
        "cow_bell" => "minecraft:soul_sand",
        "didgeridoo" => "minecraft:pumpkin",
        "bit" => "minecraft:emerald_block",
        "banjo" => "minecraft:hay_block",
        "pling" => "minecraft:glowstone",
        "trumpet" => crate::schematic::COPPER_INS_BLOCKS[0],
        "trumpet_exposed" => crate::schematic::COPPER_INS_BLOCKS[1],
        "trumpet_weathered" => crate::schematic::COPPER_INS_BLOCKS[2],
        "trumpet_oxidized" => crate::schematic::COPPER_INS_BLOCKS[3],
        _ => "minecraft:dirt",
    }
}

/// 音符可以落在组中心左右各一格，中继器却永远摆在组中心那一列、紧贴在音符排前面一格。
fn group_centre(x: i32) -> i32 {
    match x.rem_euclid(GROUP_PITCH) {
        1 => x - 1,
        2 => x + 1,
        _ => x,
    }
}

fn prop_value<'a>(state: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=");
    let (_, rest) = state.split_once(&needle)?;
    Some(rest.split(',').next()?.trim_end_matches(']'))
}

fn link_from_state(state: &str, dir: &str) -> Link {
    match prop_value(state, dir).unwrap_or("none") {
        "side" => Link::Side,
        "up" => Link::Up,
        _ => Link::None,
    }
}

fn census(s: &SpongeSchematic, framework: &str) -> Census {
    let (w, h, l) = s.size();
    let mut out = Census::default();
    let mut wire_props = HashMap::new();
    let mut notes = Vec::new();
    for y in 0..h {
        for z in 0..l {
            for x in 0..w {
                let Some(state) = s.state_at(crate::sponge::Pos::new(x, y, z)) else { continue };
                let name = state.split('[').next().unwrap_or(state);
                match name {
                    "minecraft:redstone_wire" => {
                        out.wire_cells += 1;
                        wire_props.insert((x, y, z), [
                            link_from_state(state, "north"),
                            link_from_state(state, "south"),
                            link_from_state(state, "east"),
                            link_from_state(state, "west"),
                        ]);
                    }
                    "minecraft:repeater" => {
                        out.repeaters += 1;
                        if z == INPUT_Z
                            && matches!(prop_value(state, "facing"), Some("east") | Some("west"))
                        {
                            out.bus_repeaters += 1;
                        }
                        if x == CENTRE_X && y == ROW_EVEN_Y && z == INPUT_Z - 1
                            && prop_value(state, "facing") == Some("north")
                        {
                            out.switch_repeaters += 1;
                        }
                    }
                    "minecraft:oak_button" => out.switch_buttons += 1,
                    "minecraft:sticky_piston" => out.switch_pistons += 1,
                    "minecraft:redstone_block" => out.switch_redstone_blocks += 1,
                    "minecraft:note_block" => notes.push((x, y, z, state)),
                    _ => {}
                }
            }
        }
    }

    let keys: Vec<(i32, i32, i32)> = wire_props.keys().copied().collect();
    let index: HashMap<(i32, i32, i32), usize> = keys.iter().copied().enumerate().map(|(i, p)| (p, i)).collect();
    let mut adj = vec![Vec::new(); keys.len()];
    for (i, &(x, y, z)) in keys.iter().enumerate() {
        for (dir, (dx, dz)) in [(0, -1), (0, 1), (1, 0), (-1, 0)].into_iter().enumerate() {
            let (nx, ny, nz) = match wire_props[&(x, y, z)][dir] {
                Link::Side => (x + dx, y, z + dz),
                Link::Up => (x + dx, y + 1, z + dz),
                Link::None => continue,
            };
            if let Some(&j) = index.get(&(nx, ny, nz)) {
                adj[i].push(j);
                adj[j].push(i);
            }
        }
    }
    let mut seen = vec![false; keys.len()];
    for start in 0..keys.len() {
        if seen[start] { continue; }
        let mut q = VecDeque::from([start]);
        seen[start] = true;
        let mut n = 0;
        while let Some(i) = q.pop_front() {
            n += 1;
            for &j in &adj[i] {
                if !seen[j] {
                    seen[j] = true;
                    q.push_back(j);
                }
            }
        }
        out.longest_wire = out.longest_wire.max(n);
    }

    for (x, y, z, state) in notes {
        let center_x = group_centre(x);
        let repeater_state = s.state_at(crate::sponge::Pos::new(center_x, y, z - 1));
        let center_state = s.state_at(crate::sponge::Pos::new(center_x, y, z));
        let trigger = repeater_state.is_some_and(|v| {
            v.starts_with("minecraft:repeater[") && prop_value(v, "facing") == Some("north")
        }) && center_state.is_some_and(|v| {
            v.starts_with("minecraft:note_block[") || v == framework
        });
        if trigger {
            out.notes_with_trigger += 1;
        } else {
            out.notes_missing_trigger += 1;
        }

        let instrument = prop_value(state, "instrument").unwrap_or("harp");
        let below = s.state_at(crate::sponge::Pos::new(x, y - 1, z));
        if below == Some(instrument_block_name(instrument)) {
            out.notes_with_instrument += 1;
        } else {
            out.notes_missing_instrument += 1;
        }
        if s.state_at(crate::sponge::Pos::new(x, y - 2, z)) == Some(framework) {
            out.notes_with_support += 1;
        } else {
            out.notes_missing_support += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nbs_core::model::{Layer, Note};

    fn song(tempo: f32, notes: &[(u32, u32, u8, u8)]) -> Song {
        let mut s = Song::new();
        s.meta.tempo = tempo;
        let max_layer = notes.iter().map(|n| n.1).max().unwrap_or(0) as usize;
        s.layers = vec![Layer::default(); max_layer + 1];
        for &(t, l, ins, key) in notes {
            s.set(t, l, Note::new(ins, key));
        }
        s.recalculate();
        s
    }

    fn chord(n: usize) -> Song {
        let notes: Vec<_> = (0..n).map(|i| (0, i as u32, (i % 16) as u8, 33 + (i % 25) as u8)).collect();
        song(20.0, &notes)
    }

    fn note_positions(s: &SpongeSchematic) -> Vec<(i32, i32, i32)> {
        let (w, h, l) = s.size();
        let mut out = Vec::new();
        for y in 0..h {
            for z in 0..l {
                for x in 0..w {
                    if s.state_at(crate::sponge::Pos::new(x, y, z))
                        .is_some_and(|v| v.starts_with("minecraft:note_block["))
                    {
                        out.push((x, y, z));
                    }
                }
            }
        }
        out.sort();
        out
    }

    fn state(s: &SpongeSchematic, x: i32, y: i32, z: i32) -> Option<String> {
        s.state_at(crate::sponge::Pos::new(x, y, z)).map(str::to_string)
    }

    #[test]
    fn the_grid_is_seven_zones_of_three_slot_columns() {
        let (r, _) = build(&chord(1), &HalfTickOptions::default()).unwrap();
        assert_eq!(r.size[0], 91);
        assert_eq!(r.size[1], 7);
        assert_eq!(r.zones, 7);
        assert_eq!(r.groups, 31);
        assert_eq!(r.slots_per_tick, 91);
        assert_eq!(r.input_x, 45);
        assert_eq!(r.compensation_cells, 3);
        assert_eq!(r.lead_in_gt, 6);
        assert_eq!(r.bus_repeaters, 12);
    }

    #[test]
    fn a_20hz_pair_lands_on_consecutive_ticks() {
        let s = song(20.0, &[(0, 0, 0, 45), (1, 0, 0, 46)]);
        let (r, schem) = build(&s, &HalfTickOptions::default()).unwrap();
        assert_eq!(r.notes, 2);
        let p = note_positions(&schem);
        assert_eq!(p.len(), 2);
        assert!(p.iter().any(|q| q.1 == ROW_EVEN_Y));
        assert!(p.iter().any(|q| q.1 == ROW_ODD_Y));
        assert_eq!(p[0].2, p[1].2, "同一格的两条排该落在同一个 z 上");
    }

    #[test]
    fn seam_repeaters_face_the_feed_column_and_nothing_is_mirrored() {
        let (r, schem) = build(&chord(1), &HalfTickOptions::default()).unwrap();
        for x in [8, 23, 38] {
            for y in [ROW_EVEN_Y, ROW_ODD_Y] {
                let v = state(&schem, x, y, INPUT_Z).unwrap();
                assert!(prop_value(&v, "facing") == Some("east"), "x={x} {v}");
            }
        }
        for x in [52, 67, 82] {
            for y in [ROW_EVEN_Y, ROW_ODD_Y] {
                let v = state(&schem, x, y, INPUT_Z).unwrap();
                assert!(prop_value(&v, "facing") == Some("west"), "x={x} {v}");
            }
        }
        // 镜像会把按钮的 wall/piston 顺序拆散，这里断言文件值原样留着。
        let button = state(&schem, 43, ROW_EVEN_Y, 1).unwrap();
        assert_eq!(button, SWITCH_BUTTON);
        assert!(button.contains("facing=west"));
        assert_eq!(r.input_x, 45);
    }

    #[test]
    fn the_user_switch_module_sits_on_the_centre_column() {
        let (r, schem) = build(&chord(1), &HalfTickOptions::default()).unwrap();
        assert_eq!((r.switch_buttons, r.switch_pistons, r.switch_redstone_blocks, r.switch_repeaters), (1, 1, 1, 1));
        assert_eq!(state(&schem, 45, ROW_ODD_Y, 2).as_deref(), Some(SWITCH_PISTON));
        assert_eq!(state(&schem, 45, ROW_ODD_Y, 3).as_deref(), Some(SWITCH_REDSTONE_BLOCK));
        for y in [ROW_EVEN_Y, ROW_ODD_Y] {
            assert!(state(&schem, 45, y, INPUT_Z).is_some_and(|v| v.starts_with("minecraft:redstone_wire")));
        }
        assert!(state(&schem, 45, ROW_EVEN_Y, INPUT_Z - 1).is_some_and(|v| v.starts_with("minecraft:repeater[")));
    }

    #[test]
    fn every_group_column_carries_three_slots_and_a_north_repeater() {
        let (r, schem) = build(&chord(3), &HalfTickOptions::default()).unwrap();
        assert_eq!(r.notes, 3);
        assert_eq!(r.notes_missing_trigger, 0);
        for group in 0..r.groups {
            let x = GROUP_PITCH * group;
            assert!(state(&schem, x, ROW_EVEN_Y, FIRST_REPEATER_Z)
                .is_some_and(|v| v.starts_with("minecraft:repeater[") && prop_value(&v, "facing") == Some("north")));
            assert_eq!(state(&schem, x, ROW_EVEN_Y, FIRST_NOTE_Z).as_deref(), Some(DEFAULT_FRAMEWORK_BLOCK));
        }
        for (x, _, _) in note_positions(&schem) {
            assert_eq!(group_centre(x) % GROUP_PITCH, 0);
        }
    }

    #[test]
    fn zone_delay_pushes_the_farther_zones_down_the_track() {
        let (r, schem) = build(&chord(1), &HalfTickOptions::default()).unwrap();
        assert_eq!(note_positions(&schem)[0].2, FIRST_NOTE_Z + 2 * ZONES[3].delay as i32);
        assert_eq!(r.size[2], FIRST_NOTE_Z + 2 * (1 + 3 - 1) + 1);
    }

    #[test]
    fn keep_volume_puts_a_quiet_note_farther_from_the_middle() {
        let (loud, quiet) = (placed_offset(100), placed_offset(20));
        assert!(loud < quiet, "响的该更靠中：{loud} vs {quiet}");
    }

    /// 单颗音符按层音量落位后离中列几格。
    fn placed_offset(volume: u8) -> i32 {
        let mut s = song(20.0, &[(0, 0, 0, 45)]);
        s.layers[0].volume = volume;
        s.recalculate();
        let (x, _, _) = note_positions(&build(&s, &HalfTickOptions::default()).unwrap().1)[0];
        (x - CENTRE_X).abs()
    }

    #[test]
    fn keep_panning_puts_a_left_note_on_the_far_side_of_middle() {
        let mut s = song(20.0, &[(0, 0, 0, 45)]);
        let mut note = Note::new(0, 45);
        note.panning = 50;
        s.set(0, 0, note);
        s.recalculate();
        let opts = HalfTickOptions { slot_score: SlotScore::Pan, ..Default::default() };
        let (r, schem) = build(&s, &opts).unwrap();
        assert_eq!(r.slot_score, SlotScore::Pan);
        assert_eq!(target_pan(&s, &EventPlane::build(&s, false).events[0]), -25.0);
        // pan 是 −rel，所以谱面偏左落在文件 x 大于中列的那一边。
        assert!(note_positions(&schem)[0].0 > CENTRE_X);
    }

    #[test]
    fn the_default_keeps_volume_and_ignores_panning() {
        let r = preview(&chord(1), &HalfTickOptions::default()).unwrap();
        assert_eq!(r.slot_score, SlotScore::Volume);
        assert_eq!(HalfTickOptions::default().slot_score, SlotScore::Volume);
    }

    #[test]
    fn every_note_has_trigger_instrument_and_stone_support() {
        let s = song(20.0, &[(0, 0, 0, 45), (0, 2, 3, 50), (1, 1, 7, 55)]);
        let (r, schem) = build(&s, &HalfTickOptions::default()).unwrap();
        assert_eq!(r.notes, 3);
        assert_eq!(r.notes_missing_trigger, 0);
        assert_eq!(r.notes_missing_instrument, 0);
        assert_eq!(r.notes_missing_support, 0);
        for (x, y, z) in note_positions(&schem) {
            assert!(state(&schem, x, y - 1, z).is_some());
            assert_eq!(state(&schem, x, y - 2, z).as_deref(), Some(DEFAULT_FRAMEWORK_BLOCK));
        }
    }

    #[test]
    fn the_outermost_slot_is_dropped_instead_of_padded() {
        let slots = build_slots();
        assert_eq!(slots.len(), 182);
        assert!(!slots.iter().any(|s| s.x < 0 || s.x >= WIDTH));
        let (r, _) = build(&chord(1), &HalfTickOptions::default()).unwrap();
        assert_eq!(r.slots_per_tick, 91);
    }

    #[test]
    fn notes_beyond_the_grid_are_counted_not_silently_lost() {
        let (r, _) = build(&chord(92), &HalfTickOptions::default()).unwrap();
        assert_eq!(r.voices, 92);
        assert_eq!(r.dropped_no_slot, 1);
        let text = r.lines().join("\n");
        assert!(text.contains("抢不到音槽") || text.contains("no slot"), "{text}");
    }

    #[test]
    fn a_cell_is_never_overwritten() {
        let dense: Vec<(u32, u32, u8, u8)> = (0..40u32)
            .flat_map(|t| (0..20u32).map(move |l| (t, l, (l % 16) as u8, 33 + ((t + l) % 25) as u8)))
            .collect();
        for s in [chord(92), song(20.0, &dense)] {
            let (r, schem) = build(&s, &HalfTickOptions::default()).unwrap();
            assert_eq!(note_positions(&schem).len(), r.notes - r.dropped_no_slot);
        }
    }

    #[test]
    fn every_wire_run_stays_inside_the_dust_budget() {
        let (r, _) = build(&chord(45), &HalfTickOptions::default()).unwrap();
        assert!(r.wire_cells >= 150, "wire_cells {}", r.wire_cells);
        assert!(r.longest_wire <= DUST_BUDGET, "longest {}", r.longest_wire);
        assert_eq!(r.notes, 45);
    }

    #[test]
    fn framework_block_replaces_supports_but_not_instrument_blocks() {
        let mut opts = HalfTickOptions::default();
        opts.framework_block = "polished_deepslate".to_string();
        let s = song(20.0, &[(0, 0, 0, 45)]);
        let (r, schem) = build(&s, &opts).unwrap();
        assert_eq!(r.framework_block, "minecraft:polished_deepslate");
        let (x, y, z) = note_positions(&schem)[0];
        assert_eq!(state(&schem, x, y - 1, z).as_deref(), Some("minecraft:dirt"));
        assert_eq!(state(&schem, x, y - 2, z).as_deref(), Some("minecraft:polished_deepslate"));
        assert_eq!(state(&schem, CENTRE_X, ROW_EVEN_Y, FIRST_NOTE_Z).as_deref(), Some("minecraft:polished_deepslate"));
        assert_eq!(state(&schem, CENTRE_X, ROW_EVEN_Y - 1, FIRST_REPEATER_Z).as_deref(), Some("minecraft:polished_deepslate"));
        assert_eq!(state(&schem, CENTRE_X, ROW_EVEN_Y - 1, 0).as_deref(), Some("minecraft:polished_deepslate"));
    }

    #[test]
    fn framework_block_is_normalized_and_invalid_values_are_rejected() {
        let mut opts = HalfTickOptions::default();
        opts.framework_block = "polished_deepslate".to_string();
        assert_eq!(preview(&chord(1), &opts).unwrap().framework_block, "minecraft:polished_deepslate");
        opts.framework_block = "minecraft:air".to_string();
        assert!(preview(&chord(1), &opts).is_err());
        opts.framework_block = "smooth_stone[waterlogged=false]".to_string();
        assert!(preview(&chord(1), &opts).is_err());
    }

    #[test]
    fn the_product_is_sponge_v3_with_the_user_data_version() {
        let (_, schem) = build(&chord(1), &HalfTickOptions::default()).unwrap();
        let root = crate::nbt::parse(&schem.to_bytes()).unwrap();
        let inner = root.get("Schematic").unwrap();
        assert_eq!(inner.get("Version").and_then(crate::nbt::Value::as_i32), Some(3));
        assert_eq!(inner.get("DataVersion").and_then(crate::nbt::Value::as_i32), Some(DATA_VERSION_4903));
    }

    #[test]
    fn the_report_names_the_grid_and_its_own_limits() {
        let r = preview(&chord(1), &HalfTickOptions::default()).unwrap();
        let text = r.lines().join("\n");
        assert!(text.contains("七区") || text.contains("seven-zone"));
        assert!(text.contains("进线柱") || text.contains("feed column"));
        assert!(text.contains("开关") || text.contains("Switch"));
        assert!(text.contains("保音量") || text.contains("keep volume"));
        assert!(!text.contains("贴下去就能响"));
    }
}
