//! 离线导出播放特效为**带 alpha 的视频素材**（透明背景，和分离浮窗一个口径）。
//!
//! 两条入口共用这一套管线：
//!
//! ```text
//! nbs-rust --export-fx-video <song.nbs> <产物完整路径> \
//!     --from 139.7 --to 207.3 --fps 60 --ids synthesia,block_row,pan_slots \
//!     [--w 1920 --h 1080] [--ffmpeg D:/develop/ffmpeg/ffmpeg.exe] \
//!     [--params {"synthesia":{"lanes":false}}] [--qa 300,900]
//! ```
//!
//! 以及界面那扇（导出 → 特效视频…）：它把参数拼成上面这条命令行，起一个本 exe 的子进程，
//! 读 stdout 的 `fxv-progress` 行画进度条。导出前界面会先 `save_prefs()`，所以子进程吃到的
//! 特效参数就是用户屏幕上那份。
//!
//! 走的是真机同一条绘制路：`FxWindowShared::paint`（分离浮窗那块）画进一个透明视口，
//! 每帧用 `ViewportCommand::Screenshot` 从 GPU 回读，反预乘成直通 alpha 后把裸 RGBA
//! 直接喂给 ffmpeg 编 ProRes 4444（PR 原生吃它的 alpha）。ffmpeg 路径留空则只写
//! 同词干的 `.rgba` 裸流供事后编码（界面那条路要求先填 ffmpeg，走不到这一档）。
//!
//! 时钟一律由 `FrameClock` 钉死（每帧 +1/fps），不跟墙上时间走，所以导出快慢不会
//! 改变画面节奏——实时录屏「越录越慢」那个坑在这里从根上不存在。

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use egui::{Color32, Context, Event, UserData, Vec2, ViewportClass, ViewportCommand};
use nbs_editor::fx::window::{FxWindowShared, FrameClock};
use nbs_editor::EditorState;

/// 一次导出的全部入参。`from`/`to` 是曲子时间轴上的秒（闭区间起、开区间止）。
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub song: PathBuf,
    /// 产物的**完整路径**（目录 + 文件名），界面那扇弹系统保存框选出来的就是它。
    /// 以前这里存的是目录、文件名由两个常量拼，同目录跑第二次会把上一个盖掉。
    pub out_path: PathBuf,
    pub from: f64,
    pub to: f64,
    pub fps: f64,
    /// 输出的**物理**像素尺寸；逻辑尺寸按当前 ppi 反算，回读才正好是这么大。
    pub width: u32,
    pub height: u32,
    /// 启用哪些特效（id 见 `FxStack::ids()`）；不在名单里的一律先关掉。
    pub ids: Vec<String>,
    /// 底部琴键栏在界面 `piano_scale` 之上再乘的倍率；这条只决定**带高＝音符落点的偏移量**，
    /// `0` = 收回那条带给舞台，落点钉画面底缘。画不画键盘由 [`Job::draw_keyboard`] 单独说。
    pub piano_scale: f32,
    /// 画不画琴键栏。`false` 且倍率 `>0` 时那条带仍留着（键盘不画、偏移照在）；
    /// 倍率 `0` 时这条不参与。
    pub draw_keyboard: bool,
    /// 按 id **局部覆盖**参数快照，只改点名的键，其余沿用首选项那份。
    pub params: Vec<(String, serde_json::Value)>,
    pub ffmpeg: Option<PathBuf>,
    /// 这些帧号额外存一份 PNG，用肉眼看透明边。
    pub qa: Vec<usize>,
}

impl Default for Job {
    fn default() -> Self {
        Self {
            song: PathBuf::new(),
            out_path: PathBuf::new(),
            from: 0.0,
            to: 10.0,
            fps: 60.0,
            width: 1920,
            height: 1080,
            ids: vec!["synthesia".into(), "block_row".into(), "pan_slots".into()],
            piano_scale: 1.0,
            draw_keyboard: true,
            params: Vec::new(),
            ffmpeg: None,
            qa: vec![30],
        }
    }
}

/// 挨着产物放一份别的后缀的文件：`D:\x\歌.mov` + `.rgba` → `D:\x\歌.rgba`。
/// 裸流和 QA 帧都走它，为的是同一目录里多份产物别挤成同一个文件名。
fn sidecar(out: &Path, suffix: &str) -> PathBuf {
    let Some(stem) = out.file_stem() else { return out.to_path_buf() };
    let mut name = OsString::from(stem);
    name.push(suffix);
    out.with_file_name(name)
}

impl Job {
    /// 要出多少帧。`to <= from` 时按 1 帧算，让调用方去报错而不是这里除零。
    pub fn frames(&self) -> usize {
        ((self.to - self.from) * self.fps).round().max(1.0) as usize
    }

    /// 成片路径就是界面选定的那个完整路径，不再由目录 + 常量拼。
    pub fn movie(&self) -> PathBuf {
        self.out_path.clone()
    }

    /// 裸流那一档的产物名（没有 ffmpeg 时）：同词干换 `.rgba`。
    /// 以前固定叫 `frames.rgba`，几份探针产物落在同一个目录就会互相盖。
    pub fn raw(&self) -> PathBuf {
        sidecar(&self.out_path, ".rgba")
    }

    pub fn target(&self) -> PathBuf {
        match &self.ffmpeg {
            Some(_) => self.movie(),
            None => self.raw(),
        }
    }

    /// 界面那条路传进来的 `--spec`（nbs-io 的那个选项结构体）。字段名两边共用一份定义，
    /// 不会各写一串旗标名而漂移。
    fn merge(&mut self, options: &nbs_io::FxVideoOptions) {
        self.from = options.start;
        self.to = options.end;
        self.fps = options.fps;
        self.width = options.width;
        self.height = options.height;
        self.ids = options.ids.clone();
        self.piano_scale = options.piano_scale;
        self.draw_keyboard = options.draw_keyboard;
        let ffmpeg = options.ffmpeg.trim();
        if !ffmpeg.is_empty() {
            self.ffmpeg = Some(PathBuf::from(ffmpeg));
        }
        if self.out_path.as_os_str().is_empty() && !options.out_file.trim().is_empty() {
            self.out_path = PathBuf::from(options.out_file.trim());
        }
    }

    /// 解析 `--export-fx-video` 之后的参数：两个位置参数（曲子、产物完整路径）+ 若干旗标。
    /// 界面走 `--spec <JSON>`，手敲的人用 `--from/--to/...`。
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let usage = "用法: --export-fx-video <song.nbs> <产物完整路径> [--spec JSON] \
                     [--from S --to S --fps N] [--w PX --h PX] [--ids a,b] [--params JSON] \
                     [--piano X] [--keys 0|1] [--ffmpeg PATH] [--qa 30,900]";
        let mut job = Job::default();
        let mut positionals: Vec<String> = Vec::new();
        let mut index = 0;
        while index < args.len() {
            let token = args[index].as_str();
            if !token.starts_with("--") {
                positionals.push(token.to_string());
                index += 1;
                continue;
            }
            index += 1;
            let Some(value) = args.get(index) else {
                return Err(format!("{token} 后面缺参数"));
            };
            index += 1;
            match token {
                "--spec" => {
                    let options = serde_json::from_str::<nbs_io::FxVideoOptions>(value)
                        .map_err(|e| format!("--spec 不是 FxVideoOptions: {e}"))?;
                    job.merge(&options);
                }
                "--from" => job.from = number(value)?,
                "--to" => job.to = number(value)?,
                "--fps" => job.fps = number(value)?,
                "--w" => job.width = number(value)? as u32,
                "--h" => job.height = number(value)? as u32,
                "--ids" => {
                    job.ids = value
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect();
                }
                "--params" => {
                    let map = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(value)
                        .map_err(|e| format!("--params 不是 JSON 对象: {e}"))?;
                    job.params = map.into_iter().collect();
                }
                "--piano" => job.piano_scale = number(value)? as f32,
                "--keys" => job.draw_keyboard = number(value)? != 0.0,
                "--ffmpeg" => {
                    job.ffmpeg = (!value.is_empty()).then(|| PathBuf::from(value));
                }
                "--qa" => {
                    job.qa = value
                        .split(',')
                        .filter_map(|s| s.trim().parse::<usize>().ok())
                        .collect();
                }
                other => return Err(format!("不认识旗标 {other}")),
            }
        }
        if positionals.len() != 2 {
            return Err(usage.into());
        }
        job.song = PathBuf::from(&positionals[0]);
        job.out_path = PathBuf::from(&positionals[1]);
        job.validate()?;
        Ok(job)
    }

    fn validate(&self) -> Result<(), String> {
        if self.song.as_os_str().is_empty() || self.out_path.as_os_str().is_empty() {
            return Err("要给曲子路径和产物完整路径".into());
        }
        if self.to <= self.from {
            return Err(format!("止秒 {} 必须大于起秒 {}", self.to, self.from));
        }
        if !(0.5..=240.0).contains(&self.fps) {
            return Err(format!("帧率只能是 0.5–240，当前 {}", self.fps));
        }
        if self.width < 16 || self.height < 16 {
            return Err(format!("尺寸太小：{}×{}", self.width, self.height));
        }
        if self.ids.is_empty() {
            return Err("一条特效都没选，导出来是空的".into());
        }
        if !(0.0..=4.0).contains(&self.piano_scale) {
            return Err(format!(
                "琴键栏倍率只能是 0–4（0 = 不留那条带，落点钉画面底缘），当前 {}",
                self.piano_scale
            ));
        }
        Ok(())
    }
}

fn number(text: &str) -> Result<f64, String> {
    text.trim().parse::<f64>().map_err(|e| format!("「{text}」不是数字: {e}"))
}

/// 拼命令行时用：整数就不带小数点，读起来干净。
fn trim_num(v: f64) -> String {
    if v == v.trunc() {
        format!("{}", v as i64)
    } else {
        v.to_string()
    }
}

/// 直通 alpha 的去处：要么当场喂 ffmpeg 编成 ProRes，要么落一份裸 RGBA 供事后编码。
enum Sink {
    Pipe(BufWriter<std::process::ChildStdin>, Child),
    File(BufWriter<std::fs::File>),
}

impl Sink {
    fn open(job: &Job) -> Result<Self, String> {
        let Some(ffmpeg) = &job.ffmpeg else {
            let raw = job.raw();
            let file = std::fs::File::create(&raw).map_err(|e| format!("创建 {} 失败: {e}", raw.display()))?;
            return Ok(Sink::File(BufWriter::new(file)));
        };
        let size = format!("{}x{}", job.width, job.height);
        let rate = trim_num(job.fps);
        let mut child = Command::new(ffmpeg)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &size,
                "-framerate",
                &rate,
                "-i",
                "pipe:0",
                "-an",
                "-c:v",
                "prores_ks",
                "-profile:v",
                "4",
                "-pix_fmt",
                "yuva444p10le",
                "-vendor",
                "apl0",
            ])
            .arg(job.movie())
            .stdin(Stdio::piped())
            .spawn()
            .map_err(|e| format!("起 ffmpeg 失败: {e}"))?;
        let stdin = child.stdin.take().ok_or("拿不到 ffmpeg 的 stdin")?;
        Ok(Sink::Pipe(BufWriter::with_capacity(8 << 20, stdin), child))
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), String> {
        match self {
            Sink::Pipe(writer, _) => writer.write_all(bytes).map_err(|e| format!("写 ffmpeg 失败: {e}")),
            Sink::File(writer) => writer.write_all(bytes).map_err(|e| format!("写裸流失败: {e}")),
        }
    }

    fn finish(self) -> Result<(), String> {
        match self {
            Sink::Pipe(mut writer, mut child) => {
                writer.flush().map_err(|e| format!("flush ffmpeg 失败: {e}"))?;
                drop(writer);
                let status = child.wait().map_err(|e| format!("等 ffmpeg 失败: {e}"))?;
                if status.success() {
                    Ok(())
                } else {
                    Err(format!("ffmpeg 退出码 {status}"))
                }
            }
            Sink::File(mut writer) => writer.flush().map_err(|e| format!("flush 裸流失败: {e}")),
        }
    }
}

/// egui 回读的是「预乘 + 线性混合之后再 sRGB 编码」的像素（`half-green 128` 实测读回
/// `#00_BC_00_80`），而 PNG / ProRes 要直通 alpha，所以按同一把 gamma 曲线反着算：
/// `enc(dec(R) / a)`。alpha 本身是直通的，原样保留。
fn to_straight(src: &[Color32], dec: &[f32], enc: &[u8], dst: &mut Vec<u8>) {
    dst.clear();
    dst.reserve(src.len() * 4);
    for color in src {
        let [r, g, b, a] = color.to_array();
        match a {
            0 => dst.extend_from_slice(&[0, 0, 0, 0]),
            255 => dst.extend_from_slice(&[r, g, b, 255]),
            alpha => {
                let weight = f32::from(alpha) / 255.0;
                for channel in [r, g, b] {
                    let linear = (dec[channel as usize] / weight).clamp(0.0, 1.0);
                    let step = (linear * 4096.0) as usize;
                    dst.push(enc[step.min(4095)]);
                }
                dst.push(alpha);
            }
        }
    }
}

fn gamma_tables() -> (Vec<f32>, Vec<u8>) {
    let dec: Vec<f32> = (0..256)
        .map(|v| {
            let c = v as f32 / 255.0;
            if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        })
        .collect();
    let enc: Vec<u8> = (0..4096)
        .map(|i| {
            let c = i as f32 / 4096.0;
            let e = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
            (e.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
        })
        .collect();
    (dec, enc)
}

struct Export {
    state: EditorState,
    window: FxWindowShared,
    job: Job,
    sink: Option<Sink>,
    dec: Vec<f32>,
    enc: Vec<u8>,
    scratch: Vec<u8>,
    pending: VecDeque<usize>,
    painted: usize,
    written: usize,
    total: usize,
    tps: f64,
    started: std::time::Instant,
    stopped: bool,
}

impl Export {
    fn stop(&mut self, ctx: &Context, message: &str) {
        eprintln!("导出中止：{message}");
        self.stopped = true;
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }

    fn accept(&mut self, tag: Option<usize>, image: &egui::ColorImage) -> Result<(), String> {
        let expect = self.pending.pop_front().ok_or("收到没有对应的回读（截图请求发重了？）")?;
        if let Some(tag) = tag {
            if tag != expect {
                return Err(format!("回读帧号错位：请求 {expect}，收到 {tag}"));
            }
        }
        if image.size[0] != self.job.width as usize || image.size[1] != self.job.height as usize {
            return Err(format!(
                "回读尺寸 {}×{}，要的是 {}×{}",
                image.size[0],
                image.size[1],
                self.job.width,
                self.job.height
            ));
        }
        to_straight(&image.pixels, &self.dec, &self.enc, &mut self.scratch);
        self.sink.as_mut().expect("sink 在收尾前一直在").write(&self.scratch)?;
        if self.job.qa.contains(&expect) {
            // QA 帧跟着产物词干走（`歌.mov` → `歌-qa-00300.png`）：以前固定叫
            // `qa-00300.png`，同目录导第二首就把上一首的那批盖了。
            let path = sidecar(&self.job.out_path, &format!("-qa-{expect:05}.png"));
            if let Some(buf) = image::RgbaImage::from_raw(self.job.width, self.job.height, self.scratch.clone()) {
                buf.save(&path).map_err(|e| format!("写 {} 失败: {e}", path.display()))?;
                println!("QA 帧 {expect} → {}", path.display());
            }
        }
        self.written += 1;
        // `fxv-progress` 是给界面那扇解析的，别改格式也别加语言分支。
        println!("fxv-progress {} {}", self.written, self.total);
        if self.written % 300 == 0 || self.written == self.total {
            let secs = self.started.elapsed().as_secs_f64().max(1e-6);
            println!("已写 {}/{} 帧（{:.1} 帧/秒）", self.written, self.total, self.written as f64 / secs);
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), String> {
        if let Some(sink) = self.sink.take() {
            sink.finish()?;
        }
        println!(
            "完成：{} 帧 / {:.2} 秒 @{}fps → {}",
            self.written,
            self.written as f64 / self.job.fps,
            trim_num(self.job.fps),
            self.job.target().display()
        );
        Ok(())
    }
}

impl eframe::App for Export {
    /// 透明清屏：不铺底才有真 alpha（eframe 的 `clear_color` 是全窗口共用的）。
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        if self.stopped {
            return;
        }
        let shots: Vec<(Option<usize>, egui::ColorImage)> = ctx.input(|input| {
            input
                .events
                .iter()
                .filter_map(|event| match event {
                    Event::Screenshot { image, user_data, .. } => {
                        let tag = user_data.data.as_ref().and_then(|any| any.downcast_ref::<usize>().copied());
                        Some((tag, image.as_ref().clone()))
                    }
                    _ => None,
                })
                .collect()
        });
        for (tag, image) in shots {
            if let Err(e) = self.accept(tag, &image) {
                self.stop(ctx, &e);
                return;
            }
        }
        if self.written >= self.total {
            if let Err(e) = self.finish() {
                self.stop(ctx, &e);
                return;
            }
            self.stopped = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        // 先把物理尺寸摆正：逻辑尺寸 = 目标尺寸 / 当前 ppi，回读才正好是那么大。
        let ppi = ctx.pixels_per_point().max(0.5);
        let want = Vec2::new(self.job.width as f32 / ppi, self.job.height as f32 / ppi);
        if (ctx.screen_rect().size() - want).length() > 0.5 {
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(want));
            ctx.request_repaint();
            return;
        }

        let frame = self.painted;
        let seconds = self.job.from + frame as f64 / self.job.fps;
        self.window.set_frame_clock(Some(FrameClock {
            now: frame as f64 / self.job.fps,
            dt: (1.0 / self.job.fps) as f32,
            position: seconds * self.tps,
        }));
        // 琴键是精灵图落笔：`Visuals.bank` 取的是 `state.icons.bank()`，而那份懒加载
        // 平时由主窗每帧的 `icons.ensure` 灌。导出这条路没有主窗，不补这一下就没键盘，
        // 只剩方块和胶囊（用户报「导出没带上钢琴」的真凶）。
        self.state.icons.ensure(ctx);
        self.state.refresh_fx();
        // 光灌还不算：`visuals` 是建窗那一刻的快照，那时精灵表还没就位，`bank` 仍是
        // `None`。所以补完必须把这份快照重取一次，否则键盘照样画不出来。
        self.window.sync_from_state(&self.state);
        self.window.paint(ctx, ViewportClass::Deferred);
        ctx.send_viewport_cmd(ViewportCommand::Screenshot(UserData::new(frame)));
        self.pending.push_back(frame);
        self.painted += 1;
        ctx.request_repaint();
    }
}

/// 跑一次导出。`run_cli` 与界面起的子进程都走这里。
pub fn run(job: Job) -> eframe::Result<()> {
    let total = job.frames();
    // 位置参数现在是产物完整路径，所以建的是它的父目录。界面那条路里保存框只会给出
    // 已存在的目录，这一句是兜手敲命令行时写了个不存在的目录。
    if let Some(dir) = job.out_path.parent().filter(|d| !d.as_os_str().is_empty()) {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("创建输出目录失败: {e}");
            std::process::exit(2);
        }
    }

    let mut state = EditorState::new();
    match nbs_core::nbs::load(Path::new(&job.song)) {
        Ok(song) => state.doc.replace_song(song),
        Err(e) => {
            eprintln!("载入 {} 失败: {e}", job.song.display());
            std::process::exit(2);
        }
    }
    // 开机欢迎窗正好压在舞台那块上。
    state.window = None;
    state.prefs.fx_window = true;
    state.prefs.fx_window_transparent = true;
    {
        let mut fx = state.fx.lock();
        // 先全关：`ids` 才是唯一的启用名单，别让首选项里记着的偷偷多画一条。
        for id in fx.stack.ids() {
            if let Some(msg) = fx.stack.set_active(id, false) {
                println!("FX: {msg}");
            }
        }
        for id in &job.ids {
            if let Some(msg) = fx.stack.set_active(id, true) {
                println!("FX: {msg}");
            } else if fx.stack.info(id).is_none() {
                println!("FX: 不认识特效「{id}」");
            }
        }
        for (id, patch) in &job.params {
            // 局部覆盖：先取开机时从首选项灌好的那份快照，只改点名的键。
            // 直接灌半份 JSON 会把没写的键打回出厂默认（方块样式就是这么丢的）。
            let mut merged = fx.stack.params_of(id).unwrap_or_else(|| serde_json::json!({}));
            if let (Some(base), Some(patch)) = (merged.as_object_mut(), patch.as_object()) {
                for (key, value) in patch {
                    base.insert(key.clone(), value.clone());
                }
            }
            if fx.stack.set_params(id, &merged) {
                println!("FX: {id} 参数 ← {merged}");
            } else {
                println!("FX: 没有特效「{id}」，参数没落进去");
            }
        }
    }
    let active: Vec<String> = state.fx.lock().stack.active().to_vec();
    let tps = f64::from(state.doc.song.meta.tempo);
    // 琴键栏要分开报两件事：那条带留不留（= 音符落点的偏移量）和键盘画不画 ——
    // 现在这是两个控件，混成一句就对不上画面了。
    let keys = if job.piano_scale <= 0.0 {
        "不画（倍率 0：那条带收回给舞台，落点钉画面底缘）".to_string()
    } else if job.draw_keyboard {
        format!("画（界面那条 ×{}，落点在带顶）", trim_num(job.piano_scale as f64))
    } else {
        format!("不画（仍留界面那条 ×{} 的带，落点在带顶）", trim_num(job.piano_scale as f64))
    };
    println!(
        "{tps} 列/秒，导出 {:.2}–{:.2} 秒共 {total} 帧（{}fps，{}×{}），启用特效 {active:?}，琴键栏 {keys}",
        job.from,
        job.to,
        trim_num(job.fps),
        job.width,
        job.height
    );

    let sink = match Sink::open(&job) {
        Ok(sink) => sink,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(2);
        }
    };
    let window = FxWindowShared::new(state.fx.clone(), state.audio.clock(), &state);
    window.set_piano(job.piano_scale, job.draw_keyboard);
    let (dec, enc) = gamma_tables();
    let app = Export {
        state,
        window,
        job,
        sink: Some(sink),
        dec,
        enc,
        scratch: Vec::new(),
        pending: VecDeque::new(),
        painted: 0,
        written: 0,
        total,
        tps,
        started: std::time::Instant::now(),
        stopped: false,
    };
    eframe::run_native(
        "fx alpha export",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1280.0, 720.0])
                .with_decorations(false)
                .with_transparent(true)
                .with_visible(true)
                .with_position(egui::Pos2::new(0.0, 0.0)),
            ..Default::default()
        },
        Box::new(move |cc| {
            app.state.theme.apply(&cc.egui_ctx);
            nbs_editor::fonts::install(&cc.egui_ctx);
            // 主窗与浮窗共用那份 `Context`，羽化是在 `app.rs` 里关掉的；导出另起一扇，
            // 不补这一下，每条边都会被羽化成渐变，和屏幕上看到的硬边对不上。
            cc.egui_ctx.tessellation_options_mut(|o| o.feathering = false);
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 界面那扇拼的命令行（`FxVideoOptions::cli_args`）必须读得回来，包括路径里带
    /// 反斜杠、JSON 里带引号这种最容易在 spawn 参数上翻车的形式。
    #[test]
    fn parses_the_command_line_the_ui_builds() {
        let options = nbs_io::FxVideoOptions {
            start: 139.7,
            end: 207.3,
            fps: 60.0,
            ids: vec!["synthesia".into()],
            ffmpeg: "D:\\develop\\ffmpeg\\ffmpeg.exe".into(),
            out_file: "D:\\out\\歌_139.7-207.3s_60fps.mov".into(),
            ..Default::default()
        };
        let args = options.cli_args("D:\\songs\\demo.nbs", "D:\\out\\歌_139.7-207.3s_60fps.mov");
        assert_eq!(args[0], nbs_io::FX_VIDEO_EXPORT_FLAG);
        let job = Job::parse(&args[1..]).expect("界面拼出来的命令行必须读得回来");
        assert_eq!(job.song, PathBuf::from("D:\\songs\\demo.nbs"));
        assert_eq!(job.out_path, PathBuf::from("D:\\out\\歌_139.7-207.3s_60fps.mov"));
        assert_eq!((job.from, job.to, job.fps), (139.7, 207.3, 60.0));
        assert_eq!(job.ids, vec!["synthesia".to_string()]);
        assert_eq!(job.ffmpeg, Some(PathBuf::from("D:\\develop\\ffmpeg\\ffmpeg.exe")));
        assert_eq!(job.frames(), 4056, "67.6 秒 @60fps");
    }

    /// 界面上那行「产物：…」显示的路径必须就是渲染端真写出去的那个，两端不能各拼一次。
    #[test]
    fn the_rendered_path_is_the_one_the_ui_picked() {
        let picked = "D:\\keep\\this\\last remote_139.7-207.3s_60fps.mov";
        let options = nbs_io::FxVideoOptions {
            ffmpeg: "D:\\develop\\ffmpeg\\ffmpeg.exe".into(),
            out_file: picked.into(),
            ..Default::default()
        };
        let args = options.cli_args("song.nbs", picked);
        let job = Job::parse(&args[1..]).unwrap();
        assert_eq!(job.target(), PathBuf::from(picked), "界面报哪就写哪");
        assert_eq!(job.movie(), PathBuf::from(picked));

        // 只有手敲命令行才允许不给 ffmpeg，那一份裸流换后缀、同目录同词干，
        // 不会和上一份产物抢同一个文件名。
        let mut no_ffmpeg = Job::parse(&args[1..]).unwrap();
        no_ffmpeg.ffmpeg = None;
        assert_eq!(
            no_ffmpeg.target(),
            PathBuf::from("D:\\keep\\this\\last remote_139.7-207.3s_60fps.rgba")
        );
        assert_eq!(
            no_ffmpeg.raw().parent(),
            PathBuf::from(picked).parent(),
            "裸流留在用户选的那个目录里"
        );
    }

    /// QA 帧跟着产物词干走，别再叫固定名 `qa-00300.png`（同目录导第二首会盖掉上一首的）。
    #[test]
    fn qa_frames_follow_the_output_stem() {
        let job = Job {
            out_path: PathBuf::from("D:\\out\\歌.mov"),
            ffmpeg: None,
            ..Default::default()
        };
        assert_eq!(sidecar(&job.out_path, "-qa-00300.png"), PathBuf::from("D:\\out\\歌-qa-00300.png"));
        assert_eq!(sidecar(&job.out_path, ".rgba"), PathBuf::from("D:\\out\\歌.rgba"));
        // 没有词干可换时原样返回，别把用户给的路径改得认不出来。
        assert_eq!(sidecar(Path::new(""), ".rgba"), PathBuf::from(""));
    }

    #[test]
    fn explicit_flags_win_over_the_spec() {
        let spec = nbs_io::FxVideoOptions { fps: 60.0, ..Default::default() };
        let mut args = vec!["s.nbs".into(), "o".into(), "--spec".into(), spec.spec()];
        args.extend(["--fps".into(), "24".into(), "--qa".into(), "300,900".into()]);
        let job = Job::parse(&args).unwrap();
        assert_eq!(job.fps, 24.0, "spec 之后的旗标要能盖掉它");
        assert_eq!(job.qa, vec![300, 900]);
    }

    #[test]
    fn defaults_apply_when_flags_absent() {
        let job = Job::parse(&["song.nbs".into(), "out".into()]).unwrap();
        assert_eq!((job.from, job.to, job.fps, job.width, job.height), (0.0, 10.0, 60.0, 1920, 1080));
        assert_eq!(job.ids, Job::default().ids, "不点名就出厂三条");
        assert!(job.ffmpeg.is_none());
        assert_eq!(job.piano_scale, 1.0, "出厂就是窗口内播放那条高度");
    }

    /// 琴键栏倍率：`--piano 0` 是把那条带收回（落点钉底缘）；界面那条路走 `--spec`，
    /// 字段名要和结构体一致。
    #[test]
    fn the_keyboard_band_scale_reaches_the_job() {
        let off = Job::parse(&["s.nbs".into(), "o".into(), "--piano".into(), "0".into()]).unwrap();
        assert_eq!(off.piano_scale, 0.0);
        let tall =
            Job::parse(&["s.nbs".into(), "o".into(), "--piano".into(), "1.75".into()]).unwrap();
        assert_eq!(tall.piano_scale, 1.75);
        let spec = nbs_io::FxVideoOptions {
            piano_scale: 0.5,
            ..Default::default()
        };
        let via = Job::parse(&["s.nbs".into(), "o".into(), "--spec".into(), spec.spec()]).unwrap();
        assert_eq!(via.piano_scale, 0.5);
        assert!(Job::parse(&["s.nbs".into(), "o".into(), "--piano".into(), "9".into()]).is_err());
    }

    /// 琴键栏拆成两个控件：倍率只管那条带留多高（= 落点偏移量），`--keys` 只管画不画键盘。
    /// 「不画键盘但偏移照留」就是 `(倍率>0, keys=0)` 这一档，靠命令行也得能表达。
    #[test]
    fn the_keyboard_switch_and_the_band_scale_are_two_separate_knobs() {
        let bare = Job::parse(&[
            "s.nbs".into(),
            "o".into(),
            "--piano".into(),
            "1.5".into(),
            "--keys".into(),
            "0".into(),
        ])
        .unwrap();
        assert_eq!(
            (bare.piano_scale, bare.draw_keyboard),
            (1.5, false),
            "关掉键盘不该把那条带一起收回"
        );
        let drawn = Job::parse(&["s.nbs".into(), "o".into(), "--keys".into(), "1".into()]).unwrap();
        assert!(drawn.draw_keyboard);
        let spec = nbs_io::FxVideoOptions {
            piano_scale: 1.25,
            draw_keyboard: false,
            ..Default::default()
        };
        let via = Job::parse(&["s.nbs".into(), "o".into(), "--spec".into(), spec.spec()]).unwrap();
        assert_eq!(
            (via.piano_scale, via.draw_keyboard),
            (1.25, false),
            "界面那扇的两个控件都得吃到"
        );
        assert!(
            Job::parse(&["s.nbs".into(), "o".into(), "--keys".into(), "on".into()]).is_err(),
            "--keys 只认数字，别悄悄把拼错当成关掉"
        );
    }

    #[test]
    fn frame_count_follows_window_and_fps() {
        let job = Job {
            from: 139.7,
            to: 207.3,
            fps: 60.0,
            ..Job::default()
        };
        assert_eq!(job.frames(), 4056, "67.6 秒 @60fps");
        let slow = Job { from: 0.0, to: 1.0, fps: 30.0, ..Job::default() };
        assert_eq!(slow.frames(), 30);
    }

    #[test]
    fn rejects_impossible_windows() {
        for bad in [
            vec!["s.nbs".into(), "o".into(), "--from".into(), "10".into(), "--to".into(), "10".into()],
            vec!["s.nbs".into(), "o".into(), "--fps".into(), "0".into()],
            vec!["s.nbs".into(), "o".into(), "--ids".into(), "".into()],
            vec!["s.nbs".into(), "o".into(), "--params".into(), "[1]".into()],
            vec!["s.nbs".into(), "o".into(), "--spec".into(), "{".into()],
            vec!["s.nbs".into(), "o".into(), "--nope".into(), "1".into()],
            vec!["s.nbs".into(), "o".into(), "--ffmpeg".into()],
            vec!["s.nbs".into()],
        ] {
            assert!(Job::parse(&bad).is_err(), "该拒的没拒: {bad:?}");
        }
    }
}
