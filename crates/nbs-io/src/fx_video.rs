//! 特效视频导出（透明背景 `.mov`）的**选项与命令行约定**。
//!
//! 管线本体在 nbs-app（只有那边依赖 eframe），这边只管两件事：
//! 1. [`FxVideoOptions`] 随 `settings.ini` 持久化，界面上那扇读写它；
//! 2. [`FxVideoOptions::spec`] 把选项序列化成 JSON，由 nbs-editor 拼成
//!    `--export-fx-video <song> <产物完整路径> --spec <json>` 起子进程，nbs-app 侧
//!    用同一个结构体反序列化。**字段名只有一份定义**，两边不会各写一串旗标名而漂移。

use nbs_core::tr;

/// nbs-app 侧那个 CLI 旗标，界面起子进程时要用同一个字面量。
pub const FX_VIDEO_EXPORT_FLAG: &str = "--export-fx-video";

/// 导出区间、帧率、尺寸、启用特效、琴键栏（倍率 + 画不画）、产物路径与 ffmpeg 路径。
///
/// `end` 填 0（或 ≤ `start`）表示「到曲终」，由界面在点「到曲终」时按当前曲子长度
/// 写成具体秒数——渲染端始终看到一对确定的秒数，省得两侧各算一次长度。
///
/// 产物文件名**不是**这里拼出来的：界面每次导出都弹一次系统的保存框，
/// 用户选到的完整路径直接进 [`Self::out_file`]，所以同目录里不会盖掉上一个。
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FxVideoOptions {
    /// 起秒（曲子时间轴，不是导出内部的时钟）。
    pub start: f64,
    /// 止秒。`<= start` 时界面会按曲终填。
    pub end: f64,
    pub fps: f64,
    /// 输出的**物理**像素尺寸；渲染端按当前 ppi 反算逻辑尺寸，回读才正好是这么大。
    pub width: u32,
    pub height: u32,
    /// 启用的特效 id 名单（见 `FxStack::ids()`）。名单外的一律先关掉。
    pub ids: Vec<String>,
    /// 底部琴键栏的倍率，**在界面那条之上**再乘一次：`1.0` 就是窗口内播放时的高度。
    /// 这条只决定**带高**（= 音符落点离画面底缘多远）；画不画键盘由 [`Self::draw_keyboard`]
    /// 单独说，所以「不画键盘但留偏移」是可能的：倍率照留、勾去掉。
    /// `0` = 没有这条带，落点钉画面底缘，此时画不画都没东西可画。
    pub piano_scale: f32,
    /// 画不画琴键栏。`false` 且倍率 `>0` 时那条带**仍然留着**：键盘不画，落点仍在带顶，
    /// 其余按勾选的特效照常画进那一条。倍率 `0` 时这条不参与。
    pub draw_keyboard: bool,
    /// ffmpeg 可执行文件路径；**界面这条路上留空就不给导**（编不出成片），
    /// 只有手敲命令行时才允许它空着——那样渲染端落同词干的 `.rgba` 裸流供事后编码。
    pub ffmpeg: String,
    /// 产物的**完整路径**（含目录与文件名），由系统的保存框填；渲染端以命令行的位置参数为准，
    /// 这一份只是随首选项记着，下次弹框好从同一个目录起、名字好沿用。
    pub out_file: String,
}

/// 建议名兜底用的词干：曲子既没名字又没存过盘时（`FxVideoOptions` 不参与拼路径，
/// 渲染端拿的是界面选定的完整路径，这里只剩「建议名」这一个用处）。
pub const FX_VIDEO_FALLBACK_STEM: &str = "fx-alpha";

/// 渲染端每写一帧往 stdout 打的一行前缀：`fxv-progress <已写> <总数>`。
/// 界面靠它喂进度条，所以格式是两端契约，改一边就得改另一边。
pub const FX_VIDEO_PROGRESS_PREFIX: &str = "fxv-progress";

impl Default for FxVideoOptions {
    fn default() -> Self {
        Self {
            start: 0.0,
            end: 10.0,
            fps: 60.0,
            width: 1920,
            height: 1080,
            ids: default_ids(),
            piano_scale: 1.0,
            draw_keyboard: true,
            ffmpeg: String::new(),
            out_file: String::new(),
        }
    }
}

/// 出厂三条：钢琴瀑布、方块排、声道方块。
pub fn default_ids() -> Vec<String> {
    ["synthesia", "block_row", "pan_slots"]
        .into_iter()
        .map(String::from)
        .collect()
}

impl FxVideoOptions {
    /// 校验并返回帧数。`song_seconds` 为当前曲子长度（没有曲子时传 0，只跳过区间断言）。
    pub fn validate(&self, song_seconds: f64) -> Result<usize, String> {
        if self.ids.is_empty() {
            return Err(tr("No effect selected - the video would be empty.", "一条特效都没选，导出来是空的。").to_string());
        }
        if !(0.5..=240.0).contains(&self.fps) {
            return Err(tr(
                &format!("Frame rate must be 0.5-240, got {}.", self.fps),
                &format!("帧率只能是 0.5-240，当前 {}。", self.fps),
            )
            .to_string());
        }
        if self.width < 16 || self.height < 16 {
            return Err(tr(
                &format!("Size too small: {}x{}.", self.width, self.height),
                &format!("尺寸太小：{}×{}。", self.width, self.height),
            )
            .to_string());
        }
        if !(0.0..=4.0).contains(&self.piano_scale) {
            return Err(tr(
                "The keyboard scale must be 0-4 (0 leaves no band - the landing line sits at the bottom edge).",
                "琴键栏倍率只能是 0–4（0 = 不留那条带，落点钉画面底缘；画不画键盘是另一条勾）。",
            )
            .to_string());
        }
        if self.end <= self.start {
            let hint = if song_seconds > 0.0 {
                tr(
                    &format!(" The song ends at {:.2}s.", song_seconds),
                    &format!("（本曲曲终在 {:.2} 秒）", song_seconds),
                )
                .to_string()
            } else {
                String::new()
            };
            return Err(tr(
                &format!("End must be greater than start.{hint}"),
                &format!("止秒必须大于起秒。{hint}"),
            )
            .to_string());
        }
        if song_seconds > 0.0 && self.start >= song_seconds {
            return Err(tr(
                &format!("Start {:.2}s is past the end of the song ({:.2}s).", self.start, song_seconds),
                &format!("起秒 {:.2} 已过曲终（{:.2} 秒）。", self.start, song_seconds),
            )
            .to_string());
        }
        Ok(self.frames())
    }

    /// 要出多少帧。
    pub fn frames(&self) -> usize {
        ((self.end - self.start) * self.fps).round().max(1.0) as usize
    }

    /// 喂给子进程的 `--spec` 值：**整个结构体就是线格式**，渲染端（nbs-app）按同一个
    /// 类型反序列化，所以字段名只有一份定义，两边不会各写一串旗标名而漂移。
    pub fn spec(&self) -> String {
        serde_json::to_string(self).unwrap_or_else(|_| "{}".into())
    }

    /// 拼整条子进程参数（不含 exe 自身）。渲染端拿 [`FX_VIDEO_EXPORT_FLAG`] 认这条命令。
    /// 第二个位置参数是产物的**完整路径**，不是目录。
    pub fn cli_args(&self, song: &str, out_file: &str) -> Vec<String> {
        vec![
            FX_VIDEO_EXPORT_FLAG.to_string(),
            song.to_string(),
            out_file.to_string(),
            "--spec".to_string(),
            self.spec(),
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_the_three_surfaces_at_hd_sixty() {
        let o = FxVideoOptions::default();
        assert_eq!(o.ids, default_ids());
        assert_eq!((o.width, o.height, o.fps), (1920, 1080, 60.0));
        assert_eq!(o.frames(), 600);
        assert_eq!(o.piano_scale, 1.0, "默认就是窗口内播放那条高度");
    }

    #[test]
    fn spec_is_the_same_shape_as_the_options() {
        let o = FxVideoOptions {
            start: 139.7,
            end: 207.3,
            fps: 60.0,
            ids: vec!["synthesia".into()],
            ffmpeg: "D:/develop/ffmpeg/ffmpeg.exe".into(),
            out_file: "D:/keep/this/last.mov".into(),
            ..Default::default()
        };
        let json = o.spec();
        let back: serde_json::Value = serde_json::from_str(&json).expect("spec 必须是合法 JSON");
        assert_eq!(back["start"], serde_json::json!(139.7));
        assert_eq!(back["end"], serde_json::json!(207.3));
        assert_eq!(back["ids"], serde_json::json!(["synthesia"]));
        // 渲染端吃的是同一个类型，所以 spec 读回来必须和发出去一模一样。
        assert_eq!(serde_json::from_str::<FxVideoOptions>(&json).unwrap(), o);
        assert_eq!(
            o.cli_args("song.nbs", "D:/out/a.mov")[0..4],
            ["--export-fx-video", "song.nbs", "D:/out/a.mov", "--spec"],
            "第二个位置参数是产物完整路径，不是目录"
        );
    }

    #[test]
    fn validate_catches_the_impossible_windows() {
        let ok = FxVideoOptions::default();
        assert_eq!(ok.validate(0.0), Ok(600));
        assert!(FxVideoOptions { ids: vec![], ..ok.clone() }.validate(0.0).is_err());
        assert!(FxVideoOptions { fps: 0.0, ..ok.clone() }.validate(0.0).is_err());
        assert!(FxVideoOptions { width: 8, ..ok.clone() }.validate(0.0).is_err());
        assert!(FxVideoOptions { piano_scale: 9.0, ..ok.clone() }.validate(0.0).is_err());
        assert!(FxVideoOptions { piano_scale: -0.1, ..ok.clone() }.validate(0.0).is_err());
        assert!(FxVideoOptions { piano_scale: 0.0, ..ok.clone() }.validate(0.0).is_ok());
        assert!(FxVideoOptions { start: 10.0, end: 10.0, ..ok.clone() }.validate(0.0).is_err());
        assert!(FxVideoOptions { start: 300.0, end: 400.0, ..ok }.validate(207.3).is_err());
    }

    #[test]
    fn options_round_trip_through_json() {
        let o = FxVideoOptions {
            start: 1.5,
            end: 2.5,
            fps: 24.0,
            ids: vec!["block_row".into()],
            piano_scale: 0.45,
            ffmpeg: "x".into(),
            out_file: "y/a.mov".into(),
            ..Default::default()
        };
        let text = serde_json::to_string(&o).unwrap();
        assert_eq!(serde_json::from_str::<FxVideoOptions>(&text).unwrap(), o);
        // 键名要钉住：拼错一个字母时 `#[serde(default)]` 会静默给回出厂的 1.0，
        // 上面那句「和发出去一模一样」照样绿。
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap()["piano_scale"],
            serde_json::json!(0.45)
        );
        // 老 settings.ini 里没这条 ⇒ 读回来是出厂的「照窗口那条」，不是 0。
        assert_eq!(
            serde_json::from_str::<FxVideoOptions>("{}").unwrap().piano_scale,
            1.0
        );
        // 画不画键盘是新加的一条，老那份 JSON 里没这个键 ⇒ 必须读成「画」，
        // 否则升级一次就把用户画面上的键盘悄悄抹了。
        assert!(
            serde_json::from_str::<FxVideoOptions>("{}").unwrap().draw_keyboard,
            "缺键要落回出厂的「画」"
        );
        let with_keys = serde_json::to_string(&FxVideoOptions {
            draw_keyboard: false,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&with_keys).unwrap()["draw_keyboard"],
            serde_json::json!(false),
            "键名拼错时 serde(default) 会静默给回 true，这条断言就是防那个"
        );
        // 产物路径同样是两端契约的字段名，而且它的默认值是「空」——拼错时 serde(default)
        // 不会让上面那句往返断言变红，界面选的路径就悄悄到不了渲染端。
        let picked = serde_json::to_string(&FxVideoOptions {
            out_file: "D:/keep/a.mov".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&picked).unwrap()["out_file"],
            serde_json::json!("D:/keep/a.mov")
        );
    }

    /// `out_dir` 那一栏已经退役（每次导出都弹一次系统保存框，完整路径整个进 `out_file`）。
    /// 老 `settings.ini` 里残留的那个键要被忽略而不是报错，否则升级一次首选项就读不回来了。
    #[test]
    fn the_retired_out_dir_key_is_ignored() {
        let o: FxVideoOptions =
            serde_json::from_str(r#"{"out_dir":"D:\\old","fps":30.0}"#).expect("老配置要读得回来");
        assert_eq!(o.fps, 30.0, "同一份 JSON 里别的键照常生效");
        assert!(o.out_file.is_empty(), "没导过一次就是空，界面据此决定保存框从哪个目录起");
    }
}
