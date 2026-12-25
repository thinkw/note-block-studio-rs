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
//!
//! 勾上「听点轨道」后整机抬高 [`RAIL_LIFT`] 格，低层空出来铺用户那一套：y=0 地板、
//! y=1 命令方块链（奇数 z 命令方块、偶数 z 中继器，一路到最后一列音符）、y=2/3 接回
//! 进线柱的楼梯。抬高不改变每格音槽到耳朵的 `dy`（耳位跟着抬同样的格数），所以配器
//! 与不抬时逐格一致。

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use nbs_core::model::Song;

use crate::machine::{by_game_tick, Event, EventPlane};
use crate::schematic::INS_NAMES;
use crate::sponge::{BlockEntity, SpongeSchematic, DATA_VERSION_4903};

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

/// 命令方块默认把人 tp 到当前位置上方 3.7 格、往后一格，朝向锁平。
pub const DEFAULT_RAIL_COMMAND: &str = "/tp @p ~ ~3.7 ~-1 0 0";
/// 铺听点轨道时整机抬高这么多格：低三层留给轨道与楼梯，音符排从 y=4/8 起。
const RAIL_LIFT: i32 = 2;
/// 轨道柱与进线柱同列，地板贴着它一路铺到尾部。
const RAIL_X: i32 = CENTRE_X;
const RAIL_FLOOR_Y: i32 = 0;
const RAIL_Y: i32 = 1;
/// 地板起头的那一格（也是链首红石粉所在列）。
const RAIL_HEAD_Z: i32 = 4;
const RAIL_COMMAND_BLOCK: &str = "minecraft:command_block[conditional=false,facing=south]";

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

/// 落盘格式：两种都是 sponge v3 的同一张网格，只是外面套的容器不同。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HalfTickFormat {
    /// 创世神内置格式（`.schem`）。
    #[default]
    Schem,
    /// 投影模组格式（`.litematic`）。
    Litematic,
}

impl HalfTickFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Schem => "schem",
            Self::Litematic => "litematic",
        }
    }

    pub fn zh(self) -> &'static str {
        match self {
            Self::Schem => "创世神 .schem",
            Self::Litematic => "投影 .litematic",
        }
    }

    pub fn en(self) -> &'static str {
        match self {
            Self::Schem => "WorldEdit .schem",
            Self::Litematic => "Litematica .litematic",
        }
    }
}

/// 按路径后缀决定写哪一种；后缀不是 `.litematic` 时一律按 `.schem` 写。
pub fn format_of_path(path: &Path) -> HalfTickFormat {
    match path.extension().and_then(|s| s.to_str()) {
        Some(ext) if ext.eq_ignore_ascii_case("litematic") => HalfTickFormat::Litematic,
        _ => HalfTickFormat::Schem,
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HalfTickOptions {
    pub include_locked: bool,
    pub framework_block: String,
    pub slot_score: SlotScore,
    /// 铺一条把听者 tp 到当前播放位的命令方块轨道（连整机一起抬高）。
    pub listener_rail: bool,
    /// 命令方块里的命令串；只有 [`HalfTickOptions::listener_rail`] 开着才用得到。
    pub rail_command: String,
    pub format: HalfTickFormat,
}

impl Default for HalfTickOptions {
    fn default() -> Self {
        Self {
            include_locked: false,
            framework_block: DEFAULT_FRAMEWORK_BLOCK.to_string(),
            slot_score: SlotScore::default(),
            listener_rail: false,
            rail_command: DEFAULT_RAIL_COMMAND.to_string(),
            format: HalfTickFormat::default(),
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
    pub listener_rail: bool,
    pub rail_lift: i32,
    pub rail_command: String,
    pub rail_cells: usize,
    pub rail_command_blocks: usize,
    pub rail_entities: usize,
    pub format: HalfTickFormat,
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
        ];
        if self.listener_rail {
            zh.extend([
                format!(
                    "听点轨道：整机抬高 {} 格（音符排 y={}/{}），地板加楼梯共 {} 格，命令方块 {} 颗，每颗都带一条命令。",
                    self.rail_lift,
                    self.input_y[0],
                    self.input_y[1],
                    self.rail_cells,
                    self.rail_command_blocks
                ),
                format!("轨道命令：{}（按你填的原样写，一路铺到曲末）。", self.rail_command),
                format!(
                    "听点按抬高后的中线建模（耳位 y={:.1}），所以配器与不开轨道时逐格一致；命令方块里 ~ 的实际高度以你填的串为准。",
                    EAR_Y + self.rail_lift as f64
                ),
            ]);
        }
        zh.extend([
            format!("共用输入总线 y={}/{}、z={}，进线柱在正中列 x={}；区界中继器 {} 颗，文件里一律朝向进线柱（游戏里朝外侧轨道）。", self.input_y[0], self.input_y[1], self.input_z, self.input_x, self.bus_repeaters),
            format!("区界延迟最深 {} 格，等长轨道补偿 {} game tick。", self.compensation_cells, self.lead_in_gt),
            format!("开关：按钮 {}、粘性活塞 {}、红石块 {}、开关中继器 {}。", self.switch_buttons, self.switch_pistons, self.switch_redstone_blocks, self.switch_repeaters),
            format!("放下音符盒 {} 颗；中继器 {}。", self.notes, self.repeaters),
            format!("红石粉 {} 格，最长连续段 {} 格（预算 {}）。", self.wire_cells, self.longest_wire, DUST_BUDGET),
            format!("空间兑现：平均音量误差 {:.1}、平均声道误差 {:.1}、左右翻反 {} 颗；谱面居中的音符平均偏离中列 {:.1} 格。", self.mean_volume_error, self.mean_pan_error, self.side_mismatch, self.centre_mean_abs_x),
            format!("触发链自检：{} / {}，缺 {}；乐器块 {} / {}，缺 {}；石头支撑 {} / {}，缺 {}。", self.notes_with_trigger, self.notes, self.notes_missing_trigger, self.notes_with_instrument, self.notes, self.notes_missing_instrument, self.notes_with_support, self.notes, self.notes_missing_support),
            "音量与 |声道| 绑在同一个横距上，两个目标不可能同时准：误差是按这份谱面量出来的，换谱会变。".into(),
        ]);
        let mut en = vec![
            format!("20Hz seven-zone straight layout: {}x{}x{}, {} non-air blocks, {} states.", self.size[0], self.size[1], self.size[2], self.placed, self.palette_len),
            format!("{} pan zones, {} group columns, three slots per column ({} slots per game tick); maximum polyphony {}, {} notes dropped for want of a slot.", self.zones, self.groups, self.slots_per_tick, self.voices, self.dropped_no_slot),
            format!("Slot choice: {} (the other dimension is ignored).", self.slot_score.en()),
            format!("Framework block: {} (instrument blocks stay fixed).", self.framework_block),
        ];
        if self.listener_rail {
            en.extend([
                format!(
                    "Listener rail: the whole machine sits {} cells higher (note rows at y={}/{}), {} cells of floor and staircase, {} command blocks each carrying one command.",
                    self.rail_lift, self.input_y[0], self.input_y[1], self.rail_cells, self.rail_command_blocks
                ),
                format!("Rail command: {} (written verbatim, laid all the way to the tail).", self.rail_command),
                format!(
                    "The listener is modelled on the raised centre line (ears at y={:.1}), so the note allocation stays cell-for-cell identical to the unrailled export; the real height follows the ~ in your command.",
                    EAR_Y + self.rail_lift as f64
                ),
            ]);
        }
        en.extend([
            format!("Shared bus at y={}/{}, z={}, feed column x={} in the middle; {} seam repeaters, all facing the feed column in file space (outward in-game).", self.input_y[0], self.input_y[1], self.input_z, self.input_x, self.bus_repeaters),
            format!("Deepest zone delay is {} cells, so the equal-length track compensates {} game ticks.", self.compensation_cells, self.lead_in_gt),
            format!("Switch: {} buttons, {} sticky pistons, {} redstone blocks, {} switch repeaters.", self.switch_buttons, self.switch_pistons, self.switch_redstone_blocks, self.switch_repeaters),
            format!("{} note blocks; {} repeaters.", self.notes, self.repeaters),
            format!("{} redstone dust cells; longest continuous run {} (budget {}).", self.wire_cells, self.longest_wire, DUST_BUDGET),
            format!("Spatial result: mean volume error {:.1}, mean panning error {:.1}, {} notes on the wrong side; centred notes sit {:.1} columns off middle.", self.mean_volume_error, self.mean_pan_error, self.side_mismatch, self.centre_mean_abs_x),
            format!("Trigger-chain check: {} / {}, missing {}; instrument blocks {} / {}, missing {}; stone supports {} / {}, missing {}.", self.notes_with_trigger, self.notes, self.notes_missing_trigger, self.notes_with_instrument, self.notes, self.notes_missing_instrument, self.notes_with_support, self.notes, self.notes_missing_support),
            "Volume and |panning| share one lateral distance, so both can never be exact; these errors were measured on this song.".into(),
        ]);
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
    y: i32,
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

/// 命令串原样写进命令方块（前导 `/` 也留着，与用户存档里的写法一致），只要求非空。
fn normalize_rail_command(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim_end();
    if trimmed.trim().is_empty() {
        return Err(crate::tr(
            "The rail needs a command to write, such as /tp @p ~ ~3.7 ~-1 0 0.",
            "铺听点轨道要填一条命令，例如 /tp @p ~ ~3.7 ~-1 0 0。",
        )
        .to_string());
    }
    Ok(trimmed.to_string())
}

pub fn build(song: &Song, opts: &HalfTickOptions) -> Result<(HalfTickReport, SpongeSchematic), String> {
    let framework = normalize_framework_block(&opts.framework_block)?;
    let lift = if opts.listener_rail { RAIL_LIFT } else { 0 };
    let rail_command = if opts.listener_rail {
        normalize_rail_command(&opts.rail_command)?
    } else {
        String::new()
    };
    let plane = EventPlane::build(song, opts.include_locked);
    let ticks = by_game_tick(&plane.events);
    let voices = ticks.iter().map(|(_, notes)| notes.len()).max().unwrap_or(0);
    let compensation_cells = ZONES.iter().map(|z| z.delay).max().unwrap_or(0);
    let total_cells = (plane.last_gt as usize / 2 + 1).max(1);
    let cells = total_cells + compensation_cells;
    let height = ROW_ODD_Y + 1 + lift;
    let length = FIRST_NOTE_Z + 2 * (cells as i32 - 1) + 1;
    let mut schem = SpongeSchematic::new(WIDTH, length, height)?
        .with_data_version(DATA_VERSION_4903);

    // 轨道先铺、机器后压：两层要是在同一格打架，与样板逐格对照时会当场暴出来。
    let rail = if opts.listener_rail {
        build_rail(&mut schem, &framework, length, cells, &rail_command)?
    } else {
        RailPlan::default()
    };
    build_input_buses(&mut schem, &framework, lift)?;
    build_switch(&mut schem, &framework, lift)?;
    build_backbone(&mut schem, cells, &framework, lift)?;

    let slots = build_slots(lift);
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
                let cell = (s.x, s.y, note_z(s));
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
            let y = slot.y;
            let z = note_z(slot);
            taken.insert((slot.x, y, z));
            set(&mut schem, Pos::new(slot.x, y, z), &note_state(note))?;
            set(&mut schem, Pos::new(slot.x, y - 1, z), instrument_block(note.instrument))?;
            set(&mut schem, Pos::new(slot.x, y - 2, z), &framework)?;
            alloc.absorb(slot, want_volume, want_pan);
        }
    }

    let stats = census(&schem, &framework, lift);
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
        listener_rail: opts.listener_rail,
        rail_lift: lift,
        rail_command,
        rail_cells: rail.cells,
        rail_command_blocks: rail.command_blocks,
        rail_entities: schem.entities().len(),
        format: opts.format,
        input_y: [row_y(false, lift), row_y(true, lift)],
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
    let (mut report, schem) = build(song, opts)?;
    let format = format_of_path(path);
    match format {
        HalfTickFormat::Schem => schem.write_to(path)?,
        HalfTickFormat::Litematic => write_litematic(song, &schem, path)?,
    }
    report.format = format;
    Ok(report)
}

/// 同一张网格写成 `.litematic`：单区域、原点在 (0,0,0)，命令方块跟着进 `TileEntities`。
/// 区域名与文档名都取曲名，投影界面里认得出是哪首。
fn write_litematic(song: &Song, schem: &SpongeSchematic, path: &Path) -> Result<(), String> {
    let name = doc_name(song);
    let doc = crate::litematic::Litematic {
        r#gen: crate::litematic::Generation::Modern,
        data_version: Some(schem.data_version()),
        name: name.clone(),
        author: song.meta.author.clone(),
        description: String::new(),
        regions: vec![crate::litematic::Region::from_sponge(name, schem)?],
        now_ms: now_ms(),
    };
    let bytes = crate::litematic::write(&doc)?;
    std::fs::write(path, bytes).map_err(|e| {
        crate::tr(
            &format!("Failed to write litematic: {e}"),
            &format!("写入 litematic 失败: {e}"),
        )
        .to_string()
    })
}

fn doc_name(song: &Song) -> String {
    if !song.meta.name.is_empty() {
        return song.meta.name.clone();
    }
    song.filename
        .as_ref()
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .unwrap_or("20Hz straight track")
        .to_string()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// 每个 game tick 可用的音槽：31 根组列 × 3 格 × 两条排。最外侧那格越出 91 列，
/// 直接删掉（用户游戏里也是删的），所以是 91 槽而不是 93。
fn build_slots(lift: i32) -> Vec<Slot> {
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
                    let y = row_y(odd, lift);
                    // 耳位跟着整机抬同样的格数，dy 因而与不抬时逐字相同：配器不会因轨道而变。
                    let dy = y as f64 + 0.5 - (EAR_Y + lift as f64);
                    let distance = ((rel * rel) as f64 + dy * dy).sqrt();
                    out.push(Slot {
                        zone: zone_index,
                        x,
                        y,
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

/// 两条音符排的实际高度：开轨道时整体抬高 `lift` 格，低三层留给听点轨道。
fn row_y(odd: bool, lift: i32) -> i32 {
    if odd {
        ROW_ODD_Y + lift
    } else {
        ROW_EVEN_Y + lift
    }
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
fn build_input_buses(s: &mut SpongeSchematic, framework: &str, lift: i32) -> Result<(), String> {
    let seams = seams();
    for odd in [false, true] {
        let y = row_y(odd, lift);
        for x in 0..WIDTH {
            set(s, Pos::new(x, y - 1, INPUT_Z), framework)?;
            if let Some((_, facing)) = seams.iter().find(|(sx, _)| *sx == x) {
                set(s, Pos::new(x, y, INPUT_Z), &repeater(facing))?;
                continue;
            }
            let north = x == CENTRE_X && !odd;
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
/// 开轨道时整根柱子跟着抬高 `lift` 格，底下让给轨道与楼梯。
fn switch_pos(x: i32, y: i32, z: i32, lift: i32) -> Pos {
    Pos::new(x + SWITCH_X, y + 1 + lift, z)
}

fn put_switch(
    s: &mut SpongeSchematic,
    x: i32,
    y: i32,
    z: i32,
    lift: i32,
    state: &str,
) -> Result<(), String> {
    set(s, switch_pos(x, y, z, lift), state)
}

fn put_switch_wire(
    s: &mut SpongeSchematic,
    x: i32,
    y: i32,
    z: i32,
    lift: i32,
    east: Link,
    north: Link,
    south: Link,
    west: Link,
) -> Result<(), String> {
    set(s, switch_pos(x, y, z, lift), &wire_links(east, north, south, west))
}

fn build_switch(s: &mut SpongeSchematic, framework: &str, lift: i32) -> Result<(), String> {
    for z in 0..5 {
        put_switch(s, 14, 0, z, lift, framework)?;
    }
    put_switch(s, 12, 1, 1, lift, SWITCH_BUTTON)?;
    put_switch(s, 13, 1, 1, lift, framework)?;
    put_switch_wire(s, 14, 1, 1, lift, Link::None, Link::None, Link::Side, Link::Up)?;
    put_switch_wire(s, 14, 1, 2, lift, Link::None, Link::Side, Link::Side, Link::None)?;
    put_switch_wire(s, 14, 1, 3, lift, Link::None, Link::Side, Link::Side, Link::None)?;
    put_switch(s, 14, 1, 4, lift, &repeater("north"))?;

    put_switch(s, 13, 2, 0, lift, framework)?;
    put_switch_wire(s, 13, 2, 1, lift, Link::Side, Link::Up, Link::None, Link::None)?;
    put_switch_wire(s, 13, 3, 0, lift, Link::Up, Link::None, Link::Side, Link::None)?;
    put_switch(s, 14, 3, 0, lift, framework)?;
    put_switch_wire(s, 14, 4, 0, lift, Link::None, Link::None, Link::Up, Link::Side)?;
    for z in 1..5 {
        put_switch(s, 14, 4, z, lift, framework)?;
    }

    put_switch_wire(s, 14, 5, 1, lift, Link::None, Link::Side, Link::Side, Link::None)?;
    put_switch(s, 14, 5, 2, lift, SWITCH_PISTON)?;
    put_switch(s, 14, 5, 3, lift, SWITCH_REDSTONE_BLOCK)?;
    Ok(())
}

fn build_backbone(
    s: &mut SpongeSchematic,
    cells: usize,
    framework: &str,
    lift: i32,
) -> Result<(), String> {
    for zone in &ZONES {
        for cell in 0..cells {
            let repeater_z = FIRST_REPEATER_Z + 2 * cell as i32;
            let note_z = FIRST_NOTE_Z + 2 * cell as i32;
            for odd in [false, true] {
                let y = row_y(odd, lift);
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

/// 轨道自己的计数，只为报告用。
#[derive(Default)]
struct RailPlan {
    cells: usize,
    command_blocks: usize,
}

/// 铺一格轨道并记账。
fn lay(
    out: &mut RailPlan,
    s: &mut SpongeSchematic,
    x: i32,
    y: i32,
    z: i32,
    state: &str,
) -> Result<(), String> {
    out.cells += 1;
    set(s, Pos::new(x, y, z), state)
}

/// 听点轨道：地板、命令方块链、接回进线柱的楼梯，逐格照用户 26.2 那份样板。
///
/// 只占 y=0..3 这三层（整机已被抬高 `RAIL_LIFT` 格，音符排在 y=4/8），命令方块落在
/// y=1 的奇数 z 上，正好与音符列同一列；每一颗都挂一条 [`BlockEntity::command`]，
/// 命令串按界面里填的原样写。
fn build_rail(
    s: &mut SpongeSchematic,
    framework: &str,
    length: i32,
    cells: usize,
    command: &str,
) -> Result<RailPlan, String> {
    let mut out = RailPlan::default();

    // 地板：贴着轨道柱一路铺到尾部，轨道上的方块全踩它。
    for z in RAIL_HEAD_Z..length {
        lay(&mut out, s, RAIL_X, RAIL_FLOOR_Y, z, framework)?;
    }
    // 链首两格垫块，再一撇粉接住楼梯。
    for x in [RAIL_X - 1, RAIL_X] {
        lay(&mut out, s, x, RAIL_Y, RAIL_HEAD_Z - 1, framework)?;
    }
    lay(
        &mut out,
        s,
        RAIL_X,
        RAIL_Y,
        RAIL_HEAD_Z,
        &wire_links(Link::None, Link::Up, Link::Side, Link::None),
    )?;
    for z in [RAIL_HEAD_Z + 1, RAIL_HEAD_Z + 2] {
        lay(&mut out, s, RAIL_X, RAIL_Y, z, &repeater("north"))?;
    }
    // 链身：奇数 z 放命令方块（与音符列同列），偶数 z 放中继器续信号，一路到最后一列。
    let last_note_z = FIRST_NOTE_Z + 2 * (cells as i32 - 1);
    for z in (FIRST_NOTE_Z..=last_note_z).step_by(2) {
        lay(&mut out, s, RAIL_X, RAIL_Y, z, RAIL_COMMAND_BLOCK)?;
        s.entity(BlockEntity::command(
            crate::sponge::Pos::new(RAIL_X, RAIL_Y, z),
            command,
        ))?;
        out.command_blocks += 1;
        if z < last_note_z {
            lay(&mut out, s, RAIL_X, RAIL_Y, z + 1, &repeater("north"))?;
        }
    }
    // 楼梯：从进线柱那一格粉往下三级，把轨道挂到开关的输出上。
    lay(
        &mut out,
        s,
        RAIL_X,
        RAIL_Y + 1,
        RAIL_HEAD_Z - 1,
        &wire_links(Link::None, Link::None, Link::Side, Link::Side),
    )?;
    lay(
        &mut out,
        s,
        RAIL_X - 1,
        RAIL_Y + 1,
        RAIL_HEAD_Z - 2,
        framework,
    )?;
    lay(
        &mut out,
        s,
        RAIL_X - 1,
        RAIL_Y + 1,
        RAIL_HEAD_Z - 1,
        &wire_links(Link::Side, Link::Up, Link::None, Link::None),
    )?;
    lay(
        &mut out,
        s,
        RAIL_X - 1,
        RAIL_Y + 2,
        RAIL_HEAD_Z - 2,
        &wire_links(Link::Up, Link::None, Link::Side, Link::None),
    )?;
    Ok(out)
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

fn census(s: &SpongeSchematic, framework: &str, lift: i32) -> Census {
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
                        if x == CENTRE_X && y == row_y(false, lift) && z == INPUT_Z - 1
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
        let slots = build_slots(0);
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

    /// 样板 `command_block_v2.litematic` 是 91×9×28，也就是 11 个音符列，
    /// 所以对照用的谱要正好铺出这么长。
    fn rail_song() -> Song {
        song(20.0, &[(0, 0, 0, 45), (2, 0, 0, 50), (14, 0, 0, 43), (15, 0, 0, 55)])
    }

    fn rail_opts(command: &str, framework: &str) -> HalfTickOptions {
        HalfTickOptions {
            listener_rail: true,
            rail_command: command.to_string(),
            framework_block: framework.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn the_rail_reproduces_the_sampled_cells() {
        let (r, schem) = build(&rail_song(), &rail_opts(DEFAULT_RAIL_COMMAND, "minecraft:barrier")).unwrap();
        assert_eq!(r.size, [91, ROW_ODD_Y + 1 + RAIL_LIFT, 28]);
        assert_eq!(r.rail_lift, RAIL_LIFT);
        // 地板：y=0 从 z=4 一路铺到尾部。
        for z in RAIL_HEAD_Z..28 {
            assert_eq!(state(&schem, 45, 0, z).as_deref(), Some("minecraft:barrier"), "地板 z={z}");
        }
        assert_eq!(state(&schem, 44, 1, 3).as_deref(), Some("minecraft:barrier"));
        assert_eq!(state(&schem, 45, 1, 3).as_deref(), Some("minecraft:barrier"));
        assert_eq!(
            state(&schem, 45, 1, 4).as_deref(),
            Some(wire_links(Link::None, Link::Up, Link::Side, Link::None).as_str())
        );
        for z in [5, 6] {
            assert_eq!(state(&schem, 45, 1, z).as_deref(), Some(repeater("north").as_str()), "链首 z={z}");
        }
        // 链身：奇数 z 命令方块、偶数 z 中继器，最后一格是命令方块而不是中继器。
        for z in (FIRST_NOTE_Z..28).step_by(2) {
            assert_eq!(
                state(&schem, 45, 1, z).as_deref(),
                Some(RAIL_COMMAND_BLOCK),
                "命令方块 z={z}"
            );
            if z + 1 < 28 {
                assert_eq!(
                    state(&schem, 45, 1, z + 1).as_deref(),
                    Some(repeater("north").as_str()),
                    "续信号 z={}",
                    z + 1
                );
            }
        }
        // 楼梯：从进线柱那格往下三级接回开关。
        assert_eq!(
            state(&schem, 45, 2, 3).as_deref(),
            Some(wire_links(Link::None, Link::None, Link::Side, Link::Side).as_str())
        );
        assert_eq!(state(&schem, 44, 2, 2).as_deref(), Some("minecraft:barrier"));
        assert_eq!(
            state(&schem, 44, 2, 3).as_deref(),
            Some(wire_links(Link::Side, Link::Up, Link::None, Link::None).as_str())
        );
        assert_eq!(
            state(&schem, 44, 3, 2).as_deref(),
            Some(wire_links(Link::Up, Link::None, Link::Side, Link::None).as_str())
        );
        assert_eq!(r.rail_cells, 24 + 2 + 1 + 2 + 11 + 10 + 4);
        // 逐格写死的这份与按列数算的那份得是同一批格子。
        let golden = rail_cells_expected(11, "minecraft:barrier");
        assert_eq!(golden.len(), r.rail_cells);
        for (x, y, z, want) in &golden {
            assert_eq!(state(&schem, *x, *y, *z).as_deref(), Some(want.as_str()), "轨道格 ({x},{y},{z})");
        }
    }

    #[test]
    fn the_rail_survives_the_machine_that_is_pressed_on_top_of_it() {
        // 轨道先铺、机器后压，所以逐格对照就是打架检测：上一条绿了才谈得上这条。
        let (r, schem) = build(&rail_song(), &rail_opts(DEFAULT_RAIL_COMMAND, "minecraft:barrier")).unwrap();
        assert_eq!(r.rail_command_blocks, 11);
        assert_eq!(r.rail_entities, 11);
        let mut cells = 0;
        for e in schem.entities() {
            cells += 1;
            assert_eq!((e.pos.x, e.pos.y, e.pos.z), (45, 1, e.pos.z));
            assert_eq!(e.pos.z % 2, 1, "命令方块只该落在奇数 z 上");
            assert_eq!(state(&schem, e.pos.x, e.pos.y, e.pos.z).as_deref(), Some(RAIL_COMMAND_BLOCK));
            let command = e
                .tags
                .iter()
                .find(|(name, _)| name == "Command")
                .and_then(|(_, tag)| match tag {
                    crate::sponge::EntityTag::Str(s) => Some(s.as_str()),
                    _ => None,
                })
                .expect("每颗命令方块都要带 Command");
            assert_eq!(command, DEFAULT_RAIL_COMMAND);
        }
        assert_eq!(cells, r.rail_command_blocks);
    }

    #[test]
    fn the_rail_survives_a_song_that_fills_the_grid() {
        // 上面那条按用户样板逐格写死，这条只管一件事：音符再密也不许把轨道压掉。
        let dense: Vec<(u32, u32, u8, u8)> = (0..60u32)
            .flat_map(|t| (0..20u32).map(move |l| (t, l, (l % 16) as u8, 33 + ((t + l) % 25) as u8)))
            .collect();
        let (r, schem) = build(&song(20.0, &dense), &rail_opts(DEFAULT_RAIL_COMMAND, "minecraft:barrier")).unwrap();
        let (width, height, length) = (r.size[0], r.size[1], r.size[2]);
        assert!(width == 91 && height == ROW_ODD_Y + 1 + RAIL_LIFT);
        let cells = ((length - FIRST_NOTE_Z - 1) / 2 + 1) as usize;
        assert_eq!(r.notes, 60 * 20);
        for (x, y, z, want) in rail_cells_expected(cells, "minecraft:barrier") {
            assert_eq!(state(&schem, x, y, z).as_deref(), Some(want.as_str()), "轨道格 ({x},{y},{z})");
        }
        // 地板 2 列 + 链身 2 列，外加链首垫块、链首两根和楼梯四级共 10 格。
        assert_eq!(r.rail_cells, cells * 4 + 10);
        assert_eq!(r.rail_command_blocks, cells);
        assert_eq!(r.rail_entities, cells);
    }

    /// 轨道该占的格子，按音符列数算：地板一路到尾部、链身一列命令方块夹一列中继器、
    /// 外加链首两格垫块与楼梯四级。11 列那一档与用户样板逐格相同（见上两条）。
    fn rail_cells_expected(cells: usize, framework: &str) -> Vec<(i32, i32, i32, String)> {
        let length = FIRST_NOTE_Z + 2 * (cells as i32 - 1) + 1;
        let last = FIRST_NOTE_Z + 2 * (cells as i32 - 1);
        let mut out = Vec::new();
        for z in RAIL_HEAD_Z..length {
            out.push((RAIL_X, RAIL_FLOOR_Y, z, framework.to_string()));
        }
        for x in [RAIL_X - 1, RAIL_X] {
            out.push((x, RAIL_Y, RAIL_HEAD_Z - 1, framework.to_string()));
        }
        out.push((
            RAIL_X,
            RAIL_Y,
            RAIL_HEAD_Z,
            wire_links(Link::None, Link::Up, Link::Side, Link::None),
        ));
        for z in [RAIL_HEAD_Z + 1, RAIL_HEAD_Z + 2] {
            out.push((RAIL_X, RAIL_Y, z, repeater("north")));
        }
        for z in (FIRST_NOTE_Z..=last).step_by(2) {
            out.push((RAIL_X, RAIL_Y, z, RAIL_COMMAND_BLOCK.to_string()));
            if z < last {
                out.push((RAIL_X, RAIL_Y, z + 1, repeater("north")));
            }
        }
        out.push((
            RAIL_X,
            RAIL_Y + 1,
            RAIL_HEAD_Z - 1,
            wire_links(Link::None, Link::None, Link::Side, Link::Side),
        ));
        out.push((RAIL_X - 1, RAIL_Y + 1, RAIL_HEAD_Z - 2, framework.to_string()));
        out.push((
            RAIL_X - 1,
            RAIL_Y + 1,
            RAIL_HEAD_Z - 1,
            wire_links(Link::Side, Link::Up, Link::None, Link::None),
        ));
        out.push((
            RAIL_X - 1,
            RAIL_Y + 2,
            RAIL_HEAD_Z - 2,
            wire_links(Link::Up, Link::None, Link::Side, Link::None),
        ));
        out
    }

    #[test]
    fn the_barriers_of_the_rail_follow_the_framework_block() {
        for block in ["minecraft:barrier", "minecraft:stone", "minecraft:moss_block"] {
            let (_, schem) = build(&chord(1), &rail_opts(DEFAULT_RAIL_COMMAND, block)).unwrap();
            assert_eq!(state(&schem, 45, 0, 10).as_deref(), Some(block), "地板跟框架走");
            assert_eq!(state(&schem, 44, 2, 2).as_deref(), Some(block), "楼梯垫块跟框架走");
        }
    }

    #[test]
    fn raising_the_machine_for_the_rail_does_not_move_a_single_note() {
        let (off, off_schem) = build(&rail_song(), &HalfTickOptions::default()).unwrap();
        let (on, on_schem) = build(&rail_song(), &rail_opts(DEFAULT_RAIL_COMMAND, "minecraft:barrier")).unwrap();
        assert_eq!(off.size[1] + RAIL_LIFT, on.size[1]);
        assert_eq!(off.size[2], on.size[2], "抬升不该改长度");
        assert_eq!(off.size[0], on.size[0]);
        let flat = |s: &SpongeSchematic| -> Vec<(i32, i32)> {
            note_positions(s).into_iter().map(|(x, _, z)| (x, z)).collect()
        };
        assert_eq!(flat(&off_schem), flat(&on_schem));
        assert_eq!(off.dropped_no_slot, on.dropped_no_slot);
        assert_eq!(off.voices, on.voices);
        assert_eq!(off.notes, on.notes);
        // 轨道自己带四格粉（链首一格加楼梯三级），机器那一层的粉该一格不多。
        assert_eq!(on.wire_cells, off.wire_cells + 4);
        assert!(on.longest_wire <= DUST_BUDGET, "最长段 {}", on.longest_wire);
        // 链首两根 + 命令方块之间十根。
        assert_eq!(on.repeaters, off.repeaters + 12);
        // 耳位跟着一起抬高，所以音量/声道误差与翻反颗数逐位相同。
        assert_eq!(off.mean_volume_error.to_bits(), on.mean_volume_error.to_bits());
        assert_eq!(off.mean_pan_error.to_bits(), on.mean_pan_error.to_bits());
        assert_eq!(off.side_mismatch, on.side_mismatch);
    }

    #[test]
    fn a_rail_without_a_command_is_refused() {
        for raw in ["", "   "] {
            let err = preview(&chord(1), &rail_opts(raw, "minecraft:barrier")).unwrap_err();
            assert!(err.contains("command") || err.contains("命令"), "{err}");
        }
        // 不勾轨道时那句空命令根本不该被检查。
        let r = preview(
            &chord(1),
            &HalfTickOptions { listener_rail: false, rail_command: String::new(), ..Default::default() },
        )
        .unwrap();
        assert_eq!(r.rail_cells, 0);
        assert_eq!(r.rail_entities, 0);
        assert_eq!(r.size[1], ROW_ODD_Y + 1);
        // 填进去的串原样落进命令方块，前导 `/` 有没有都照抄。
        let (r, _) = build(&chord(1), &rail_opts("tp @p ~ ~3 ~-1 0 0", "minecraft:barrier")).unwrap();
        assert_eq!(r.rail_command, "tp @p ~ ~3 ~-1 0 0");
    }

    fn gunzip(bytes: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut raw = Vec::new();
        flate2::read::GzDecoder::new(bytes).read_to_end(&mut raw).unwrap();
        raw
    }

    #[test]
    fn the_path_suffix_decides_which_format_lands_on_disk() {
        let dir = std::env::temp_dir().join(format!("nbs_half_tick_rail_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 界面填的是投影，落盘路径却是 .schem —— 以后缀为准，内容必须对得上名字。
        let opts = HalfTickOptions { format: HalfTickFormat::Litematic, ..rail_opts(DEFAULT_RAIL_COMMAND, "minecraft:barrier") };

        let schem_path = dir.join("rail.schem");
        let r = export(&rail_song(), &schem_path, &opts).unwrap();
        assert_eq!(r.format, HalfTickFormat::Schem);
        let bytes = std::fs::read(&schem_path).unwrap();
        assert_eq!(&bytes[..2], &[0x1f, 0x8b], ".schem 得是 gzip");
        let root = crate::nbt::parse(&gunzip(&bytes)).unwrap();
        let sch = root.get("Schematic").unwrap();
        // v3 把 BlockEntities 放在 Blocks 复合标签里（和已验真机能读进的 MAESTRO 一致）。
        let bes = sch.get("Blocks").unwrap().get("BlockEntities").unwrap().as_list().unwrap();
        assert_eq!((bes.0, bes.1.len()), (10, 11), "11 颗命令方块要进 BlockEntities");
        let first = &bes.1[0];
        assert_eq!(
            first.get("Id").and_then(crate::nbt::Value::as_str),
            Some("minecraft:command_block")
        );
        assert_eq!(
            first.get("Data").and_then(|d| d.get("Command")).and_then(crate::nbt::Value::as_str),
            Some(DEFAULT_RAIL_COMMAND)
        );

        let lit_path = dir.join("rail.litematic");
        let r = export(&rail_song(), &lit_path, &opts).unwrap();
        assert_eq!(r.format, HalfTickFormat::Litematic);
        let bytes = std::fs::read(&lit_path).unwrap();
        assert_eq!(&bytes[..2], &[0x1f, 0x8b], ".litematic 也得是 gzip");
        let root = crate::nbt::parse(&gunzip(&bytes)).unwrap();
        let regions = root.get("Regions").unwrap().fields().unwrap();
        let region = &regions[0].1;
        let tiles = region.get("TileEntities").unwrap().as_list().unwrap();
        assert_eq!((tiles.0, tiles.1.len()), (10, 11), "命令方块要跟着进 TileEntities");
        let te = &tiles.1[0];
        assert_eq!(
            te.get("Command").and_then(crate::nbt::Value::as_str),
            Some(DEFAULT_RAIL_COMMAND)
        );
        assert_eq!(te.get("y").and_then(crate::nbt::Value::as_i32), Some(1));
        let size: Vec<i32> = region
            .get("Size")
            .unwrap()
            .fields()
            .unwrap()
            .iter()
            .filter_map(|(_, v)| v.as_i32().or_else(|| v.as_i64().map(|i| i as i32)))
            .collect();
        assert!(size.iter().map(|v| v.abs()).eq([91, 9, 28]), "区域尺寸 {size:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
