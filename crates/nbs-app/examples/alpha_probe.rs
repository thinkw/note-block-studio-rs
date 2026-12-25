//! 一帧就够的探针：透明视口的 GPU 回读到底带不带 alpha、 RGB 是预乘还是直通。
//!
//! ```text
//! cargo run -p nbs-app --example alpha_probe -- <输出目录>
//! ```
//!
//! 画四块已知颜色（空载 / 不透明 / 半透明 / 半透明白叠红），回读后逐块打印中心像素，
//! 再把原图和「反预乘」后的版本各存一张 PNG。

use std::path::PathBuf;

use egui::{Color32, LayerId, Pos2, Rect, Vec2, ViewportCommand};

const W: u32 = 1920;
const H: u32 = 1080;

/// (名字, 先铺的底色, 后叠的色)；四块等宽，第一块什么都不画，只剩 clear color。
fn blocks() -> [(&'static str, Option<Color32>, Option<Color32>); 4] {
    [
        ("empty-clear", None, None),
        ("opaque-red", None, Some(Color32::from_rgb(255, 0, 0))),
        ("half-green-128", None, Some(Color32::from_rgba_unmultiplied(0, 255, 0, 128))),
        (
            "half-white-on-red",
            Some(Color32::from_rgb(255, 0, 0)),
            Some(Color32::from_rgba_unmultiplied(255, 255, 255, 102)),
        ),
    ]
}

struct Probe {
    shot: Option<std::sync::mpsc::Receiver<std::sync::Arc<egui::ColorImage>>>,
    out: PathBuf,
    frames: usize,
    done: bool,
}

impl eframe::App for Probe {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        [0.0, 0.0, 0.0, 0.0]
    }

    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = &root.ctx().clone();
        if let Some(image) = self.shot.as_ref().and_then(|rx| rx.try_recv().ok()) {
            report(&image, &self.out);
            self.done = true;
        }
        if self.done {
            ctx.send_viewport_cmd(ViewportCommand::Close);
            return;
        }

        self.frames += 1;
        if self.frames == 2 {
            // 本机系统缩放 150%：逻辑尺寸按当前 ppi 换算，回读才正好是 1920×1080 物理像素。
            let ppi = ctx.pixels_per_point().max(0.5);
            ctx.send_viewport_cmd(ViewportCommand::InnerSize(Vec2::new(W as f32 / ppi, H as f32 / ppi)));
        }
        if self.frames == 5 {
            let ppi = ctx.pixels_per_point().max(0.5);
            let logical = ctx.content_rect().size();
            println!(
                "ppi {ppi:.3} 逻辑 {:.0}×{:.0} → 期望回读 {:.0}×{:.0}",
                logical.x,
                logical.y,
                logical.x * ppi,
                logical.y * ppi
            );
            let (tx, rx) = std::sync::mpsc::channel();
            self.shot = Some(rx);
            let wake = ctx.clone();
            ctx.request_screenshot(move |image| {
                let _ = tx.send(image);
                wake.request_repaint();
            });
        }
        if self.frames < 4 {
            ctx.request_repaint();
            return;
        }

        let unit = ctx.content_rect().width() / W as f32;
        let base = ctx.content_rect().min;
        let bw = W / 4;
        let p = ctx.layer_painter(LayerId::background());
        for (index, (_name, under, over)) in blocks().iter().enumerate() {
            let rect = Rect::from_min_max(
                Pos2::new(base.x + index as f32 * bw as f32 * unit, base.y),
                Pos2::new(base.x + (index as f32 + 1.0) * bw as f32 * unit, base.y + ctx.content_rect().height()),
            );
            if let Some(color) = under {
                p.rect_filled(rect, 0.0, *color);
            }
            if let Some(color) = over {
                p.rect_filled(rect, 0.0, *color);
            }
        }
        ctx.request_repaint();
    }
}

fn report(img: &egui::ColorImage, out: &PathBuf) {
    let (w, h) = (img.resolution()[0] as u32, img.resolution()[1] as u32);
    println!("回读尺寸 {w}×{h}（期望 {W}×{H}）");
    for (index, (name, ..)) in blocks().iter().enumerate() {
        let x = (index as u32 * (w / 4) + w / 8).clamp(0, w.saturating_sub(1)) as usize;
        println!("  {name:20} 中心像素 {:?}", img.pixels()[(h / 2) as usize * w as usize + x]);
    }

    let alpha: Vec<u8> = img.pixels().iter().map(|c| c.a()).collect();
    let zero = alpha.iter().filter(|a| **a == 0).count();
    let full = alpha.iter().filter(|a| **a == 255).count();
    println!("alpha 分布：0 有 {zero} 个 / 255 有 {full} 个 / 中间值 {} 个", alpha.len() - zero - full);

    // 预乘的特征：RGB 与 alpha 同比例缩水（直通的话 half-green 应当是 (0,255,0)）。
    let half = (w / 4 * 2 + w / 8) as usize;
    let probe = img.pixels()[(h / 2) as usize * w as usize + half.min(w as usize - 1)];
    println!(
        "half-green 块：读回 {probe:?} → 直通应是 (0,255,0,{})，预乘应是 (0,{},0,{})",
        probe.a(),
        probe.a(),
        probe.a()
    );

    let raw: Vec<u8> = img.pixels().iter().flat_map(|c| c.to_array()).collect();
    if let Some(buf) = image::RgbaImage::from_raw(w, h, raw.clone()) {
        let _ = buf.save(out.join("probe-raw.png"));
    }
    let straight: Vec<u8> = raw
        .chunks_exact(4)
        .flat_map(|p| {
            let a = p[3] as u32;
            if a == 0 {
                [0, 0, 0, 0]
            } else {
                [
                    (p[0] as u32 * 255 / a).min(255) as u8,
                    (p[1] as u32 * 255 / a).min(255) as u8,
                    (p[2] as u32 * 255 / a).min(255) as u8,
                    p[3],
                ]
            }
        })
        .collect();
    if let Some(buf) = image::RgbaImage::from_raw(w, h, straight) {
        let _ = buf.save(out.join("probe-straight.png"));
    }
    println!("写出 {}", out.join("probe-raw.png").display());
}

fn main() -> eframe::Result<()> {
    let out = PathBuf::from(std::env::args().nth(1).expect("用法: alpha_probe <输出目录>"));
    std::fs::create_dir_all(&out).expect("创建输出目录");
    eframe::run_native(
        "alpha probe",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([W as f32, H as f32])
                .with_decorations(false)
                .with_transparent(true)
                .with_visible(true)
                .with_position(Pos2::new(0.0, 0.0)),
            ..Default::default()
        },
        Box::new(move |_cc| Ok(Box::new(Probe { shot: None, out, frames: 0, done: false }))),
    )
}
