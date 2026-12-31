//! Linux/WSL folder picker that also works without a desktop portal or Zenity.

use std::path::{Path, PathBuf};

use eframe::egui;

use super::{dialog_frame, pick_workspace_folder};

pub(super) struct WorkspacePicker {
    current: PathBuf,
    path: String,
    children: Vec<String>,
    error: Option<&'static str>,
}

impl WorkspacePicker {
    pub(super) fn new(initial: Option<&Path>) -> Self {
        let current = initial
            .map(Path::to_path_buf)
            .filter(|path| path.is_dir())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|path| path.is_dir())
            })
            .unwrap_or_else(|| PathBuf::from("/"));
        let mut picker = Self {
            current: PathBuf::new(),
            path: String::new(),
            children: Vec::new(),
            error: None,
        };
        picker.enter(current);
        picker
    }

    fn enter(&mut self, directory: PathBuf) {
        let Some(path) = directory.to_str().filter(|_| directory.is_dir()) else {
            self.error = Some("请选择已存在的文件夹 / Choose an existing folder.");
            return;
        };
        self.path = path.to_owned();
        self.current = directory;
        self.error = None;
        self.children.clear();
        match std::fs::read_dir(&self.current) {
            Ok(entries) => {
                self.children.extend(entries.filter_map(|entry| {
                    let entry = entry.ok()?;
                    let name = entry.file_name().into_string().ok()?;
                    (!name.starts_with('.') && entry.path().is_dir()).then_some(name)
                }));
                self.children
                    .sort_by_cached_key(|name| (name.to_lowercase(), name.clone()));
            }
            Err(_) => self.error = Some("无法读取文件夹 / Cannot read folder."),
        }
    }

    /// Returns `(closed, selected_path)`. Cancel leaves the workspace untouched.
    pub(super) fn show(&mut self, context: &egui::Context) -> (bool, Option<String>) {
        let mut selected = None;
        let dialog = egui::Modal::new(egui::Id::unique("workspace_picker"))
            .frame(dialog_frame())
            .show(context, |ui| {
                ui.set_width(490.0);
                ui.heading("选择工作文件夹 / Select workspace folder");
                let mut navigate = None;
                ui.horizontal(|ui| {
                    if ui.button("上一级 / Up").clicked() {
                        navigate = self.current.parent().map(Path::to_path_buf);
                    }
                    let path = ui.add(
                        egui::TextEdit::singleline(&mut self.path)
                            .desired_width(325.0)
                            .hint_text("文件夹路径 / Folder path"),
                    );
                    if ui.button("前往 / Go").clicked()
                        || (path.lost_focus()
                            && ui.input(|input| input.key_pressed(egui::Key::Enter)))
                    {
                        navigate = Some(PathBuf::from(&self.path));
                    }
                });
                egui::ScrollArea::vertical()
                    .max_height(240.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        for name in &self.children {
                            if ui.selectable_label(false, name).clicked() {
                                navigate = Some(self.current.join(name));
                            }
                        }
                    });
                if let Some(directory) = navigate {
                    self.enter(directory);
                }
                if let Some(error) = self.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                ui.horizontal(|ui| {
                    if ui.button("系统对话框… / System Dialog…").clicked() {
                        selected = pick_workspace_folder(Some(&self.current));
                    }
                    if ui.button("选择文件夹 / Select Folder").clicked() {
                        if Path::new(&self.path).is_dir() {
                            selected = Some(self.path.clone());
                        } else {
                            self.error = Some("请选择已存在的文件夹 / Choose an existing folder.");
                        }
                    }
                    if ui.button("取消 / Cancel").clicked() {
                        ui.close();
                    }
                });
            });
        (selected.is_some() || dialog.should_close(), selected)
    }
}
