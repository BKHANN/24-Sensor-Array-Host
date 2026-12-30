use super::*;
use experiment::{
    Recipe,
    script::{Draft, EditStep},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Backup {
    draft: Draft,
    raw: Option<String>,
    path: Option<PathBuf>,
    origin: Option<String>,
    when: String,
}
impl Backup {
    fn label(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map_or("未命名脚本".into(), |n| {
                n.to_string_lossy().into_owned()
            })
    }
    fn conflict(&self) -> bool {
        self.path
            .as_ref()
            .is_some_and(|path| std::fs::read_to_string(path).ok() != self.origin)
    }
}

/// Deferred drafts remain discoverable even if another script is edited.
/// Select the newest readable snapshot without rewriting older versions.
fn newest_draft(home: &Path) -> Option<(PathBuf, Backup)> {
    std::fs::read_dir(home)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            let suffix = name.strip_prefix("script-draft")?.strip_suffix(".json")?;
            if !suffix.is_empty()
                && !suffix
                    .strip_prefix('-')
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
            {
                return None;
            }
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            let path = entry.path();
            let record = archive::load_json::<Backup>(&path).ok()?;
            Some((path, record))
        })
        .max_by(|a, b| a.1.when.cmp(&b.1.when).then(a.0.cmp(&b.0)))
}

// Operation-sized entries keep deletion undo cheap even with long TXT scripts.
enum Undo {
    Deleted(usize, EditStep),
    Inserted(usize),
    Moved(usize, usize),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    // Reveal a restored row without moving focus into one of its editors.
    Row,
    Number,
    Label,
    Duration,
    Target(u32),
    Raw(usize),
}

/// Translate the validator's source-line references to a displayed row and
/// column. Imported source lines can include blank lines. Once the
/// table is edited, source lines follow Draft::txt's canonical order.
fn locate(draft: &Draft, message: &str, raw: bool) -> Option<(usize, Cell)> {
    let line = message
        .strip_prefix("第 ")
        .and_then(|s| s.split_once(" 行"))
        .and_then(|(n, _)| n.parse::<usize>().ok())?;
    if raw {
        return Some((0, Cell::Raw(line)));
    }
    let mut next = 2;
    for (i, step) in draft.steps.iter().enumerate() {
        let base = if step.line == 0 { next } else { step.line };
        next += 2 + step.targets.len();
        if (base..base + 2 + step.targets.len()).contains(&line) {
            let id = message.rsplit_once("MFC").and_then(|(_, t)| {
                t.split(|ch: char| !ch.is_ascii_digit())
                    .next()?
                    .parse()
                    .ok()
            });
            let field = if let Some(m) = id {
                Cell::Target(m)
            } else if message.contains("时长") {
                Cell::Duration
            } else if message.contains("标签") {
                Cell::Label
            } else {
                Cell::Number
            };
            return Some((i, field));
        }
    }
    None
}

pub(super) struct Editor {
    pub draft: Draft,
    pub raw: Option<String>,
    path: Option<PathBuf>,
    origin: Option<String>,
    pub dirty: bool,
    dirty_at: Option<Instant>,
    pub recovery: Option<Backup>,
    pub follow: bool,
    pending_new: bool,
    undo: Vec<Undo>,
    jump: Option<(usize, Cell)>,
    selected: usize,
    check: String,
    success: bool,
    changed_source: bool,
    participants: Vec<bool>,
    deferred: bool,
    backup_path: PathBuf,
    conflict_on_open: bool,
    example: bool,
}
impl Editor {
    pub fn new(home: &Path, cfg: &Settings) -> Self {
        let (backup_path, recovery) = newest_draft(home).map_or_else(
            || (home.join("script-draft.json"), None),
            |(path, b)| (path, Some(b)),
        );
        let conflict_on_open = recovery.as_ref().is_some_and(Backup::conflict);
        let mut ed = Self {
            draft: Draft::blank(&[1]),
            raw: None,
            path: None,
            origin: None,
            dirty: false,
            dirty_at: None,
            recovery,
            follow: true,
            pending_new: false,
            undo: vec![],
            jump: None,
            selected: 0,
            check: String::new(),
            success: false,
            changed_source: false,
            participants: vec![],
            deferred: false,
            backup_path,
            conflict_on_open,
            example: false,
        };
        if let Some(p) = &cfg.recent
            && let Ok(s) = read(p)
        {
            ed.load(p, s)
        }
        ed
    }
    fn reset_edits(&mut self) {
        self.undo.clear();
        self.jump = None;
    }
    fn remember(&mut self, action: Undo) {
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.undo.push(action);
    }
    fn undo_step(&mut self) {
        let steps = &mut self.draft.steps;
        match self.undo.pop() {
            Some(Undo::Deleted(i, step)) if i <= steps.len() => {
                steps.insert(i, step);
                self.selected = i;
            }
            Some(Undo::Inserted(i)) if i < steps.len() => {
                steps.remove(i);
                self.selected = i.saturating_sub(1);
            }
            Some(Undo::Moved(i, j)) if i < steps.len() && j < steps.len() => {
                steps.swap(i, j);
                self.selected = i;
            }
            _ => return,
        }
        self.edit();
        self.jump = Some((self.selected, Cell::Row));
    }
    pub(super) fn show_example(&mut self) {
        self.reset_edits();
        self.draft = Draft::parse(experiment::demo::EXAMPLE).expect("embedded demonstration");
        self.example = true;
    }
    pub fn name(&self) -> String {
        if self.example && self.path.is_none() {
            return "模拟示例 · MFC1 与 MFC6".into();
        }
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map_or("未命名脚本".into(), |s| {
                s.to_string_lossy().into_owned()
            })
    }
    fn load(&mut self, path: &Path, text: String) {
        self.reset_edits();
        self.example = false;
        self.raw = None;
        self.selected = 0;
        self.success = false;
        self.check.clear();
        match Draft::parse(&text) {
            Ok(d) => self.draft = d,
            Err(e) => {
                self.draft = Draft::default();
                self.raw = Some(text.clone());
                self.check = e
            }
        }
        self.path = Some(path.into());
        self.origin = Some(text);
        self.changed_source = false;
        self.dirty = false;
        self.dirty_at = None;
    }
    fn edit(&mut self) {
        self.dirty = true;
        self.dirty_at = Some(Instant::now());
        self.check.clear();
        for step in &mut self.draft.steps {
            step.line = 0
        }
    }
    fn snapshot(&self) -> Backup {
        Backup {
            draft: self.draft.clone(),
            raw: self.raw.clone(),
            path: self.path.clone(),
            origin: self.origin.clone(),
            when: experiment::stamp(),
        }
    }
    fn text(&self) -> String {
        self.raw.clone().unwrap_or_else(|| self.draft.txt())
    }
    pub fn current(&self) -> Result<Draft, String> {
        self.raw
            .as_deref()
            .map_or_else(|| Ok(self.draft.clone()), Draft::parse)
    }
    fn clear(&mut self) {
        self.dirty = false;
        self.dirty_at = None;
        if !self.deferred {
            self.recovery = None;
            let _ = std::fs::remove_file(&self.backup_path);
        }
    }
    fn check(&mut self, meters: &[experiment::script::Meter]) {
        let result = self.current().and_then(|d| d.compile(meters, 0));
        self.success = result.is_ok();
        self.check = match result {
            Err(e) => e,
            Ok(p) => format!(
                "检查通过    {} 台 MFC    {} 步    总时长 {}",
                p.meters.len(),
                p.steps.len(),
                hms(p.total())
            ),
        };
    }
}

fn read(path: &Path) -> Result<String, String> {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
    {
        return Err("只支持 TXT 配气脚本".into());
    }
    std::fs::read_to_string(path).map_err(|e| format!("无法读取 UTF-8 TXT · {e}"))
}

impl Studio {
    pub(super) fn recipe(&self, extra: u64) -> Result<Recipe, String> {
        Ok(Recipe {
            draft: self.editor.current()?,
            source: self.editor.name(),
            modified: self.editor.dirty,
            meters: self.meters(),
            extra,
        })
    }
    pub(super) fn autosave_draft(&mut self) {
        if let Some(since) = self.editor.dirty_at {
            if since.elapsed() >= Duration::from_millis(380) {
                self.flush_draft()
            } else {
                self.ctx.request_repaint_after(Duration::from_millis(400))
            }
        }
    }
    pub(super) fn flush_draft(&mut self) {
        if !self.editor.dirty {
            return;
        }
        let backup = self.editor.snapshot();
        self.editor.dirty_at = None;
        if self.editor.deferred {
            self.editor.backup_path = self.home.join(format!(
                "script-draft-{}.json",
                chrono::Local::now().format("%Y%m%d%H%M%S%9f")
            ));
            self.editor.recovery = None;
            self.editor.deferred = false;
        }
        if let Err(e) = std::fs::create_dir_all(&self.home)
            .and_then(|_| archive::save_json(&self.editor.backup_path, &backup))
        {
            self.fail(format!("无法自动保存脚本草稿 · {e}"));
        }
    }
    pub(super) fn import_script(&mut self, path: &Path) {
        if self.live.linked() {
            return;
        }
        match read(path) {
            Err(e) => self.fail(e),
            Ok(t) => {
                if self.editor.dirty {
                    self.editor.clear();
                }
                self.editor.load(path, t);
                self.config.recent = Some(path.into());
                self.editor.check(&self.meters());
                self.go(Page::Script)
            }
        }
    }
    pub(super) fn save_script(&mut self, mut p: PathBuf, as_copy: bool) {
        if self.live.linked() {
            return;
        }
        if p.extension().is_none() {
            p.set_extension("txt");
        }
        let result = (|| -> Result<(), String> {
            if !p.extension().is_some_and(|e| e.eq_ignore_ascii_case("txt")) {
                return Err("脚本文件扩展名须为 .txt".into());
            }
            if self.editor.path.as_ref() == Some(&p) && self.editor.snapshot().conflict() {
                self.editor.changed_source = true;
                return Err("源文件已有变更，请换一个文件名另存".into());
            }
            let text = self.editor.text();
            archive::atomic(&p, text.as_bytes()).map_err(|e| format!("脚本保存失败 · {e}"))?;
            self.editor.origin = Some(text);
            self.editor.path = Some(p.clone());
            self.config.recent = Some(p);
            self.editor.changed_source = false;
            self.editor.clear();
            Ok(())
        })();
        match result {
            Ok(()) => {
                self.flash(if as_copy {
                    "脚本已另存"
                } else {
                    "脚本已保存"
                });
                if self.exit_requested {
                    self.allow_close = true
                }
            }
            Err(e) => {
                self.editor.check = e.clone();
                self.editor.success = false;
                self.fail(e)
            }
        }
    }
    pub(super) fn save_current(&mut self) {
        if let Some(path) = self.editor.path.clone()
            && !self.editor.changed_source
        {
            self.save_script(path, false)
        } else {
            self.pick(Picker::SaveScript)
        }
    }
    fn replace_editor(&mut self, new: bool) {
        self.editor.pending_new = new;
        if self.editor.dirty {
            self.dialog = Some(Dialog::Replace);
            return;
        }
        self.choose_replacement(new);
    }
    fn choose_replacement(&mut self, new: bool) {
        if new {
            self.editor.participants = self
                .config
                .meters
                .iter()
                .map(|m| self.editor.draft.ids().contains(&m.id))
                .collect();
            self.dialog = Some(Dialog::Participants)
        } else {
            self.pick(Picker::Script)
        }
    }
    pub(super) fn script_prompt(&mut self, ui: &mut Ui, dialog: Dialog) {
        let s = self.skin;
        match dialog {
            Dialog::Participants => {
                ui.label("选择需要参与配气的流量计。每个步骤必须填写全部参与设备的目标。");
                ScrollArea::vertical().max_height(235.).show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        for (m, checked) in
                            self.config.meters.iter().zip(&mut self.editor.participants)
                        {
                            ui.checkbox(checked, format!("MFC{} · 地址 {}", m.id, m.address));
                        }
                    })
                });
                ui.horizontal(|ui| {
                    if s.button(ui, "取消", true).clicked() {
                        self.dialog = None
                    }
                    if s.primary(ui, "创建脚本", self.editor.participants.iter().any(|b| *b))
                        .clicked()
                    {
                        let ids = self
                            .config
                            .meters
                            .iter()
                            .zip(&self.editor.participants)
                            .filter_map(|(m, &on)| on.then_some(m.id))
                            .collect::<Vec<_>>();
                        if self.editor.dirty {
                            self.editor.clear();
                        }
                        self.editor.example = false;
                        self.editor.reset_edits();
                        self.editor.draft = Draft::blank(&ids);
                        self.editor.selected = 0;
                        self.editor.raw = None;
                        self.editor.path = None;
                        self.editor.origin = None;
                        self.editor.changed_source = false;
                        self.editor.edit();
                        self.dialog = None;
                    }
                });
            }
            Dialog::Recover => {
                if let Some(b) = &self.editor.recovery {
                    ui.label(s.text(b.label(), 15.).strong());
                    ui.label(s.sub(format!("最后编辑   {}", b.when)));
                    let duration = b.draft.steps.iter().try_fold(0u64, |t, row| {
                        t.checked_add(row.seconds.parse::<u64>().ok()?)
                    });
                    let ids = b
                        .draft
                        .ids()
                        .iter()
                        .map(|i| format!("MFC{i}"))
                        .collect::<Vec<_>>()
                        .join("、");
                    if b.raw.is_none() && !ids.is_empty() {
                        ui.label(format!(
                            "{}    {} 步    {}",
                            ids,
                            b.draft.steps.len(),
                            duration.map_or_else(|| "时长待补充".into(), hms)
                        ));
                    } else {
                        ui.label("通道、步骤或时长待补充");
                    }
                    if self.editor.conflict_on_open {
                        ui.colored_label(
                            s.warn,
                            "源文件已有变更。恢复后请另存，不会自动覆盖源文件。",
                        );
                    }
                    ui.label(s.sub("仅恢复编辑内容，设备保持未连接。"));
                }
                ui.horizontal(|ui| {
                    if s.primary(ui, "恢复草稿", true).clicked()
                        && let Some(b) = self.editor.recovery.take()
                    {
                        self.editor.example = false;
                        self.editor.changed_source = b.conflict();
                        self.editor.reset_edits();
                        self.editor.draft = b.draft;
                        self.editor.raw = b.raw;
                        self.editor.path = b.path;
                        self.editor.origin = b.origin;
                        self.editor.dirty = true;
                        self.editor.deferred = false;
                        self.editor.selected = 0;
                        self.editor.check(&self.meters());
                        self.dialog = None;
                        if self.schema.array() {
                            self.go(Page::Script)
                        }
                    }
                    if s.button(ui, "放弃草稿", true).clicked() {
                        self.editor.clear();
                        self.dialog = None
                    }
                    if s.button(ui, "稍后处理", true).clicked() {
                        self.editor.deferred = true;
                        self.dialog = None
                    }
                });
            }
            Dialog::Replace => {
                ui.label("当前脚本尚未保存。继续替换将放弃编辑中的内容。");
                ui.horizontal(|ui| {
                    if s.button(ui, "取消", true).clicked() {
                        self.dialog = None
                    }
                    if s.button(ui, "放弃并继续", true).clicked() {
                        self.dialog = None;
                        self.choose_replacement(self.editor.pending_new)
                    }
                    if s.primary(ui, "保存当前脚本", !self.picker).clicked() {
                        self.dialog = None;
                        self.save_current()
                    }
                });
            }
            Dialog::ExitDraft => {
                ui.label(format!("是否保存对「{}」的修改？", self.editor.name()));
                if self.error {
                    ui.colored_label(s.bad, &self.message);
                }
                ui.horizontal(|ui| {
                    if s.button(ui, "取消退出", true).clicked() {
                        self.exit_requested = false;
                        self.dialog = None
                    }
                    if s.button(ui, "不保存", true).clicked() {
                        self.editor.clear();
                        self.allow_close = true
                    }
                    if s.primary(ui, "保存", !self.picker).clicked() {
                        self.save_current()
                    }
                });
            }
            _ => (),
        }
    }

    pub(super) fn script(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let locked = self.live.linked() || self.live.pending;
        let meters = self.meters();
        let edit = !locked && !self.picker;
        let mut dirty = false;
        ui.horizontal(|ui| {
            let title = self.editor.name();
            ui.label(
                s.text(title.chars().take(29).collect::<String>(), 14.)
                    .strong(),
            )
            .on_hover_text(title);
            if self.editor.dirty {
                s.pill(ui, "有未保存修改", s.warn)
            }
            if self.editor.changed_source {
                s.pill(ui, "源文件已变更", s.warn)
            }
            right(ui, |ui| {
                if s.button(ui, "另存为", edit).clicked() {
                    self.pick(Picker::SaveScript)
                }
                if s.button(ui, "保存", edit).clicked() {
                    self.save_current()
                }
                if s.button(ui, "导入 TXT", edit).clicked() {
                    self.replace_editor(false)
                }
                if s.button(ui, "新建", edit).clicked() {
                    self.replace_editor(true)
                }
            });
        });
        ui.add_space(3.);
        let script = &mut self.editor;
        let live_index = self
            .live
            .plan()
            .filter(|_| locked)
            .map(|p| p.index(self.live.elapsed()));
        if script.follow
            && let Some(idx) = live_index
        {
            script.selected = idx;
        }
        let allow_undo =
            edit && script.raw.is_none() && !script.undo.is_empty() && self.dialog.is_none();
        if allow_undo
            && !ui.ctx().wants_keyboard_input()
            && ui.input_mut(|i| {
                i.consume_key(Modifiers::COMMAND, Key::Z) || i.consume_key(Modifiers::CTRL, Key::Z)
            })
        {
            script.undo_step();
        }
        let selected = script.selected;
        let rows = script.draft.steps.len();
        let ids = script.draft.ids();
        let current = script.draft.steps.get(selected);
        let regular = current.is_some_and(|step| step.number != "end");
        let has_finish = script.draft.steps.last().is_some_and(|s| s.number == "end");
        ui.horizontal(|ui| {
            if locked {
                s.pill(ui, "运行中 · 只读", s.ok);
                if let Some(idx) = live_index {
                    ui.label(
                        s.text(format!("第 {} 行执行中", idx + 1), 13.)
                            .strong()
                            .color(s.ok),
                    );
                }
                ui.checkbox(&mut script.follow, "自动跟随");
            } else if script.raw.is_none() {
                let next = script
                    .draft
                    .steps
                    .iter()
                    .filter_map(|st| st.number.parse::<u32>().ok())
                    .max()
                    .map_or(0, |i| i.saturating_add(1));
                if s.button(ui, "添加步骤", edit).clicked() {
                    let slot = rows.saturating_sub(has_finish as usize);
                    script
                        .draft
                        .steps
                        .insert(slot, EditStep::empty(&ids, &next.to_string()));
                    script.remember(Undo::Inserted(slot));
                    script.selected = slot;
                    dirty = true;
                }
                if s.button(ui, "复制", regular && edit).clicked() {
                    let mut step = script.draft.steps[selected].clone();
                    step.number = next.to_string();
                    script.draft.steps.insert(selected + 1, step);
                    script.remember(Undo::Inserted(selected + 1));
                    script.selected += 1;
                    dirty = true;
                }
                if s.button(ui, "删除", regular && edit).clicked() {
                    let removed = script.draft.steps.remove(selected);
                    script.remember(Undo::Deleted(selected, removed));
                    script.selected = selected.saturating_sub(1);
                    dirty = true;
                }
                for (name, delta) in [("上移", -1isize), ("下移", 1)] {
                    let dest = selected.saturating_add_signed(delta);
                    let enabled = regular
                        && dest != selected
                        && dest < rows.saturating_sub(has_finish as usize);
                    if s.button(ui, name, enabled && edit).clicked() {
                        script.draft.steps.swap(selected, dest);
                        script.remember(Undo::Moved(selected, dest));
                        script.selected = dest;
                        dirty = true
                    }
                }
                if s.button(ui, "撤销", allow_undo)
                    .on_hover_text("撤销上一步行操作 · Ctrl / ⌘ + Z")
                    .clicked()
                {
                    script.undo_step();
                }
                if s.button(ui, "TXT 视图", edit).clicked() {
                    script.reset_edits();
                    script.raw = Some(script.draft.txt());
                }
            } else if s.button(ui, "切回表格", edit).clicked() {
                match script.current() {
                    Ok(d) => {
                        script.draft = d;
                        script.raw = None;
                        script.selected = 0;
                        script.check(&meters);
                    }
                    Err(e) => {
                        script.check = e;
                        script.success = false
                    }
                }
            }
            right(ui, |ui| {
                if s.primary(ui, "检查脚本", edit).clicked() {
                    script.check(&meters)
                }
                if script.raw.is_none() {
                    let secs = script.draft.steps.iter().try_fold(0u64, |n, row| {
                        n.checked_add(row.seconds.parse::<u64>().ok()?)
                    });
                    ui.label(s.sub(format!(
                        "{} 台 MFC   ·   {} 步   ·   {}",
                        ids.len(),
                        script.draft.steps.len(),
                        secs.map_or_else(|| "待补充".into(), hms)
                    )));
                }
            });
        });
        if script.raw.is_some() {
            ui.label(s.sub("可修正文件头、重复通道或缺失行。步骤以原始 MFC 编号寻址。"));
            ScrollArea::both()
                .max_height((ui.available_height() - 68.).max(100.))
                .show(ui, |ui| {
                    let text = script.raw.as_mut().unwrap();
                    let response = ui.add_enabled(
                        edit,
                        TextEdit::multiline(text)
                            .font(TextStyle::Monospace)
                            .desired_width(ui.available_width() - 12.)
                            .desired_rows(16),
                    );
                    dirty |= response.changed();
                    if let Some((_, Cell::Raw(n))) = script.jump.take() {
                        let start = text
                            .split_inclusive('\n')
                            .take(n.saturating_sub(1))
                            .map(|l| l.chars().count())
                            .sum::<usize>();
                        let end = start
                            + text
                                .lines()
                                .nth(n.saturating_sub(1))
                                .map_or(0, |l| l.chars().count());
                        use egui::text::{CCursor, CCursorRange};
                        let mut state =
                            TextEdit::load_state(ui.ctx(), response.id).unwrap_or_default();
                        state.cursor.set_char_range(Some(CCursorRange::two(
                            CCursor::new(start),
                            CCursor::new(end),
                        )));
                        state.store(ui.ctx(), response.id);
                        response.request_focus();
                        let y = response.rect.top()
                            + ui.text_style_height(&TextStyle::Monospace) * (n as f32 - 0.5);
                        ui.scroll_to_rect(
                            Rect::from_min_size(pos2(response.rect.left(), y), vec2(1., 20.)),
                            Some(Align::Center),
                        );
                    }
                });
        } else {
            let table_h = (ui.available_height() - if s.small { 90. } else { 134. }).max(95.);
            let jump = script.jump.take();
            if let Some((idx, _)) = jump {
                script.selected = idx;
                script.follow = false;
            }
            let w = ui.available_width() - 32.;
            let target_w = ((w - 531.) / ids.len().max(1) as f32).clamp(84., 132.);
            let name_w = (w - 321. - (target_w + 5.) * ids.len() as f32).clamp(200., 396.);
            let mut widths = vec![50., 76., name_w, 88.];
            widths.extend(vec![target_w; ids.len()]);
            widths.push(82.);
            s.panel(8).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(5., 4.);
                let row_h = if s.small { 30. } else { 36. };
                ScrollArea::horizontal().id_salt("script-x").show(ui, |ui| {
                    let total = widths.iter().sum::<f32>() + 5. * widths.len() as f32;
                    ui.set_min_width(total);
                    let aligned = |ui: &mut Ui, w: f32, h: f32, align: Align, label: RichText| {
                        let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                        let galley = WidgetText::from(label).into_galley(
                            ui,
                            Some(TextWrapMode::Truncate),
                            w - 9.,
                            TextStyle::Body,
                        );
                        let area = r.shrink2(vec2(4., 0.));
                        let pos = Align2([align, Align::Center])
                            .align_size_within_rect(galley.size(), area)
                            .min;
                        resp.widget_info(|| {
                            WidgetInfo::labeled(WidgetType::Label, true, galley.text())
                        });
                        ui.painter().galley(pos, galley, s.ink);
                    };
                    ui.horizontal(|ui| {
                        for (i, t) in ["行号", "脚本编号", "标签", "时长 s"].iter().enumerate()
                        {
                            let align = match i {
                                2 => Align::Min,
                                3 => Align::Max,
                                _ => Align::Center,
                            };
                            aligned(ui, widths[i], 24., align, s.sub(*t));
                        }
                        for id in &ids {
                            aligned(ui, target_w, 24., Align::Max, s.sub(format!("MFC{id}  %")));
                        }
                        aligned(ui, 82., 24., Align::Max, s.sub("累计 s"));
                    });
                    ui.separator();
                    let mut elapsed = 0u64;
                    let ends = script
                        .draft
                        .steps
                        .iter()
                        .map(|r| {
                            elapsed = elapsed
                                .saturating_add(r.seconds.parse::<u64>().unwrap_or_default());
                            elapsed
                        })
                        .collect::<Vec<_>>();
                    let mut scroll = ScrollArea::vertical()
                        .id_salt("script-y")
                        .auto_shrink([false, false])
                        .max_height(table_h - 33.);
                    if let Some((idx, _)) = jump {
                        scroll = scroll.vertical_scroll_offset(
                            (idx as f32 * (row_h + 4.) - table_h * 0.35).max(0.),
                        );
                    } else if let Some(idx) = live_index
                        && script.follow
                    {
                        scroll = scroll.vertical_scroll_offset(
                            (idx as f32 * (row_h + 4.) - table_h * 0.34).max(0.),
                        )
                    }
                    scroll.show_rows(ui, row_h, script.draft.steps.len(), |ui, range| {
                        for idx in range {
                            let row = &mut script.draft.steps[idx];
                            let rect = Rect::from_min_size(ui.cursor().min, vec2(total, row_h));
                            if live_index == Some(idx) || idx == script.selected {
                                ui.painter().rect_filled(
                                    rect,
                                    5,
                                    if live_index == Some(idx) {
                                        tint(s.paper, s.ok, 0.1)
                                    } else {
                                        tint(s.paper, s.primary, 0.065)
                                    },
                                );
                            }
                            if live_index == Some(idx) {
                                icon(
                                    ui.painter(),
                                    rect.left_center() + vec2(8., 0.),
                                    Icon::Play,
                                    13.,
                                    s.ok,
                                );
                            }
                            let end = row.number == "end";
                            ui.push_id(idx, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().interact_size.y = row_h;
                                    if ui
                                        .add_sized(
                                            [50., row_h],
                                            Button::new(s.text(format!("{:02}", idx + 1), 13.))
                                                .frame(false),
                                        )
                                        .clicked()
                                    {
                                        script.selected = idx;
                                        script.follow = false;
                                    }
                                    let mut cell =
                                        |ui: &mut Ui,
                                         x: &mut String,
                                         width: f32,
                                         readonly: bool,
                                         kind: Cell| {
                                            let numeric = kind != Cell::Label;
                                            let color =
                                                if x.trim().is_empty() { s.bad } else { s.ink };
                                            let res = ui.add_sized(
                                                [width, row_h],
                                                s.field(x)
                                                    .interactive(edit && !readonly)
                                                    .text_color(color)
                                                    .frame(false)
                                                    .hint_text("待填")
                                                    .font(if numeric {
                                                        TextStyle::Monospace
                                                    } else {
                                                        TextStyle::Button
                                                    })
                                                    .horizontal_align(match kind {
                                                        Cell::Number => Align::Center,
                                                        Cell::Label => Align::Min,
                                                        _ => Align::Max,
                                                    }),
                                            );
                                            name_control(&res, || {
                                                let column = match kind {
                                                    Cell::Row => "行号".into(),
                                                    Cell::Number => "脚本编号".into(),
                                                    Cell::Label => "标签".into(),
                                                    Cell::Duration => "时长（秒）".into(),
                                                    Cell::Target(id) => {
                                                        format!("MFC{id} 满量程百分比")
                                                    }
                                                    Cell::Raw(_) => "原文".into(),
                                                };
                                                format!("第 {} 行，{column}", idx + 1)
                                            });
                                            if jump == Some((idx, kind)) {
                                                res.request_focus();
                                                res.scroll_to_me(Some(Align::Center));
                                            }
                                            if res.clicked() || res.gained_focus() {
                                                script.selected = idx;
                                                script.follow = false;
                                            }
                                            if res.has_focus()
                                                || jump == Some((idx, kind))
                                                || res.hovered() && edit && !readonly
                                            {
                                                ui.painter().rect_stroke(
                                                    res.rect,
                                                    4,
                                                    if res.has_focus() || jump == Some((idx, kind))
                                                    {
                                                        stroke(2., s.focus)
                                                    } else {
                                                        stroke(1., s.edge)
                                                    },
                                                    StrokeKind::Inside,
                                                );
                                            }
                                            res.changed()
                                        };
                                    dirty |= cell(ui, &mut row.number, 76., end, Cell::Number);
                                    dirty |= cell(ui, &mut row.label, name_w, false, Cell::Label);
                                    dirty |= cell(ui, &mut row.seconds, 88., false, Cell::Duration);
                                    for &id in &ids {
                                        if let Some((_, v)) =
                                            row.targets.iter_mut().find(|(n, _)| *n == id)
                                        {
                                            dirty |= cell(ui, v, target_w, false, Cell::Target(id));
                                        } else {
                                            let mut v = String::new();
                                            if cell(ui, &mut v, target_w, false, Cell::Target(id)) {
                                                row.targets.push((id, v));
                                                dirty = true
                                            }
                                        }
                                    }
                                    aligned(
                                        ui,
                                        82.,
                                        row_h,
                                        Align::Max,
                                        s.text(ends[idx].to_string(), 13.).monospace(),
                                    );
                                })
                            });
                        }
                    });
                });
            });
            if let Some(row) = script.draft.steps.get(script.selected) {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        s.text(format!("第 {} 步", script.selected + 1), 13.)
                            .strong(),
                    );
                    for (id, text) in &row.targets {
                        let desc = meters.iter().find(|m| m.id == *id).map_or_else(
                            || format!("MFC{id}  未配置"),
                            |m| {
                                let value = text
                                    .parse()
                                    .ok()
                                    .and_then(|v| m.check(devices::mfc::Input::Percent(v)).ok())
                                    .map_or_else(
                                        || "待检查".into(),
                                        |v| format!("{:.2} sccm", v.sccm),
                                    );
                                format!("MFC{id}  ·  地址 {}  ·  {value}", m.address)
                            },
                        );
                        s.pill(ui, &desc, s.muted);
                    }
                });
            }
            if !has_finish {
                ui.horizontal(|ui| {
                    ui.colored_label(s.warn, "缺少 end, Finish");
                    if s.button(ui, "补充结束步骤", edit).clicked() {
                        script.selected = script.draft.steps.len();
                        script.remember(Undo::Inserted(script.draft.steps.len()));
                        script.draft.steps.push(EditStep::empty(&ids, "end"));
                        dirty = true;
                    }
                });
            }
        }
        if dirty {
            script.edit()
        }
        if !script.check.is_empty() {
            ScrollArea::vertical().max_height(66.).show(ui, |ui| {
                for line in script.check.lines() {
                    let at = locate(&script.draft, line, script.raw.is_some());
                    let text = s.sub(line).color(if script.success { s.ok } else { s.bad });
                    if let Some(cell) = at.filter(|_| edit) {
                        ui.horizontal(|ui| {
                            let to = if script.raw.is_some() {
                                "定位原文".to_owned()
                            } else {
                                format!("定位第 {} 行", cell.0 + 1)
                            };
                            if ui.link(to).clicked()
                                || ui.add(Label::new(text).sense(Sense::click())).clicked()
                            {
                                script.jump = Some(cell);
                                ui.ctx().request_repaint();
                            }
                        });
                    } else {
                        ui.label(text);
                    }
                }
            });
        } else if script.raw.is_none() && has_finish {
            ui.label(s.sub("选择左侧步骤序号查看设备地址和目标流量。结束步骤按填写的目标执行。"));
        }
    }
}
