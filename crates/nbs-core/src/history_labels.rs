use crate::{
    history::Edit,
    model::{key_name, LockMode, Note, Song},
    selection::Selection,
    tr,
};

pub(crate) fn rows(a: u32, b: u32) -> String {
    let numbers = if a == b {
        (a + 1).to_string()
    } else {
        format!("{}–{}", a + 1, b + 1)
    };
    format!("{} {numbers}{}", tr("Layer", "第"), tr("", " 层"))
}

pub(crate) fn count(action: &str, n: usize) -> String {
    format!("{action} · {n} {}", tr("notes", "个"))
}

pub(crate) fn movement(a: &Selection, b: &Selection, copied: bool) -> String {
    let (x, y) = (b.x - a.x, b.y - a.y);
    let mut parts = Vec::new();
    if x != 0 {
        parts.push(format!(
            "{} {} {}",
            if x > 0 {
                tr("right", "右移")
            } else {
                tr("left", "左移")
            },
            x.abs(),
            tr("ticks", "格")
        ));
    }
    if y != 0 {
        parts.push(format!(
            "{} {} {}",
            if y > 0 {
                tr("down", "下移")
            } else {
                tr("up", "上移")
            },
            y.abs(),
            tr("layers", "层")
        ));
    }
    format!(
        "{} · {}",
        if copied {
            tr("Copy and move notes", "复制并移动音符")
        } else {
            tr("Move notes", "移动音符")
        },
        parts.join(" · ")
    )
}

fn pan(v: u8) -> String {
    match v {
        100 => tr("Center", "居中").into(),
        0..100 => format!("{} {}%", tr("Left", "左"), 100 - v),
        _ => format!("{} {}%", tr("Right", "右"), v - 100),
    }
}

fn instrument(song: &Song, i: u8) -> String {
    let name = song.instrument_name(i);
    if name.is_empty() {
        format!("#{i}")
    } else {
        name.to_owned()
    }
}

fn note_change(song: &Song, a: Note, b: Note) -> String {
    let mut changes = vec![];
    if a.key != b.key {
        changes.push(format!(
            "{} {} → {}",
            tr("Key", "音高"),
            key_name(a.key, true, false),
            key_name(b.key, true, false)
        ));
    }
    if a.instrument != b.instrument {
        changes.push(format!(
            "{} {} → {}",
            tr("Instrument", "更换乐器"),
            instrument(song, a.instrument),
            instrument(song, b.instrument)
        ));
    }
    if a.velocity != b.velocity {
        changes.push(format!(
            "{} {}% → {}%",
            tr("Velocity", "音符力度"),
            a.velocity,
            b.velocity
        ));
    }
    if a.panning != b.panning {
        changes.push(format!(
            "{} {} → {}",
            tr("Panning", "音符声像"),
            pan(a.panning),
            pan(b.panning)
        ));
    }
    if a.pitch != b.pitch {
        changes.push(format!(
            "{} {} → {} {}",
            tr("Fine pitch", "微调音高"),
            a.pitch,
            b.pitch,
            tr("cents", "音分")
        ));
    }
    changes.join(" · ")
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Description {
    Literal,
    Layer,
    Cell,
    Batch,
}

impl Edit {
    // Format once at commit, while custom instrument names still match this song.
    pub(crate) fn describe(&mut self, kind: Description, song: &Song) {
        if kind == Description::Layer {
            if let Some(d) = &self.layers {
                let mut changes = Vec::new();
                for (i, (a, b)) in d
                    .before
                    .iter()
                    .zip(&d.after)
                    .enumerate()
                    .filter(|(_, (a, b))| a != b)
                {
                    if a.lock != b.lock {
                        changes.push(
                            match b.lock {
                                LockMode::Locked => tr("Mute", "静音图层"),
                                LockMode::Solo => tr("Solo", "独奏图层"),
                                LockMode::Normal if a.lock == LockMode::Solo => {
                                    tr("Unsolo", "取消独奏")
                                }
                                _ => tr("Unmute", "取消静音"),
                            }
                            .to_owned(),
                        );
                    }
                    if a.volume != b.volume {
                        changes.push(format!(
                            "{} {}% → {}%",
                            tr("Layer volume", "图层音量"),
                            a.volume,
                            b.volume
                        ));
                    }
                    if a.stereo != b.stereo {
                        changes.push(format!(
                            "{} {} → {}",
                            tr("Layer pan", "图层声像"),
                            pan(a.stereo),
                            pan(b.stereo)
                        ));
                    }
                    if a.name != b.name {
                        changes.push(format!(
                            "{} “{}” → “{}”",
                            tr("Rename layer", "重命名图层"),
                            a.name,
                            b.name
                        ));
                    }
                    changes.push(rows(i as u32, i as u32));
                }
                if !changes.is_empty() {
                    self.label = changes.join(" · ");
                }
            }
            return;
        }
        if kind == Description::Cell {
            if let [d] = self.cells.as_slice() {
                if let (Some(a), Some(b)) = (d.before, d.after) {
                    self.label = note_change(song, a, b);
                } else if let Some(n) = d.after.or(d.before) {
                    self.label = format!(
                        "{} · {} {}",
                        self.label,
                        instrument(song, n.instrument),
                        key_name(n.key, true, false)
                    );
                }
            }
            return;
        }
        if kind != Description::Batch {
            return;
        }
        let Some((a, b)) = &self.selection else {
            return;
        };
        let changed = a
            .notes
            .iter()
            .zip(&b.notes)
            .filter(|(x, y)| x.note != y.note);
        let n = changed.clone().count();
        if n == 0 {
            return;
        }
        let mut parts = Vec::new();
        let fields: [(&str, fn(Note) -> i32, &str); 5] = [
            (
                tr("Key", "音高"),
                |v| v.key as i32,
                tr(" semitones", " 半音"),
            ),
            (tr("Velocity", "音符力度"), |v| v.velocity as i32, "%"),
            (tr("Panning", "音符声像"), |v| v.panning as i32, "%"),
            (
                tr("Fine pitch", "微调音高"),
                |v| v.pitch as i32,
                tr(" cents", " 音分"),
            ),
            (tr("Instrument", "更换乐器"), |v| v.instrument as i32, ""),
        ];
        for (i, (name, field, unit)) in fields.into_iter().enumerate() {
            let mut values = changed
                .clone()
                .map(|(a, b)| (field(a.note), field(b.note)))
                .filter(|(a, b)| a != b);
            let Some((x, y)) = values.next() else {
                continue;
            };
            let display = |v: i32| match i {
                0 => key_name(v as u8, true, false),
                2 => pan(v as u8),
                4 => instrument(song, v as u8),
                _ => format!("{v}{unit}"),
            };
            let detail = if values.clone().all(|(a, b)| (a, b) == (x, y)) {
                format!("{} → {}", display(x), display(y))
            } else if values.clone().all(|(_, b)| b == y) {
                format!("→ {}", display(y))
            } else if i != 4 && values.all(|(a, b)| b - a == y - x) {
                format!("{:+}{unit}", y - x)
            } else {
                tr("mixed values", "多种数值").to_owned()
            };
            parts.push(format!("{name} {detail}"));
        }
        let action = parts.join(" · ");
        self.label = if n > 1 { count(&action, n) } else { action };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, LayerButton, LayerStroke, SelProp};

    #[test]
    fn mixed_rows_keep_one_action_and_skip_noops_after_undo() {
        let mut doc = Document::new();
        doc.song.layers.resize(5, Default::default());
        doc.song.layers[3].lock = LockMode::Locked;
        let mut drag = LayerStroke::start(&mut doc, 0, LayerButton::Mute).unwrap();
        assert!(drag.sweep(&mut doc, 4));
        assert!(drag.sweep(&mut doc, 3));
        assert_eq!(doc.history.len(), 1);
        assert!(doc.history.undo_label().unwrap().contains("1–4"));
        let d = doc.history.get(0).unwrap().layers.as_ref().unwrap();
        assert_eq!(d.stroke_rows, Some((0, 3)));
        assert_eq!(
            d.before
                .iter()
                .zip(&d.after)
                .filter(|(a, b)| a != b)
                .count(),
            3
        );
        doc.undo();
        let rev = doc.history.revision();
        doc.set_layer(0, |l| l.lock = LockMode::Normal);
        doc.edit_meta("noop", |_| {});
        assert!(doc.history.can_redo());
        assert_eq!(doc.history.revision(), rev);
        doc.redo();
        doc.set_layer(0, |l| l.volume = 60);
        assert!(doc.history.undo_label().unwrap().contains("100% → 60%"));
        doc.set_layer(0, |l| l.stereo = 80);
        assert!(doc.history.undo_label().unwrap().contains("20%"));
    }

    #[test]
    fn batch_counts_only_changed_notes_and_keeps_redo_for_noop() {
        let mut doc = Document::new();
        for t in 0..3 {
            doc.place_note(t, 0, Note::new(0, 45));
        }
        doc.select_all();
        doc.selection_change(SelProp::Velocity, 80, false);
        let label = doc.history.undo_label().unwrap().to_owned();
        assert!(label.contains("100% → 80%") && label.contains("3 "));
        doc.undo();
        doc.selection_change(SelProp::Velocity, 100, false);
        assert_eq!(doc.history.redo_label(), Some(label.as_str()));
        doc.redo();
        let before = doc.selection.clone();
        doc.set_selection_origin(8, 2);
        doc.commit_selection_move(before);
        assert!(doc.history.undo_label().unwrap().contains("8 "));
        doc.deselect();
        assert!(doc
            .history
            .undo_label()
            .unwrap()
            .starts_with(tr("Deselect", "取消选择")));
    }
}
