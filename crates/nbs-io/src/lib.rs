//! `nbs-io` — E 模块：导入导出与持久化。
//!
//! - [`midi`]          SMF MIDI 导入/导出（量化公式对齐原版 `import_midi.gml`）
//! - [`pattern`]       `.nbp` 选区片段（含 zlib+base64 剪贴板兼容）
//! - [`schematic`]     `.schematic` / 结构方块 `.nbt`（大端 NBT + gzip）
//! - [`machine`]       机器布局的时间轴底层：`.nbs` → game tick 平面 → 平行道分配
//! - [`half_tick`]     自家 20Hz 七区直轨：恒定 91 列，横距同时换音量与声道，不镜像
//! - [`sponge`]        通用 Sponge v3 `.schem` 写出器（机器布局无关，palette 动态登记）
//! - [`maestro`]       MAESTRO 音乐机节目单（`.schem`，需已建好的机体才出声）
//! - [`fractal`]       nbs-fractal 机体投影（`.litematic`，里面没有时钟也没有电源，喂电自己接）
//! - [`litematic`]     自写的 Litematica 写出器（多子区域 + 箱内物品，给编码唱片那一档用）
//! - [`datapack`]      Minecraft 数据包（mcfunction + 二分 tick 查找树）
//! - [`disc_chest`]    唱片工坊那一档的编码唱片数据箱（`.litematic`，需已建好的机体才出声）
//! - [`image_export`]  PNG 谱面导出
//! - [`fx_video`]      特效视频导出（透明背景）的选项与子进程命令行约定
//! - [`prefs`]         JSON 偏好、最近文件、原子保存、自动备份

pub mod audio_export;
pub mod datapack;
pub mod disc_chest;
pub mod fractal;
pub mod fx_video;
pub mod half_tick;
pub mod image_export;
pub mod litematic;
pub mod machine;
pub mod maestro;
pub mod mc_export;
pub mod midi;
mod midi_decay;
pub mod midi_enhanced;
pub mod midi_gm;
mod midi_miau;
pub mod midi_preview;
mod midi_voices;
pub mod nbt;
pub mod pattern;
pub mod prefs;
pub mod schematic;
pub mod sponge;
pub mod transcription;

// ---- 多语言。原版 GML 的 `language` 是全局变量，深层脚本（导入导出、错误
// 消息）照样读它；开关住在最底层的 nbs-core，IO 侧文案统一写 tr(英文, 中文)。

pub use nbs_core::{lang, set_language, tr};

#[cfg(test)]
pub(crate) static TEST_LANG_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

pub use disc_chest::{
    export as export_disc_chest, preview as preview_disc_chest, DiscChestOptions,
    DiscChestReport, Machine as DiscChestMachine, Timing as DiscChestTiming,
};
pub use fractal::{
    export as export_fractal, preview as preview_fractal, FractalLayout, FractalOptions,
    FractalReport,
};
pub use half_tick::{
    build as build_half_tick, export as export_half_tick, preview as preview_half_tick,
    HalfTickFormat, HalfTickOptions, HalfTickReport, SlotScore, DEFAULT_RAIL_COMMAND,
};
pub use image_export::{export_png, render_image, ImageOptions};
pub use fx_video::{
    default_ids as fx_video_default_ids, FxVideoOptions, FX_VIDEO_EXPORT_FLAG,
    FX_VIDEO_OUTPUT_NAME, FX_VIDEO_PROGRESS_PREFIX, FX_VIDEO_RAW_NAME,
};
pub use maestro::{
    export as export_maestro, preview as preview_maestro, MaestroOptions, MaestroReport, TimingMode,
};
pub use midi::{
    export_midi, export_midi_bytes, import_midi_bytes, import_midi_data, import_midi_path,
    parse_midi, MidiData, MidiEvent, MidiImportOptions, MidiImportPrefs, MidiPart, MidiTrack,
};
pub use midi_enhanced::{
    import_midi_enhanced, sustain_candidate_tracks, track_length_stats, ChannelCombination,
    EnhancedImportReport, EnhancedMidiOptions, InstrumentSubstitution, MidiSlot, RangeMode,
    SustainDensity, SustainMode, TrackLengthStats,
};
pub use midi_gm::{MidiDrum, MidiGmPersist, MidiGmTable, MidiPatch, MIDI_DRUMS, MIDI_PATCHES};
pub use pattern::{
    compress_code, decompress_code, export_pattern, export_pattern_bytes, import_pattern,
    parse_pattern, Pattern, PAT_VERSION,
};
pub use prefs::{autosave, list_autosaves, save_song_atomic, Preferences};
pub use schematic::{
    block_display_name, block_get_ins, build_nbt, calc_size, calculate_stats, command_export_check,
    default_ins_block, export_check, export_guard, export_schematic, id_isblock, import_bytes,
    import_schematic, inspect_bytes, inspect_schematic, instrument_block_menu, misc_block_menu,
    namespaced_id, open_guard, schematic_height, schematic_length, schematic_width, tempo_to_mode,
    BlockMenuSection, Built, ExportCheck, ImportError, McBlock, SchematicImport, SchematicInfo,
    SchematicOptions, SchematicSize, SchematicStats, INSTRUMENT_BLOCKS, INS_COUNT, MAX_HEI,
    MAX_LEN, MAX_WID,
};
