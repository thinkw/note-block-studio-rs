//! 特效视频导出（透明背景）：界面 + 子进程跑器。
//!
//! 渲染管线本体在 nbs-app（只有那边依赖 eframe），所以这扇窗起的是**本 exe 的子进程**：
//! `nbs-rust --export-fx-video <song> <产物完整路径> --spec <json>`。参数由
//! [`nbs_io::FxVideoOptions`] 自己序列化，两端共用一份字段定义；进度走 stdout 上
//! 每帧一行的 `fxv-progress <已写> <总数>`，其余行当日志尾巴收着。
//!
//! 产物文件名每次导出都现弹一次系统的保存框（`DialogAction::PickFxVideoSaveAs`）：
//! 目录和名字都由用户在那一格里定，覆盖不覆盖由系统框自己问，所以同目录里不会
//! 悄悄盖掉上一个。点「导出」只负责校验 + 弹框，**真起进程在确认之后**
//! （`commands.rs` 的 `DialogConfirm`），取消整条链是空操作。
//!
//! 两处必须留神：
//! - 起子进程前先 `save_prefs()`。子进程开机读的就是首选项里那份特效参数，不落盘的
//!   话界面上刚改的勾它看不见（「刚刚那下你没开原版方块」就是这个坑）。
//! - 渲染的是**当前内存里**的曲子，所以先把曲子原样写一份临时副本给子进程读，
//!   免得一跑跑的是上次保存的旧版本。副本在跑完（成功/失败/取消）后删掉。

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Child, Command as ProcCommand, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{ProgressBar, RichText, TextEdit, Ui};
use nbs_core::tr;

use crate::commands::Command;
use crate::state::{DialogAction, EditorState};

/// 界面上能勾的特效：`(id, 英文, 中文)`。id 要和渲染端 `FxStack::ids()` 对上，
/// 对不上的渲染端只打一句「不认识特效」，画面里不会多出东西。
pub const EFFECTS: &[(&str, &str, &str)] = &[
    ("synthesia", "Piano waterfall", "钢琴瀑布"),
    ("block_row", "Note block row", "方块排"),
    ("pan_slots", "Pan slots", "声道方块"),
];

/// 日志尾巴最多留几行。进度行不进这里（每帧一条，会把有用的挤掉）。
const LOG_CAP: usize = 24;

#[derive(Debug)]
enum Msg {
    Progress { written: usize, total: usize },
    Log(String),
    Done(Result<(), String>),
}

/// 一扇窗跑一次的当场状态：子进程回来的帧数、日志、能不能取消。
#[derive(Default)]
pub struct FxVideoRun {
    busy: bool,
    written: usize,
    total: usize,
    status: String,
    error: Option<String>,
    log: VecDeque<String>,
    target: Option<PathBuf>,
    temp: Option<PathBuf>,
    started: Option<Instant>,
    rx: Option<Receiver<Msg>>,
    cancel: Arc<AtomicBool>,
}

impl FxVideoRun {
    /// 正在跑：界面上把参数摁住，只留「取消」。
    pub fn busy(&self) -> bool {
        self.busy
    }

    fn push_log(&mut self, line: String) {
        if self.log.back().map(String::as_str) == Some(line.as_str()) {
            return; // 同一句重复刷不值得占位
        }
        if self.log.len() >= LOG_CAP {
            self.log.pop_front();
        }
        self.log.push_back(line);
    }

    fn begin(&mut self) {
        self.written = 0;
        self.total = 0;
        self.status = String::new();
        self.error = None;
        self.log.clear();
        self.target = None;
    }
}

/// 渲染端每写一帧打一行进度，其余（`FX:`、`完成：`、中止原因）都当日志。
fn parse_msg(line: &str) -> Msg {
    if let Some(rest) = line.strip_prefix(nbs_io::FX_VIDEO_PROGRESS_PREFIX) {
        let mut it = rest.trim().split_whitespace();
        if let (Some(Ok(written)), Some(Ok(total))) = (
            it.next().map(str::parse::<usize>),
            it.next().map(str::parse::<usize>),
        ) {
            return Msg::Progress { written, total };
        }
    }
    Msg::Log(line.to_string())
}

/// 当前曲子（含未保存更改）能导到的秒数：曲终再加播放侧那点收尾余量。
pub fn song_seconds(state: &EditorState) -> f64 {
    let song = &state.doc.song;
    let ticks = f64::from(song.song_length()) + nbs_audio::scheduler::END_STOP_MARGIN_TICKS;
    ticks / f64::from(song.meta.tempo).max(0.01)
}

/// 「导出」那一下：校验参数、确认 ffmpeg，然后弹系统的保存框。**这里还不起进程**——
/// 路径是用户在那一格里选的，选完（`commands.rs` 的 `DialogConfirm`）才走 [`start`]。
pub fn request_export(state: &mut EditorState) {
    if state.fx_video.busy {
        return;
    }
    let seconds = song_seconds(state);
    if let Err(e) = state.fx_video_options.validate(seconds) {
        return reject(state, e);
    }
    if state.fx_video_options.ffmpeg.trim().is_empty() {
        return reject(
            state,
            tr(
                "Point at an ffmpeg build first - without it nothing can be encoded.",
                "先指一个 ffmpeg（「自动找」一般就能填上）——没有它编不出成片。",
            )
            .to_string(),
        );
    }
    state.emit(Command::OpenDialog(DialogAction::PickFxVideoSaveAs));
}

/// 保存框的起始路径：上次导出选到哪，这次就从哪起；还没导过就看当前这首 .nbs 在哪。
/// 给的是**完整路径**，因为 `FileDialog::for_action` 就从里面取目录和默认词干。
pub fn dialog_initial(state: &EditorState) -> Option<PathBuf> {
    let last = state.fx_video_options.out_file.trim();
    if !last.is_empty() {
        return Some(PathBuf::from(last));
    }
    state.doc.song.filename.clone()
}

/// 曲名是自由文本，先按和临时副本同一张表洗一遍：带个 `/` 或 `:` 会让保存框的
/// 文件名栏直接吃掉后半截。
fn sanitize(name: &str) -> String {
    name.trim().replace(['/', '\\', ':', '*', '?', '"', '<', '>', '|'], "_")
}

/// 进文件名的数字：整数就不带小数点，`60.0` 帧率写成 `60`。
fn num(v: f64) -> String {
    if v == v.trunc() {
        format!("{}", v as i64)
    } else {
        format!("{v}")
    }
}

/// 建议的文件名（含扩展名）：`<曲名>_<起>-<止>s_<fps>fps.mov`。曲名先取 `meta.name`，
/// 没名字退回当前 .nbs 的文件名，两样都没有才用兜底词干；词干截 80 字符，
/// 免得整句话名把文件名栏撑满。
pub fn suggested_name(state: &EditorState) -> String {
    let o = &state.fx_video_options;
    let raw = sanitize(&state.doc.song.meta.name);
    let raw = if raw.is_empty() {
        state
            .doc
            .song
            .filename
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| sanitize(&s.to_string_lossy()))
            .unwrap_or_default()
    } else {
        raw
    };
    let raw = if raw.is_empty() { nbs_io::FX_VIDEO_FALLBACK_STEM.to_string() } else { raw };
    let stem: String = raw.chars().take(80).collect();
    format!("{}_{}-{}s_{}fps.mov", stem, num(o.start), num(o.end), num(o.fps))
}

/// 起子进程（保存框确认之后）。参数不合法、临时副本写不下、进程起不来——都走 `error`，窗口留在原地。
pub fn start(state: &mut EditorState) {
    if state.fx_video.busy {
        return;
    }
    let seconds = song_seconds(state);
    let frames = match state.fx_video_options.validate(seconds) {
        Ok(frames) => frames,
        Err(e) => return reject(state, e),
    };
    let out_file = state.fx_video_options.out_file.trim().to_string();
    if out_file.is_empty() {
        return reject(
            state,
            tr("Pick a file name for the video first.", "先给视频选一个产物路径。").to_string(),
        );
    }
    let out_path = PathBuf::from(&out_file);
    // 目录不在这儿建：保存框只给得出已存在的目录，渲染端那步只是兜手敲命令行的情况。
    // 子进程开机读的就是首选项里那份特效参数，所以先把界面上的改动落盘。
    state.save_prefs();
    let source = match write_source(state) {
        Ok(path) => path,
        Err(e) => return reject(state, e),
    };
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            let _ = std::fs::remove_file(&source);
            return reject(
                state,
                tr(
                    &format!("Cannot locate this executable: {e}"),
                    &format!("找不到自己这个 exe: {e}"),
                )
                .to_string(),
            );
        }
    };
    let args = state
        .fx_video_options
        .cli_args(&source.to_string_lossy(), &out_file);
    let spawned = ProcCommand::new(&exe)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            let _ = std::fs::remove_file(&source);
            return reject(
                state,
                tr(
                    &format!("Cannot start the render process: {e}"),
                    &format!("渲染子进程起不来: {e}"),
                )
                .to_string(),
            );
        }
    };
    let (tx, rx) = std::sync::mpsc::channel::<Msg>();
    let cancel = Arc::new(AtomicBool::new(false));
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        std::thread::spawn(move || pump(out, tx));
    }
    if let Some(err) = child.stderr.take() {
        let tx = tx.clone();
        std::thread::spawn(move || pump(err, tx));
    }
    {
        let tx = tx.clone();
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            let done = match wait(child, &cancel) {
                Ok(status) if status.success() => Ok(()),
                Ok(status) => Err(tr(
                    &format!("The render process exited with {status}."),
                    &format!("渲染子进程退出码 {status}。"),
                )
                .to_string()),
                Err(e) => Err(tr(
                    &format!("Cannot wait for the render process: {e}"),
                    &format!("等不到渲染子进程: {e}"),
                )
                .to_string()),
            };
            let _ = tx.send(Msg::Done(done));
        });
    }
    drop(tx);
    let run = &mut state.fx_video;
    run.begin();
    run.busy = true;
    run.total = frames;
    run.temp = Some(source);
    run.rx = Some(rx);
    run.cancel = cancel;
    run.started = Some(Instant::now());
    // 产物就是用户选的那一个路径，两端不再各拼一次常量。
    run.target = Some(out_path);
    state.set_message(tr(
        &format!("Exporting {frames} frames…"),
        &format!("正在导出 {frames} 帧…"),
    ));
}

/// 用户按「取消」：置标记，进程那侧看到就 kill，收尾走 `Done`（退出码非零）。
pub fn cancel(state: &mut EditorState) {
    if state.fx_video.busy {
        state.fx_video.cancel.store(true, Ordering::Relaxed);
        state.set_message(tr("Cancelling…", "正在取消…"));
    }
}

fn reject(state: &mut EditorState, message: String) {
    let run = &mut state.fx_video;
    run.busy = false;
    run.error = Some(message.clone());
    state.export_status = Some(message.clone());
    state.set_message(message);
}

/// 把界面上这份曲子（含未保存更改）原样写一份临时副本，返回路径。
fn write_source(state: &EditorState) -> Result<PathBuf, String> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let stem = sanitize(&state.doc.song.meta.name);
    let path = std::env::temp_dir().join(format!(
        "nbs-rs-fx-{}-{}-{}.nbs",
        std::process::id(),
        if stem.is_empty() { "song" } else { &stem },
        stamp
    ));
    nbs_core::nbs::save(&path, &state.doc.song, nbs_core::nbs::NBS_VERSION).map_err(|e| {
        tr(
            &format!("Cannot write the temporary song copy: {e}"),
            &format!("临时副本写不下去: {e}"),
        )
        .to_string()
    })?;
    Ok(path)
}

/// 一路（stdout 或 stderr）逐行送进通道；子进程退出时管道自然 EOF。
fn pump<R: Read>(stream: R, tx: Sender<Msg>) {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let text = line.trim_end();
                if !text.is_empty() {
                    let _ = tx.send(parse_msg(text));
                }
            }
        }
    }
}

fn wait(mut child: Child, cancel: &AtomicBool) -> std::io::Result<std::process::ExitStatus> {
    loop {
        match child.try_wait()? {
            Some(status) => return Ok(status),
            None => {
                if cancel.load(Ordering::Relaxed) {
                    child.kill()?;
                    return child.wait();
                }
                std::thread::sleep(Duration::from_millis(120));
            }
        }
    }
}

/// 每帧收一次通道：进度、日志、结束。跑着的时候按 150ms 排下一次重绘。
pub fn poll(state: &mut EditorState, ctx: &egui::Context) {
    let mut finished: Option<Result<(), String>> = None;
    {
        let run = &mut state.fx_video;
        if let Some(rx) = run.rx.take() {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    Msg::Done(result) => finished = Some(result),
                    Msg::Progress { written, total } => {
                        run.written = written;
                        if total > 0 {
                            run.total = total;
                        }
                    }
                    Msg::Log(line) => run.push_log(line),
                }
            }
            run.rx = Some(rx);
        }
    }
    if let Some(result) = finished {
        let target = state
            .fx_video
            .target
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let (status, error) = match &result {
            Ok(()) => (
                Some(
                    tr(&format!("Done → {target}"), &format!("完成 → {target}"))
                        .to_string(),
                ),
                None,
            ),
            Err(e) => (None, Some(e.clone())),
        };
        let run = &mut state.fx_video;
        run.busy = false;
        run.status = status.clone().unwrap_or_default();
        run.error = error.clone();
        if let Some(temp) = run.temp.take() {
            let _ = std::fs::remove_file(temp);
        }
        let text = status.or(error).unwrap_or_default();
        state.export_status = Some(text.clone());
        state.set_message(text);
    }
    if state.fx_video.busy {
        ctx.request_repaint_after(Duration::from_millis(150));
    }
}

/// 窗口正文：起止秒、帧率、启用特效、琴键栏（倍率 + 画不画）、ffmpeg 路径，加进度和日志。
/// 产物路径不在这里填——点「导出」时弹一次系统保存框现选。
/// 底部的「关闭」由 `windows.rs` 的 `footer` 收，和别的导出窗一个样。
pub fn show(state: &mut EditorState, ui: &mut Ui) {
    ui.label(tr(
        "Renders the effect stage to a video with a real transparent background (ProRes 4444, alpha included): drop it over whatever footage in your editor. What is on screen right now - unsaved edits included - is what gets rendered.",
        "把特效舞台导成**真透明背景**的视频（ProRes 4444，带 alpha），丢进剪辑软件压在素材上就行。渲染的是屏幕上这首当前状态的曲子（含未保存更改）。",
    ));
    ui.label(RichText::new(tr(
        "A hidden child process paints frame by frame on a pinned clock, so how fast the machine is never changes the timing.",
        "后台起一个子进程按钉死的时钟逐帧画，导出的快慢不改画面节奏（实时录屏「越录越慢」那个坑在这儿不存在）。",
    ))
    .small()
    .weak());
    ui.separator();

    let seconds = song_seconds(state);
    let busy = state.fx_video.busy();
    let mut export = false;
    let mut abort = false;
    let mut defaults = false;
    let mut pick_ffmpeg = false;
    let mut whole = false;
    let mut to_end = false;
    let mut auto_ffmpeg = false;
    // 界面那条琴键栏的高度（px，含黑键上探那 7px）：导出那扇的倍率是乘在它上面的，
    // 所以「×1」就是「和窗口里播放时一样高」。这里先取出来，块里 `opts` 正可变借着 state。
    let keys_base = state.prefs.piano_scale.max(0.1);
    {
        let opts = &mut state.fx_video_options;
        ui.horizontal(|ui| {
            ui.label(tr("From", "起秒"));
            ui.add(
                egui::DragValue::new(&mut opts.start)
                    .speed(0.1)
                    .range(0.0..=seconds.max(1.0))
                    .suffix(" s"),
            );
            ui.label(tr("To", "止秒"));
            ui.add(
                egui::DragValue::new(&mut opts.end)
                    .speed(0.1)
                    .range(0.0..=seconds.max(1.0))
                    .suffix(" s"),
            );
            if ui.button(tr("Whole song", "整曲")).clicked() {
                whole = true;
            }
            if ui.button(tr("To the end", "到曲终")).clicked() {
                to_end = true;
            }
            ui.label(
                RichText::new(tr(
                    &format!("song ends at {:.2}s", seconds),
                    &format!("曲终 {:.2} 秒", seconds),
                ))
                .small()
                .weak(),
            );
        });
        ui.horizontal(|ui| {
            ui.label(tr("Frame rate", "帧率"));
            ui.add(
                egui::DragValue::new(&mut opts.fps)
                    .speed(1.0)
                    .range(1.0..=240.0)
                    .suffix(" fps"),
            );
            for rate in [24.0, 30.0, 60.0] {
                if ui.button(format!("{rate:.0}")).clicked() {
                    opts.fps = rate;
                }
            }
            ui.label(tr("Width", "宽"));
            ui.add(egui::DragValue::new(&mut opts.width).range(16..=7680).suffix(" px"));
            ui.label(tr("Height", "高"));
            ui.add(egui::DragValue::new(&mut opts.height).range(16..=4320).suffix(" px"));
            ui.label(
                RichText::new(tr(
                    &format!("{} frames", opts.frames()),
                    &format!("≈ {} 帧", opts.frames()),
                ))
                .small()
                .weak(),
            );
        });
        ui.horizontal(|ui| {
            ui.label(tr("Effects", "启用特效"));
            for (id, en, zh) in EFFECTS {
                let mut on = opts.ids.iter().any(|x| x == id);
                if ui.checkbox(&mut on, tr(en, zh)).changed() {
                    if on {
                        if !opts.ids.iter().any(|x| x == id) {
                            opts.ids.push((*id).to_string());
                        }
                    } else {
                        opts.ids.retain(|x| x != id);
                    }
                }
            }
            if opts.ids.is_empty() {
                ui.label(
                    RichText::new(tr("nothing selected", "一条都没选"))
                        .small()
                        .weak(),
                );
            }
        });
        // 端口自加（用户：导出要带上钢琴，而且「钢琴和特效一起挪动，不要分开调」）：
        // 一条倍率乘在界面 `piano_scale` 之上，琴键栏和特效吃同一个数 ——
        // 带顶就是音符落点，所以拖动时键盘和落点必然一起走。
        // 画不画键盘是另一条勾（用户：「不画也可以有偏移」）：去掉勾只是不画那排键，
        // 那条带照留、落点不动；只有倍率 `0` 才把带收回给舞台。
        ui.horizontal(|ui| {
            ui.label(tr("Keyboard", "琴键栏"));
            ui.add(
                egui::DragValue::new(&mut opts.piano_scale)
                    .range(0.0..=4.0)
                    .speed(0.01)
                    .max_decimals(2)
                    .suffix(" ×"),
            );
            let band = opts.piano_scale > 0.0;
            let mut draw = opts.draw_keyboard;
            ui.add_enabled_ui(band, |ui| {
                ui.checkbox(&mut draw, tr("draw keys", "画琴键栏"));
            });
            opts.draw_keyboard = draw;
            let px = crate::piano::PANEL_HEIGHT * keys_base * opts.piano_scale.max(0.0);
            let (en, zh) = if !band {
                (
                    "no band - the landing line sits on the bottom edge".to_string(),
                    "无偏移，落点钉画面底缘（键盘不画）".to_string(),
                )
            } else if draw {
                (
                    format!("≈ {px:.0} px, band top = the landing line"),
                    format!("≈ {px:.0} px（带上缘＝音符落点）"),
                )
            } else {
                (
                    format!("keys hidden, band kept ≈ {px:.0} px, landing line still at its top"),
                    format!("键盘不画，仍留 ≈ {px:.0} px（落点仍在带顶）"),
                )
            };
            ui.label(RichText::new(tr(&en, &zh)).small().weak());
        });
        ui.horizontal(|ui| {
            ui.label(tr("ffmpeg", "ffmpeg 路径"));
            ui.add(
                TextEdit::singleline(&mut opts.ffmpeg)
                    .desired_width(320.0)
                    .hint_text(tr("(required - without it there is no video)", "（必填 · 留空不给导）")),
            );
            if ui.button(tr("Detect", "自动找")).clicked() {
                auto_ffmpeg = true;
            }
            if ui.button(tr("Browse…", "浏览…")).clicked() {
                pick_ffmpeg = true;
            }
        });
        ui.label(RichText::new(tr(
            "The effects' own parameters (fall time, block style, lane lines…) are not here - the render uses the ones on screen, from the playback-effects settings.",
            "特效本身的参数（下落时长、方块样式、分隔线……）不在这里收——渲染用的就是你屏幕上那份，特效设置里改完直接导。",
        ))
        .small()
        .weak());
    }
    if whole {
        state.fx_video_options.start = 0.0;
        state.fx_video_options.end = seconds;
    }
    if to_end {
        state.fx_video_options.end = seconds;
    }
    if auto_ffmpeg {
        state.fx_video_options.ffmpeg = detected_ffmpeg();
    }
    if pick_ffmpeg {
        state.emit(Command::OpenDialog(DialogAction::PickFxVideoFfmpeg));
    }

    ui.separator();
    {
        let run = &state.fx_video;
        if run.busy || run.written > 0 {
            let total = run.total.max(1);
            let frac = run.written.min(total) as f32 / total as f32;
            ui.add(ProgressBar::new(frac).animate(run.busy));
            let mut line = tr(
                &format!("{} / {} frames", run.written, total),
                &format!("已写 {} / {} 帧", run.written, total),
            )
            .to_string();
            if let Some(started) = run.started {
                let secs = started.elapsed().as_secs_f64().max(0.01);
                let rate = run.written as f64 / secs;
                let left = (total - run.written.min(total)) as f64 / rate.max(0.01);
                line.push_str(&tr(
                    &format!(" · {:.1} fps · ~{:.0}s left", rate, left),
                    &format!(" · {:.1} 帧/秒 · 约剩 {:.0} 秒", rate, left),
                ));
            }
            ui.label(RichText::new(line).small().weak());
        }
        if let Some(target) = &run.target {
            ui.label(
                RichText::new(tr(
                    &format!("Output: {}", target.display()),
                    &format!("产物：{}", target.display()),
                ))
                .small()
                .weak(),
            );
        }
        if let Some(e) = &run.error {
            ui.label(
                RichText::new(e.replace('\n', " "))
                    .small()
                    .color(egui::Color32::from_rgb(200, 90, 90)),
            );
        } else if !run.status.is_empty() {
            ui.label(RichText::new(&run.status).small());
        }
        for line in run.log.iter().rev().take(6).rev() {
            ui.label(RichText::new(line).small().weak());
        }
    }

    ui.separator();
    // ffmpeg 空着就编不出成片，所以「导出」整条摁住（裸流那条路只留给手敲命令行）。
    let no_ffmpeg = !busy && state.fx_video_options.ffmpeg.trim().is_empty();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(!busy && !no_ffmpeg, egui::Button::new(tr("Export", "导出")))
            .clicked()
        {
            export = true;
        }
        if ui
            .add_enabled(busy, egui::Button::new(tr("Cancel", "取消")))
            .clicked()
        {
            abort = true;
        }
        if ui
            .add_enabled(!busy, egui::Button::new(tr("Use default", "使用默认值")))
            .clicked()
        {
            defaults = true;
        }
        if no_ffmpeg {
            ui.label(
                RichText::new(tr(
                    "fill in ffmpeg first (\"Detect\" usually finds one) - the video cannot be encoded without it",
                    "先填 ffmpeg（点「自动找」一般就有）——没有它导不了",
                ))
                .small()
                .weak(),
            );
        } else {
            ui.label(
                RichText::new(tr(
                    "asks where to write it, every time",
                    "每次导出都会先问你写到哪个文件",
                ))
                .small()
                .weak(),
            );
        }
    });
    if defaults {
        state.fx_video_options = nbs_io::FxVideoOptions {
            end: seconds,
            ffmpeg: detected_ffmpeg(),
            ..Default::default()
        };
        state.fx_video = FxVideoRun::default();
        state.set_message(tr(
            "Effect video export defaults restored",
            "已恢复特效视频导出默认设置",
        ));
    }
    if export {
        request_export(state);
    }
    if abort {
        cancel(state);
    }
}

/// 「自动找」和「使用默认值」共用的那条兜底：跟音频导出一个路子。
fn detected_ffmpeg() -> String {
    nbs_io::audio_export::find_ffmpeg()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_line_becomes_a_counter_not_a_log() {
        match parse_msg("fxv-progress 4056 4056") {
            Msg::Progress { written, total } => assert_eq!((written, total), (4056, 4056)),
            other => panic!("进度行该进计数器，收到 {other:?}"),
        }
        assert!(matches!(parse_msg("完成：30 帧"), Msg::Log(_)));
        // 数字残缺的行退化成日志，别让进度条读到脏值。
        assert!(matches!(parse_msg("fxv-progress 12"), Msg::Log(_)));
    }

    #[test]
    fn log_tail_stays_bounded_and_dedupes() {
        let mut run = FxVideoRun::default();
        for i in 0..(LOG_CAP as u32 * 3) {
            run.push_log(format!("line {i}"));
        }
        assert_eq!(run.log.len(), LOG_CAP);
        assert_eq!(
            run.log.back().unwrap(),
            &format!("line {}", LOG_CAP as u32 * 3 - 1)
        );
        run.push_log("same".into());
        run.push_log("same".into());
        assert_eq!(run.log.iter().filter(|l| l.as_str() == "same").count(), 1);
    }

    #[test]
    fn the_window_only_offers_ids_the_renderer_knows() {
        // 渲染端的名单来自 nbs-io 的出厂值；两边对不上时界面会勾出一个什么都不画的框。
        let factory = nbs_io::fx_video_default_ids();
        for (id, _, _) in EFFECTS {
            assert!(factory.iter().any(|x| x == id), "界面列了渲染端不认的特效 {id}");
        }
        assert_eq!(EFFECTS.len(), factory.len(), "渲染端多了一条特效，界面没跟上");
    }

    #[test]
    fn idle_run_has_no_process_attached() {
        let run = FxVideoRun::default();
        assert!(!run.busy());
        assert_eq!(run.written, 0);
        assert!(run.rx.is_none());
        assert!(run.temp.is_none());
    }

    /// `for_test()` 只钉界面档位，`fx_video_options` 是随 prefs 一起拷进来的——这台机器真导出
    /// 过一次的话这里就是一组别的时间（实测 7.7–7.7 秒，`validate` 直接拒），所以用例自己钉死。
    fn pinned_options() -> nbs_io::FxVideoOptions {
        nbs_io::FxVideoOptions {
            start: 0.0,
            end: 10.0,
            fps: 60.0,
            ffmpeg: "D:/develop/ffmpeg/ffmpeg.exe".into(),
            ..Default::default()
        }
    }

    /// 「导出」那一下只做两件事：不合格就地报错，合格就弹保存框。**这一步绝不起进程**——
    /// 真开始跑的是保存框确认之后的 `start`，所以取消整条链是空操作。
    #[test]
    fn export_asks_for_a_path_instead_of_spawning() {
        let mut st = EditorState::for_test();
        st.fx_video_options = pinned_options();
        st.fx_video_options.ffmpeg.clear();
        request_export(&mut st);
        assert!(st.pending.is_empty(), "没指 ffmpeg 就不该弹框，更不该起进程");
        assert!(st.fx_video.error.is_some(), "得当场说清为什么导不了");

        st.fx_video = FxVideoRun::default();
        st.fx_video_options.ffmpeg = "D:/develop/ffmpeg/ffmpeg.exe".into();
        request_export(&mut st);
        assert_eq!(
            st.pending,
            vec![Command::OpenDialog(DialogAction::PickFxVideoSaveAs)],
            "参数合格 → 只弹一次保存框"
        );
    }

    /// 建议名 = `<曲名>_<起>-<止>s_<fps>fps.mov`，且曲名里的非法字符先洗掉：
    /// 冒号斜杠进了文件名栏，系统框会把后半截吃掉。
    #[test]
    fn the_suggested_name_carries_the_window_and_survives_a_messy_title() {
        use crate::state::FileDialog;
        let mut st = EditorState::for_test();
        st.doc.song.meta.name = "The Last: Remote".into();
        st.fx_video_options = nbs_io::FxVideoOptions {
            start: 139.7,
            end: 207.3,
            fps: 60.0,
            ..Default::default()
        };
        let name = suggested_name(&st);
        assert_eq!(name, "The Last_ Remote_139.7-207.3s_60fps.mov");

        // 框本身要长成「保存 + mov + 带过滤器」，原生和自绘两条路共用这一份。
        let initial = dialog_initial(&st);
        let mut dlg = FileDialog::for_action(DialogAction::PickFxVideoSaveAs, initial.as_ref(), None);
        dlg.name = name;
        assert!(dlg.save, "必须是保存框，才有「已存在，要不要覆盖」那一句");
        assert_eq!(dlg.ext, "mov");
        let spec = dlg.picker_spec();
        assert_eq!(spec.filters.len(), 1, "容器只有 ProRes/.mov 一档，别列让人选错的");
        assert_eq!(spec.filters[0].patterns, "*.mov");
        assert!(!spec.pick_folder, "选的是文件，不是目录");
    }

    /// 曲名先 `meta.name`，没名字退回当前 .nbs 的文件名，两样都没有才用兜底词干；
    /// 起始目录同理：上次导出选到哪就从哪起。
    #[test]
    fn the_suggested_name_and_start_dir_fall_back_in_order() {
        let mut st = EditorState::for_test();
        st.fx_video_options = pinned_options();
        st.doc.song.meta.name = "".into();
        st.doc.song.filename = Some(PathBuf::from("D:/keep/蓝色多瑙河.nbs"));
        assert!(
            suggested_name(&st).starts_with("蓝色多瑙河_"),
            "没填曲名就用文件名：{}",
            suggested_name(&st)
        );
        assert_eq!(dialog_initial(&st), Some(PathBuf::from("D:/keep/蓝色多瑙河.nbs")));

        st.doc.song.filename = None;
        assert_eq!(
            suggested_name(&st),
            format!("{}_0-10s_60fps.mov", nbs_io::FX_VIDEO_FALLBACK_STEM)
        );
        assert_eq!(dialog_initial(&st), None, "没存过也没导过 → 交给 for_action 兜到当前目录");

        st.fx_video_options.out_file = "D:/prev/a.mov".into();
        assert_eq!(dialog_initial(&st), Some(PathBuf::from("D:/prev/a.mov")));
    }

    /// 整句话长的曲名不进文件名（词干截 80 字符），否则文件名栏会被撑满。
    #[test]
    fn a_long_song_title_is_cut_out_of_the_name() {
        let mut st = EditorState::for_test();
        st.fx_video_options = pinned_options();
        st.doc.song.meta.name = "很长".repeat(60);
        let name = suggested_name(&st);
        let stem = name.strip_suffix("_0-10s_60fps.mov").expect("后缀要还在");
        assert_eq!(stem.chars().count(), 80, "按字符数截，不是按字节");
    }
}
