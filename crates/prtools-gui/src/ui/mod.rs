//! egui 渲染层（L5 全页面，按 Python Tk 界面 1:1 复刻）。
//!
//! 语义权威：
//! - 布局 / 文案：`prtools/app/desktop_gui.py:230-700`；
//! - 导航顺序与文案：`desktop_gui.py:331-336`、`test_desktop_gui.py:311-325`；
//! - 窗口尺寸：1280×820、最小 1120×720（desktop_gui.py:82-83，AC-N31）；
//! - 左侧仓库栏宽度 220（desktop_gui.py:259-261，test 322）；
//! - 视觉：ttk `clam` 主题（背景 `#dcdad5`、白色字段、深灰选中、经典控件），
//!   见 [`theme`]；页面代码只调用主题辅助函数。
//! - 渲染只读 [`AppState`] 并调用状态机动作；Token 输入控件使用
//!   `TextEdit::password(true)`，提交后清空输入缓冲区，状态树不保存 Token。

pub mod fonts;
pub mod theme;
#[cfg(target_os = "linux")]
mod workspace_picker;

use eframe::egui;

use crate::app_state::{AppState, BranchField, Job, Page, WORKFLOW_STATUSES};

/// 窗口标题（desktop_gui.py:81 `self.title("GitHub PR 小助手 · Desktop")`）。
pub const WINDOW_TITLE: &str = "GitHub PR 小助手 · Desktop";
const SWAP_LABEL: &str = "⇄ 交换分支并重新比较 / Swap and compare";

/// 手动 PAT 输入提示（desktop_gui.py:861-862 `simpledialog.askstring` 原文）。
const TOKEN_PROMPT: &str = "请输入此仓库使用的 GitHub PAT：\n用户名由 PAT 验证的账号提供；PAT 填在密码位置。验证成功后按仓库保存，不覆盖另一个仓库。";

/// 环境下拉的当前显示文案（对齐 Python `current(index)` 的只读回显）。
fn current_env_label(state: &AppState) -> String {
    state
        .workflow_environment
        .as_ref()
        .map(|key| {
            state
                .workflow_environment_options
                .iter()
                .find(|(option, _)| option.as_deref() == Some(key.as_str()))
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| key.clone())
        })
        .unwrap_or_else(|| "全部 / All".to_string())
}

/// 六个导航页签文案与顺序（desktop_gui.py:331-336）。
pub const NAV_PAGES: [&str; 6] = [
    "Workflow / 部署",
    "Tags / 标签",
    "代码差异 / Changes",
    "PR 与审核人 / PR & Reviewers",
    "Source 提交记录 / Source Commits",
    "运行日志 / Activity",
];

/// 原生文件夹选择对话框（desktop_gui.py:703-706 `browse`）：
/// `filedialog.askdirectory(parent=self, mustexist=True)`。
///
/// 取消返回 `None`（调用方保持当前状态不变）；选中返回已存在的目录路径。
pub fn pick_workspace_folder(initial: Option<&std::path::Path>) -> Option<String> {
    let mut dialog = rfd::FileDialog::new().set_title("选择工作文件夹 / Select workspace folder");
    if let Some(initial) = initial {
        dialog = dialog.set_directory(initial);
    }
    dialog
        .pick_folder()
        .map(|path| path.to_string_lossy().into_owned())
}

/// 默认窗口尺寸（逻辑点，desktop_gui.py:82）。
pub const WINDOW_DEFAULT_WIDTH: f32 = 1280.0;
pub const WINDOW_DEFAULT_HEIGHT: f32 = 820.0;
/// 最小窗口尺寸（逻辑点，desktop_gui.py:83）。
pub const WINDOW_MIN_WIDTH: f32 = 1120.0;
pub const WINDOW_MIN_HEIGHT: f32 = 720.0;
/// 左侧仓库栏宽度（desktop_gui.py:259-261）。
pub const SIDEBAR_WIDTH: f32 = 220.0;

/// 测试注入的系统文件夹选择器替代实现。
type FolderPickerOverride = fn(Option<&std::path::Path>) -> Option<String>;

/// UI 瞬时状态：仅存在于 egui 层，不属于 [`AppState`]。
///
/// - `token_input`：手输 PAT 输入缓冲区，提交后立即清空，绝不保存；
/// - `show_token_input`：是否展开手动 Token 输入框（对应 Python 对话框）。
pub struct DesktopUi {
    #[cfg(target_os = "linux")]
    workspace_picker: Option<workspace_picker::WorkspacePicker>,
    /// Linux 上显式设置 `PRTOOLS_FORCE_NATIVE_DIALOG=0` 时回退应用内选择器；
    /// 默认使用系统原生对话框。
    #[cfg(target_os = "linux")]
    use_in_app_picker: bool,
    /// 测试注入：替代真实 rfd 对话框，避免测试环境弹窗/阻塞。
    folder_picker_override: Option<FolderPickerOverride>,
    token_input: String,
    show_token_input: bool,
    /// 连接诊断弹窗（desktop_gui.py:841-860 `_show_connection_help`）。
    help_window: bool,
}

impl Default for DesktopUi {
    fn default() -> Self {
        Self::new()
    }
}

impl DesktopUi {
    pub fn new() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            workspace_picker: None,
            #[cfg(target_os = "linux")]
            use_in_app_picker: std::env::var("PRTOOLS_FORCE_NATIVE_DIALOG").ok().as_deref()
                == Some("0"),
            folder_picker_override: None,
            token_input: String::new(),
            show_token_input: false,
            help_window: false,
        }
    }

    /// 测试/兜底：切换为应用内目录选择器（Linux 专用，其他平台无效果）。
    pub fn set_in_app_picker(&mut self, enabled: bool) {
        #[cfg(target_os = "linux")]
        {
            self.use_in_app_picker = enabled;
        }
        #[cfg(not(target_os = "linux"))]
        let _ = enabled;
    }

    /// 测试注入：替代系统文件夹对话框的返回值。
    pub fn set_folder_picker_override(&mut self, picker: Option<FolderPickerOverride>) {
        self.folder_picker_override = picker;
    }

    fn pick_folder_native(&self, initial: Option<&std::path::Path>) -> Option<String> {
        match self.folder_picker_override {
            Some(picker) => picker(initial),
            None => pick_workspace_folder(initial),
        }
    }

    /// 渲染一帧并返回用户触发的待执行任务（由 egui App 交给后台运行时）。
    pub fn draw(&mut self, ui: &mut egui::Ui, state: &mut AppState) -> Option<Job> {
        let mut job: Option<Job> = None;

        // ---- 工作文件夹（desktop_gui.py:250-256，LabelFrame）---------------
        theme::group_box(ui, "工作文件夹 / Workspace", |ui| {
            ui.horizontal(|ui| {
                let browse_enabled = state.can_browse();
                // 按钮固定在右侧，字段占满左侧剩余宽度（Python grid columnconfigure weight=1）。
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            browse_enabled,
                            egui::Button::new("选择工作文件夹… / Browse…"),
                        )
                        .clicked()
                    {
                        let initial = (!state.workspace_path.is_empty())
                            .then(|| std::path::Path::new(&state.workspace_path));
                        #[cfg(target_os = "linux")]
                        if self.use_in_app_picker {
                            self.workspace_picker =
                                Some(workspace_picker::WorkspacePicker::new(initial));
                        } else if let Some(picked) = self.pick_folder_native(initial) {
                            job = state.select_workspace(&picked, true);
                        }
                        #[cfg(not(target_os = "linux"))]
                        if let Some(picked) = self.pick_folder_native(initial) {
                            job = state.select_workspace(&picked, true);
                        }
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let field_w = ui.available_width().max(120.0);
                        theme::value_field(ui, &state.workspace_path, field_w);
                    });
                });
            });
        });

        // ---- Panedwindow：左侧仓库栏 | 右侧主区（desktop_gui.py:257-273）----
        let panes_height = ui.available_height();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;

            // 左侧：Git 仓库（desktop_gui.py:259-270，宽度 220）。
            ui.vertical(|ui| {
                ui.set_width(SIDEBAR_WIDTH + 17.0);
                theme::group_box(ui, "Git 仓库 / Repositories", |ui| {
                    ui.set_min_height((panes_height - 44.0).max(200.0));
                    theme::field_area(ui, |ui| {
                        ui.set_min_height((panes_height - 54.0).max(190.0));
                        egui::ScrollArea::vertical()
                            .id_salt("repo_tree")
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if !state.workspace_path.is_empty() {
                                    let root_label = format!("▾ {}", state.workspace_path);
                                    let _ = theme::tree_row(ui, 2.0, root_label.as_str(), false);
                                }
                                let repositories = state.workspace_repositories.clone();
                                let mut chosen: Option<String> = None;
                                for repository in &repositories {
                                    let selected = state.repo_path == repository.path;
                                    if theme::tree_row(ui, 16.0, repository.name.as_str(), selected)
                                    {
                                        chosen = Some(repository.path.clone());
                                    }
                                }
                                if let Some(path) = chosen {
                                    job = state.repository_selected(Some(path.as_str()));
                                }
                            });
                    });
                });
            });

            ui.add_space(4.0);
            ui.separator();
            ui.add_space(8.0);

            // 右侧主区（desktop_gui.py:271-689）。
            ui.vertical(|ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;

                // 标题行：应用名 / 账号 / 断开（desktop_gui.py:276-279）。
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("GitHub PR 小助手")
                            .family(egui::FontFamily::Name("bold".into()))
                            .size(theme::FONT_SIZE_TITLE)
                            .color(theme::TITLE),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(state.can_sign_out(), egui::Button::new("断开 / Sign out"))
                            .clicked()
                        {
                            job = state.sign_out(false);
                        }
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(state.account.as_str()).color(theme::TEXT));
                    });
                });
                ui.add_space(2.0);

                // 当前仓库（desktop_gui.py:281-294）。
                theme::group_box(ui, "当前仓库 / Selected repository", |ui| {
                    ui.horizontal(|ui| {
                        // 右侧按钮固定，仓库路径占满左侧剩余宽度并截断（Python grid col0 weight=1）。
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add_enabled(
                                    state.can_use_token(),
                                    egui::Button::new("使用 Token… / Use token…"),
                                )
                                .clicked()
                            {
                                self.show_token_input = !self.show_token_input;
                            }
                            if ui
                                .add_enabled(
                                    state.can_connect(),
                                    egui::Button::new("重新连接 / Reconnect"),
                                )
                                .clicked()
                            {
                                job = state.connect(None);
                            }
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let path_w = ui.available_width().max(80.0);
                                    ui.allocate_ui_with_layout(
                                        egui::vec2(path_w, 20.0),
                                        egui::Layout::left_to_right(egui::Align::Center),
                                        |ui| {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(state.repo_path.as_str())
                                                        .color(theme::TEXT),
                                                )
                                                .truncate()
                                                .selectable(false),
                                            );
                                        },
                                    );
                                },
                            );
                        });
                    });
                    ui.horizontal(|ui| {
                        // 右侧 Origin 标签与 Help 按钮固定，远程地址字段占满左侧剩余宽度。
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("连接诊断 / Help").clicked() {
                                self.help_window = true;
                            }
                            ui.add_space(4.0);
                            ui.label("远程地址 / Origin");
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    let field_w = ui.available_width().max(120.0);
                                    theme::value_field(ui, state.origin_url.as_str(), field_w);
                                },
                            );
                        });
                    });
                    // 手动 Token 输入（Python 为模态对话框；受控偏离：内联行）。
                    if self.show_token_input || state.token_prompt_requested {
                        ui.add(
                            egui::Label::new(egui::RichText::new(TOKEN_PROMPT).color(theme::TEXT))
                                .wrap(),
                        );
                        ui.horizontal(|ui| {
                            ui.label("GitHub PAT");
                            theme::secret_field(ui, &mut self.token_input, !state.busy, 240.0);
                            if ui
                                .add_enabled(!state.busy, egui::Button::new("确定 / OK"))
                                .clicked()
                            {
                                let input = std::mem::take(&mut self.token_input);
                                self.show_token_input = false;
                                if !input.is_empty() {
                                    job = state.submit_token(&input);
                                }
                            }
                            if ui.button("取消 / Cancel").clicked() {
                                self.token_input.clear();
                                self.show_token_input = false;
                                state.dismiss_token_prompt();
                            }
                        });
                    }
                });

                // 远程分支（desktop_gui.py:296-320 + G1b 选择器）。
                theme::group_box(ui, "远程分支 / Remote branches", |ui| {
                    let editable = state.branch_choices_editable();
                    let row_w = ui.available_width();
                    let gap = ui.spacing().item_spacing.x;
                    let compare_label = state.compare_button_text().to_string();
                    let compare_w = theme::button_width(ui, compare_label.as_str());
                    let fetch_w = theme::button_width(ui, "Fetch origin / 同步远程");
                    let refresh_w = theme::button_width(ui, "刷新分支 / Branches");
                    let base_label_w = theme::text_width(ui, "Base · 远程");
                    let source_label_w = theme::text_width(ui, "Source · 远程");
                    // 两个标签、四个按钮和七个控件间距。
                    let fixed_w = base_label_w
                        + source_label_w
                        + compare_w
                        + fetch_w
                        + refresh_w
                        + theme::button_width(ui, "⇄")
                        + 7.0 * gap;
                    let combo_w = ((row_w - fixed_w) / 2.0).clamp(60.0, 230.0);
                    let mut base_right = 0.0;
                    let mut source_right = 0.0;
                    let mut fetch_right = 0.0;
                    let mut base_has_focus = false;
                    let mut source_has_focus = false;
                    let mut branch_box_rects: [Option<egui::Rect>; 2] = [None, None];
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.label("Base · 远程");
                        let (base_response, base_rect, base_arrow) =
                            theme::edit_combo(ui, &mut state.base_search, editable, combo_w);
                        base_right = base_rect.right();
                        branch_box_rects[0] = Some(base_rect);
                        if base_response.has_focus() {
                            state.focused_branch_field = Some(BranchField::Base);
                            base_has_focus = true;
                        }
                        if base_response.changed() {
                            // 编辑过程中焦点就在该输入框；先同步焦点再触发筛选
                            // （Python `focus_get() is box`，desktop_gui.py:3796）。
                            state.focused_branch_field = Some(BranchField::Base);
                            base_has_focus = true;
                            state.branch_input_changed(BranchField::Base);
                        }
                        if base_arrow {
                            // 对应 Tk Combobox 右侧下拉箭头：保持输入框焦点并展开候选。
                            base_response.request_focus();
                            state.focused_branch_field = Some(BranchField::Base);
                            base_has_focus = true;
                            state.toggle_branch_dropdown(BranchField::Base);
                        }
                        if ui.add_enabled(state.can_compare(), egui::Button::new("⇄"))
                            .on_hover_text(SWAP_LABEL)
                            .clicked()
                        {
                            job = state.swap_and_compare();
                        }
                        ui.label("Source · 远程");
                        let (source_response, source_rect, source_arrow) =
                            theme::edit_combo(ui, &mut state.source_search, editable, combo_w);
                        source_right = source_rect.right();
                        branch_box_rects[1] = Some(source_rect);
                        if source_response.has_focus() {
                            state.focused_branch_field = Some(BranchField::Source);
                            source_has_focus = true;
                        }
                        if source_response.changed() {
                            state.focused_branch_field = Some(BranchField::Source);
                            source_has_focus = true;
                            state.branch_input_changed(BranchField::Source);
                        }
                        if source_arrow {
                            source_response.request_focus();
                            state.focused_branch_field = Some(BranchField::Source);
                            source_has_focus = true;
                            state.toggle_branch_dropdown(BranchField::Source);
                        }
                        if ui
                            .add_enabled(
                                state.can_compare(),
                                egui::Button::new(compare_label.as_str()),
                            )
                            .clicked()
                        {
                            job = state.compare();
                        }
                        let can_fetch = state.repo_info.is_some() && !state.busy;
                        let fetch_response =
                            ui.add_enabled(can_fetch, egui::Button::new("Fetch origin / 同步远程"));
                        fetch_right = fetch_response.rect.right();
                        if fetch_response.clicked() {
                            job = state.fetch_remote();
                        }
                        if ui
                            .add_enabled(can_fetch, egui::Button::new("刷新分支 / Branches"))
                            .clicked()
                        {
                            job = state.refresh_origin_branches();
                        }
                    });
                    // 第二行：计数右对齐到对应筛选框，提示右对齐到 Fetch（desktop_gui.py:315-318）。
                    let (row_rect, _) =
                        ui.allocate_exact_size(egui::vec2(row_w, 16.0), egui::Sense::hover());
                    let painter = ui.painter();
                    let font =
                        egui::FontId::new(theme::FONT_SIZE_BODY, egui::FontFamily::Proportional);
                    let paint_right = |text: &str, right: f32, color: Color32| -> egui::Rect {
                        let galley = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
                        let x = (right - galley.size().x).max(row_rect.left());
                        let y = row_rect.center().y - galley.size().y * 0.5;
                        let rect = egui::Rect::from_min_size(egui::Pos2::new(x, y), galley.size());
                        painter.galley(egui::Pos2::new(x, y), galley, color);
                        rect
                    };
                    let _ = paint_right(
                        state.base_search_count.as_str(),
                        base_right - 16.0,
                        theme::TEXT,
                    );
                    let source_count = paint_right(
                        state.source_search_count.as_str(),
                        source_right - 8.0,
                        theme::TEXT,
                    );
                    let hint_text = "输入筛选 · Enter 确认 / Type to filter · Enter to select";
                    let hint_galley =
                        painter.layout_no_wrap(hint_text.to_owned(), font.clone(), theme::SUBTITLE);
                    let desired_left = fetch_right - hint_galley.size().x;
                    let min_left = (source_count.right() + gap.max(12.0)).max(row_rect.left());
                    let max_left = (row_rect.right() - hint_galley.size().x).max(row_rect.left());
                    let hint_x = desired_left.max(min_left).min(max_left);
                    let hint_y = row_rect.center().y - hint_galley.size().y * 0.5;
                    painter.galley(
                        egui::Pos2::new(hint_x, hint_y),
                        hint_galley,
                        theme::SUBTITLE,
                    );
                    // 分支过滤建议列表：Tk Listbox 浮层贴在输入框正下方、
                    // 同宽、最多 7 行、当前高亮浅灰（desktop_gui.py:3805-3841）。
                    if let Some(field) = state.branch_suggestion_field {
                        let slot = match field {
                            BranchField::Base => 0,
                            BranchField::Source => 1,
                        };
                        let anchor = branch_box_rects[slot].unwrap_or(egui::Rect::NOTHING);
                        let values = state.branch_suggestion_values.clone();
                        let selected = state.branch_suggestion_selected;
                        if let Some(index) =
                            theme::branch_suggestion_list(ui, anchor, &values, selected)
                        {
                            job = state.click_branch_suggestion(index);
                        } else if job.is_none() {
                            // 键盘：Tk 输入框上的 `<Down>`/`<Up>` 返回 "break" 并循环钳制，
                            // `<Return>` 确认高亮/精确/唯一匹配，`<Escape>` 恢复已选分支。
                            // 仅当该字段输入框仍持有焦点且建议框打开时生效。
                            let (down, up, enter, escape) = ui.input(|input| {
                                (
                                    input.key_pressed(egui::Key::ArrowDown),
                                    input.key_pressed(egui::Key::ArrowUp),
                                    input.key_pressed(egui::Key::Enter),
                                    input.key_pressed(egui::Key::Escape),
                                )
                            });
                            if down {
                                state.move_branch_suggestion(field, 1);
                            }
                            if up {
                                state.move_branch_suggestion(field, -1);
                            }
                            if enter {
                                job = state.accept_branch_input(field);
                            }
                            if escape {
                                state.cancel_branch_input(field);
                            }
                        }
                    } else if job.is_none() {
                        // Tk Combobox 无自定义筛选浮层时，Down/Up 交给原生下拉：
                        // 打开同一候选列表（当前已选分支高亮），并保持输入焦点。
                        let focused = match (base_has_focus, source_has_focus) {
                            (true, _) => Some(BranchField::Base),
                            (_, true) => Some(BranchField::Source),
                            _ => None,
                        };
                        if let Some(field) = focused {
                            let (down, up) = ui.input(|input| {
                                (
                                    input.key_pressed(egui::Key::ArrowDown),
                                    input.key_pressed(egui::Key::ArrowUp),
                                )
                            });
                            if down || up {
                                state.open_branch_dropdown(field);
                            }
                        }
                    }
                    // 失焦（Tk `<FocusOut>` → `_hide_branch_suggestions`，desktop_gui.py:220）：
                    // 只收起建议列表，不擅自回滚尚未确认的输入。放在建议框点击/键盘处理
                    // 之后，避免点击列表项或按 Enter/Escape 时同帧失焦抢先清掉列表。
                    if !base_has_focus && !source_has_focus && state.focused_branch_field.is_some()
                    {
                        state.focused_branch_field = None;
                        state.hide_branch_suggestions();
                    }
                    if let Some(warning) = state.branch_save_warning.clone() {
                        ui.horizontal(|ui| {
                            ui.label("分支选择未保存 / Branches not saved");
                            ui.label(warning.as_str());
                            if ui.button("确定 / OK").clicked() {
                                state.dismiss_branch_save_warning();
                            }
                        });
                    }
                });

                // Notebook 页签 + 页面（desktop_gui.py:322-337）。
                // 状态栏固定在底部，notebook 在剩余高度内做有界布局。
                let active_page = state.selected_page.index();
                let main_w = ui.available_width();
                let tab_h = (ui.available_height() - 24.0).max(120.0);
                let mut tab_clicked = None;
                ui.allocate_ui_with_layout(
                    egui::vec2(main_w, tab_h),
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        let (clicked, _) = theme::tab_panel(ui, &NAV_PAGES, active_page, |ui| {
                            match state.selected_page {
                                Page::Activity => {
                                    draw_activity_page(ui, state, &mut job);
                                }
                                Page::Workflow => {
                                    draw_workflow_page(ui, state, &mut job);
                                }
                                Page::Tags => {
                                    draw_tags_page(ui, state, &mut job);
                                }
                                Page::Changes => {
                                    draw_changes_page(ui, state, &mut job);
                                }
                                Page::Pr => {
                                    draw_pr_page(ui, state, &mut job);
                                }
                                Page::Commits => {
                                    draw_commits_page(ui, state, &mut job);
                                }
                            }
                        });
                        tab_clicked = clicked;
                    },
                );
                if let Some(index) = tab_clicked {
                    let page = Page::from_index(index);
                    if state.last_page_different(page) {
                        state.notebook_tab_changed(page);
                    }
                    state.selected_page = page;
                }

                // 状态栏（desktop_gui.py:687-688 实际使用默认 TLabel 样式：BG 底、黑色文字）。
                ui.add(
                    egui::Label::new(egui::RichText::new(state.status.as_str()).color(theme::TEXT))
                        .wrap(),
                );
            });
        });

        // ---- 连接诊断弹窗（desktop_gui.py:841-860）--------------------------
        if self.help_window {
            let mut open = true;
            let mut close_clicked = false;
            egui::Window::new("连接诊断 / Connection Help")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .frame(dialog_frame())
                .open(&mut open)
                .show(ui.ctx(), |ui| {
                    ui.label(egui::RichText::new(CONNECTION_HELP_TEXT).color(theme::TEXT));
                    ui.add_space(6.0);
                    if ui.button("确定 / OK").clicked() {
                        close_clicked = true;
                    }
                });
            self.help_window = open && !close_clicked;
        }

        #[cfg(target_os = "linux")]
        if let Some(picker) = &mut self.workspace_picker {
            let (finished, selection) = picker.show(ui.ctx());
            if finished {
                self.workspace_picker = None;
            }
            if let Some(path) = selection {
                job = state.select_workspace(&path, true);
            }
        }

        job.or_else(|| state.initial_fetch_job())
            .or_else(|| state.drain_pending_jobs())
    }
}

use eframe::egui::Color32;

/// Tk 对话框窗口外观（方角、浅灰底、细边框）。
fn dialog_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(theme::BG)
        .stroke(egui::Stroke::new(1.0, theme::FIELD_BORDER))
        .corner_radius(egui::CornerRadius::same(0))
        .inner_margin(egui::Margin::same(12))
}

/// 可滚动白底文本区域（Treeview / Text 公共外壳）。
/// 固定列宽单元格：显式撑满列宽，避免 `allocate_ui_with_layout` 按内容塌缩。
fn fixed_column_ui<R>(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    layout: egui::Layout,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.allocate_ui_with_layout(egui::vec2(width, height), layout, |ui| {
        ui.set_min_width(width);
        ui.set_max_width(width);
        ui.set_min_height(height);
        add(ui)
    })
    .inner
}

fn scroll_field<R>(
    ui: &mut egui::Ui,
    id: &str,
    width: f32,
    height: f32,
    both: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::NONE
        .fill(theme::FIELD_BG)
        .stroke(egui::Stroke::new(1.0, theme::FIELD_BORDER))
        .corner_radius(egui::CornerRadius::same(0))
        .inner_margin(egui::Margin::same(1))
        .show(ui, |ui| {
            // `width`/`height` 为控件外框尺寸（含内边距与 1px 边框）。
            let inner_w = (width - 4.0).max(0.0);
            let inner_h = (height - 4.0).max(0.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_min_height(inner_h);
            let area = if both {
                egui::ScrollArea::both()
            } else {
                egui::ScrollArea::vertical()
            };
            area.id_salt(id)
                .min_scrolled_width(inner_w)
                .min_scrolled_height(inner_h)
                .max_height(inner_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // 滚动内容始终纵向排列（即使外层是 horizontal_top，
                    // 例如 PR 审核人两列列表），否则列表项会横向排开撑破列宽。
                    ui.set_min_width(inner_w);
                    ui.set_max_width(inner_w);
                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                        ui.set_min_width(inner_w);
                        ui.set_max_width(inner_w);
                        ui.set_min_height(inner_h);
                        add(ui)
                    })
                    .inner
                })
                .inner
        })
        .inner
}

// ============================================================================
// Activity 页（desktop_gui.py:633-646、3278-3304）
// ============================================================================

fn draw_activity_page(ui: &mut egui::Ui, state: &mut AppState, job: &mut Option<Job>) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(
                "本次运行记录（不含 token、远程 URL 或本地路径） / Current session log (redacted)",
            )
            .color(theme::TEXT),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .add_enabled(!state.busy, egui::Button::new("刷新 / Refresh"))
                .clicked()
            {
                *job = state.refresh_activity();
            }
        });
    });
    ui.add_space(4.0);
    let rows = state.activity_rows.clone();
    let avail_w = ui.available_width();
    let height = ui.available_height().max(120.0);
    // Python 列宽 110/180/100/520，详情列可伸展；宽度不足时横向滚动。
    let table_w = (avail_w - 4.0).max(910.0);
    let columns = [
        theme::TableColumn {
            title: "时间 / Time",
            width: 110.0,
        },
        theme::TableColumn {
            title: "操作 / Operation",
            width: 180.0,
        },
        theme::TableColumn {
            title: "结果 / Result",
            width: 100.0,
        },
        theme::TableColumn {
            title: "详情 / Details",
            width: table_w - 390.0,
        },
    ];
    scroll_field(ui, "activity_table", avail_w, height, true, |ui| {
        theme::table_header(ui, &columns, table_w);
        if rows.is_empty() {
            let cells = [
                ("—", columns[0].width),
                ("—", columns[1].width),
                ("—", columns[2].width),
                ("No activity yet / 暂无运行记录", columns[3].width),
            ];
            let _ = theme::table_row(ui, table_w, 0.0, &cells, false, None);
            return;
        }
        for row in &rows {
            let color = match row.tag.as_str() {
                "ok" => Some(Color32::from_rgb(0x18, 0x79, 0x4e)),
                "warning" => Some(Color32::from_rgb(0x8a, 0x5a, 0x00)),
                "error" => Some(Color32::from_rgb(0xb4, 0x23, 0x18)),
                "started" => Some(Color32::from_rgb(0x57, 0x60, 0x6a)),
                "skipped" => Some(Color32::from_rgb(0x6e, 0x77, 0x81)),
                _ => None,
            };
            let cells = [
                (row.time.as_str(), columns[0].width),
                (row.stage.as_str(), columns[1].width),
                (row.outcome.as_str(), columns[2].width),
                (row.detail.as_str(), columns[3].width),
            ];
            let _ = theme::table_row(ui, table_w, 0.0, &cells, false, color);
        }
    });
}

// ============================================================================
// Workflow 页（desktop_gui.py:399-503、1343-2150）
// ============================================================================

fn draw_workflow_page(ui: &mut egui::Ui, state: &mut AppState, job: &mut Option<Job>) {
    // ---- 头部：名称 / 刷新 / 加载更多（desktop_gui.py:405-415）----
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Workflow · 只读 / Read only").color(theme::TEXT));
        let mut name_display = state.workflow_name.clone();
        theme::value_field(ui, name_display.as_str(), 230.0);
        name_display.clear();
        let retry = state.workflow_needs_retry();
        let refresh_label = if retry {
            "尝试刷新 / Retry"
        } else {
            "刷新 / Refresh"
        };
        if ui
            .add_enabled(
                state.repo_info.is_some()
                    && (!state.busy || state.association_worker)
                    && !state.workflow_revalidate_pending,
                egui::Button::new(refresh_label),
            )
            .clicked()
        {
            *job = state.load_workflow_tags(true, true, true);
        }
        if ui
            .add_enabled(
                !state.busy && state.workflow_has_more,
                egui::Button::new("加载更多 / Load more"),
            )
            .clicked()
        {
            *job = state.load_workflow_tags(false, true, false);
        }
    });

    // ---- 过滤行（desktop_gui.py:417-425）--------------------
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("环境 / Env").color(theme::TEXT));
        let env_label = current_env_label(state);
        let options: Vec<String> = state
            .workflow_environment_options
            .iter()
            .map(|(_, label)| label.clone())
            .collect();
        if let Some(index) =
            theme::combo_box(ui, "workflow_env", !state.busy, &env_label, 175.0, &options)
        {
            state.workflow_environment_changed(index);
        }
        ui.add_space(8.0);
        ui.label(egui::RichText::new("状态 / Status").color(theme::TEXT));
        if state.workflow_environment.is_some() {
            let status_options: Vec<String> =
                WORKFLOW_STATUSES.iter().map(|s| s.to_string()).collect();
            let selected = WORKFLOW_STATUSES[if state.workflow_all_statuses { 1 } else { 0 }];
            if let Some(index) = theme::combo_box(
                ui,
                "workflow_status",
                !state.busy,
                selected,
                140.0,
                &status_options,
            ) {
                state.workflow_status_changed(index);
            }
        } else {
            theme::combo_box(
                ui,
                "workflow_status",
                false,
                WORKFLOW_STATUSES[0],
                140.0,
                &[],
            );
        }
    });
    ui.add_space(4.0);

    // ---- Panedwindow：运行列表 | 运行详情（desktop_gui.py:427-500）----
    let available_h = ui.available_height();
    // 页脚结果区固定高度并内部纵向滚动（Python 为带滚动条的 footer canvas）。
    let footer_h = 42.0;
    let body_h = (available_h - footer_h - 8.0).max(140.0);
    let total_w = ui.available_width();
    let list_w = ((total_w - 10.0) * 0.58).max(300.0);
    let detail_w = (total_w - list_w - 10.0).max(220.0);
    let titles = state.workflow_column_titles();
    let result_text = state.workflow_result.clone();
    let detail_text = state.workflow_detail_message.clone();
    let selected_index = state.workflow_selected_index.clone();
    let rows_snapshot: Vec<(String, String, String, String, String, String, bool)> = state
        .workflow_row_views
        .iter()
        .map(|view| {
            let tag = view
                .iid
                .parse::<usize>()
                .ok()
                .and_then(|index| state.workflow_rows.get(index))
                .and_then(|row| row.get("tag"))
                .and_then(serde_json::Value::as_str)
                .unwrap_or("—")
                .to_string();
            (
                view.iid.clone(),
                tag,
                view.state.clone(),
                view.env.clone(),
                view.time.clone(),
                view.run_label.clone(),
                view.failed,
            )
        })
        .collect();
    let mut clicked_iid: Option<String> = None;

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // 左：运行列表（ttk.Treeview）。
        ui.vertical(|ui| {
            ui.set_width(list_w);
            let columns = [
                theme::TableColumn {
                    title: "Tag / ref",
                    width: 110.0,
                },
                theme::TableColumn {
                    title: titles.0,
                    width: 130.0,
                },
                theme::TableColumn {
                    title: titles.1,
                    width: 110.0,
                },
                theme::TableColumn {
                    title: titles.2,
                    width: 155.0,
                },
                theme::TableColumn {
                    title: "Run",
                    width: 75.0,
                },
            ];
            // Python Treeview 列宽总和 580；窄窗口下保持列宽并横向滚动。
            let table_w = (list_w - 4.0).max(580.0);
            scroll_field(ui, "workflow_runs", list_w, body_h, true, |ui| {
                theme::table_header(ui, &columns, table_w);
                for (iid, tag, state_text, env, time, run_label, failed) in &rows_snapshot {
                    let selected = selected_index.as_deref() == Some(iid.as_str());
                    let color = if *failed {
                        Some(Color32::from_rgb(0xb4, 0x23, 0x18))
                    } else {
                        None
                    };
                    let cells = [
                        (tag.as_str(), columns[0].width),
                        (state_text.as_str(), columns[1].width),
                        (env.as_str(), columns[2].width),
                        (time.as_str(), columns[3].width),
                        (run_label.as_str(), columns[4].width),
                    ];
                    if theme::table_row(ui, table_w, 0.0, &cells, selected, color) {
                        clicked_iid = Some(iid.clone());
                    }
                }
            });
        });
        ui.add_space(10.0);
        // 右：运行详情（ttk.LabelFrame + 画布 + 底部动作行）。
        ui.vertical(|ui| {
            ui.set_width(detail_w);
            ui.set_max_width(detail_w);
            theme::group_box(ui, "运行详情 / Run details", |ui| {
                let detail_inner_w = ui.available_width();
                let checkbox_label = "显示其他关联分支 / Show other reachable branches";
                let checkbox_w = 18.0 + 6.0 + theme::text_width(ui, checkbox_label);
                let open_w = theme::button_width(ui, "在 GitHub 查看 / Open on GitHub");
                let action_single_row =
                    checkbox_w + ui.spacing().item_spacing.x + open_w <= detail_inner_w;
                let action_h = if action_single_row {
                    26.0
                } else {
                    26.0 * 2.0 + 6.0
                };
                // group_box 4 + 边框/内边距 23 + 画布外框 8 + 画布与动作行间距 8。
                let canvas_h = (body_h - (4.0 + 23.0 + 8.0 + 8.0 + action_h)).max(100.0);
                let canvas_inner_w = (detail_inner_w - 16.0).max(60.0);
                egui::Frame::NONE
                    .fill(theme::CANVAS_BG)
                    .inner_margin(egui::Margin {
                        left: 4,
                        right: 12,
                        top: 4,
                        bottom: 4,
                    })
                    .show(ui, |ui| {
                        ui.set_min_width(canvas_inner_w);
                        ui.set_max_width(canvas_inner_w);
                        ui.set_min_height(canvas_h);
                        egui::ScrollArea::vertical()
                            .id_salt("workflow_detail")
                            .max_height(canvas_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_min_height(canvas_h);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(detail_text.as_str())
                                            .color(theme::TEXT),
                                    )
                                    .wrap(),
                                );
                            });
                    });
                ui.add_space(4.0);
                let open_button = |ui: &mut egui::Ui, state: &AppState| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let url = state.workflow_open_url();
                        if ui
                            .add_enabled(
                                url.is_some(),
                                egui::Button::new("在 GitHub 查看 / Open on GitHub"),
                            )
                            .clicked()
                        {
                            if let Some(url) = url {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                            }
                        }
                    });
                };
                if action_single_row {
                    ui.horizontal(|ui| {
                        let mut related = state.workflow_show_related;
                        if ui
                            .checkbox(
                                &mut related,
                                egui::RichText::new(checkbox_label).color(theme::TEXT),
                            )
                            .changed()
                        {
                            state.workflow_show_related = related;
                            state.workflow_related_changed();
                        }
                        open_button(ui, state);
                    });
                } else {
                    ui.vertical(|ui| {
                        let mut related = state.workflow_show_related;
                        if ui
                            .checkbox(
                                &mut related,
                                egui::RichText::new(checkbox_label).color(theme::TEXT),
                            )
                            .changed()
                        {
                            state.workflow_show_related = related;
                            state.workflow_related_changed();
                        }
                        ui.horizontal(|ui| {
                            open_button(ui, state);
                        });
                    });
                }
            });
        });
    });

    if let Some(iid) = clicked_iid {
        let index = iid.parse::<usize>().ok();
        state.workflow_selected_index = Some(iid);
        // Only a row activation authorizes approvals; passive selection and rendering do not.
        // desktop_gui.py:2009 与 :1738 各自授权一次：审批请求先提交，`workflow_selected`
        // 内部懒加载出的 Job 请求已占用 worker，入队 `spawned_jobs` 交 drain 按序消费，
        // 不得被本次返回通道覆盖（否则该行永远不会发出 workflow_run_jobs）。
        if let Some(approval) = index.and_then(|index| state.authorize_workflow_approvals(index)) {
            *job = Some(approval);
        }
        state.workflow_selected();
        if job.is_none() && !state.spawned_jobs.is_empty() {
            *job = Some(state.spawned_jobs.remove(0));
        }
    }

    // ---- 页脚结果（desktop_gui.py:497-503）----
    ui.add_space(2.0);
    egui::ScrollArea::vertical()
        .id_salt("workflow_footer")
        .min_scrolled_height(footer_h)
        .max_height(footer_h)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(egui::RichText::new(result_text.as_str()).color(theme::TEXT));
        });
}

// ============================================================================
// Tags 页（desktop_gui.py:341-400、2680+）
// ============================================================================

fn draw_tags_page(ui: &mut egui::Ui, state: &mut AppState, job: &mut Option<Job>) {
    // ---- 控制区（desktop_gui.py:341-355）----------------------
    let controls_w = ui.available_width();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(egui::RichText::new("Branch 筛选").color(theme::TEXT));
        let entry_w = ((controls_w - 420.0) / 2.0).clamp(120.0, 260.0);
        if theme::text_field(ui, &mut state.tag_branch_search, !state.busy, entry_w).changed() {
            state.tag_branch_filter_changed();
        }
        ui.add_space(6.0);
        ui.label(egui::RichText::new("搜索 Tag").color(theme::TEXT));
        if theme::text_field(ui, &mut state.tag_search, !state.busy, entry_w).changed() {
            state.tag_filter_changed();
        }
        let refresh_label = if state.tags_need_retry() {
            "尝试刷新 / Retry"
        } else {
            "刷新 / Refresh"
        };
        if ui
            .add_enabled(state.can_refresh_tags(), egui::Button::new(refresh_label))
            .clicked()
        {
            *job = state.refresh_tags();
        }
    });
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        let mut related = state.tag_show_related;
        if ui
            .add_enabled(
                !state.busy,
                egui::Checkbox::new(
                    &mut related,
                    egui::RichText::new("查找其他可达 / Find other reachable").color(theme::TEXT),
                ),
            )
            .changed()
        {
            state.tag_show_related = related;
            state.tag_related_changed();
        }
    });

    // ---- Tag 列表画布（白底 + 列头画布 #f2f5f8；desktop_gui.py:372-385、2456+）----
    ui.add_space(4.0);
    let list_w = ui.available_width();
    let branch_col = (list_w / 4.0).clamp(140.0, 220.0);
    let action_col = 140.0;
    let tags_col = (list_w - branch_col - action_col - 24.0).max(80.0);
    let header_h = 28.0;
    egui::Frame::NONE
        .fill(theme::CANVAS_BG)
        .inner_margin(egui::Margin {
            left: 8,
            right: 8,
            top: 0,
            bottom: 0,
        })
        .show(ui, |ui| {
            ui.set_min_width(list_w - 16.0);
            ui.set_min_height(header_h);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                fixed_column_ui(
                    ui,
                    branch_col,
                    header_h,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.label(
                            egui::RichText::new("远程 Branch / Remote branch").color(theme::TEXT),
                        );
                    },
                );
                fixed_column_ui(
                    ui,
                    tags_col,
                    header_h,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.label(
                            egui::RichText::new("关联 Tags / Reachable tags").color(theme::TEXT),
                        );
                    },
                );
                fixed_column_ui(
                    ui,
                    action_col,
                    header_h,
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.label(egui::RichText::new("操作 / Action").color(theme::TEXT));
                    },
                );
            });
        });

    let mut tag_row_indices: Vec<usize> = state
        .tag_rows
        .keys()
        .filter_map(|key| key.parse::<usize>().ok())
        .collect();
    tag_row_indices.sort_unstable();
    let tag_rows_snapshot: Vec<_> = tag_row_indices
        .into_iter()
        .filter_map(|index| {
            state
                .tag_rows
                .get(&index.to_string())
                .map(|row| (index, row.clone()))
        })
        .collect();
    let reserved_below = 170.0;
    let list_h = (ui.available_height() - reserved_below).clamp(120.0, 420.0);
    scroll_field(ui, "tag_list", list_w, list_h, true, |ui| {
        for (index, row) in &tag_rows_snapshot {
            let branch_name = row
                .branch
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("");
            let row_h = if row.relation.is_empty() { 35.0 } else { 42.0 };
            let row_start = ui.cursor().min;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                // 左：origin/{name}（relation 非空时第二行）。
                fixed_column_ui(
                    ui,
                    branch_col,
                    row_h,
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.add_space(5.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!("origin/{branch_name}"))
                                    .color(theme::TEXT),
                            )
                            .wrap(),
                        );
                        if !row.relation.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(row.relation.as_str()).color(theme::TEXT),
                                )
                                .wrap(),
                            );
                        }
                    },
                );
                // 中：关联 Tags 文本。
                fixed_column_ui(
                    ui,
                    tags_col,
                    row_h,
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.add_space(5.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(row.tags.as_str()).color(theme::TEXT),
                            )
                            .wrap(),
                        );
                    },
                );
                // 右：创建 Tag 链接（_tag_list_click → confirm_create_tag）。
                fixed_column_ui(
                    ui,
                    action_col,
                    row_h,
                    egui::Layout::top_down(egui::Align::LEFT),
                    |ui| {
                        ui.add_space(4.0);
                        if row.tag_action
                            && ui
                                .link(
                                    egui::RichText::new("创建 Tag / Create tag").color(theme::LINK),
                                )
                                .clicked()
                        {
                            *job = state.confirm_create_tag(&row.branch);
                        }
                    },
                );
            });
            let row_end = row_start.y + row_h;
            ui.painter().line_segment(
                [
                    egui::Pos2::new(row_start.x, row_end),
                    egui::Pos2::new(row_start.x + list_w - 4.0, row_end),
                ],
                egui::Stroke::new(1.0, theme::ROW_LINE),
            );
            let _ = index;
        }
    });

    // ---- 结果条（_tag_result，自动换行；freshness/cache/coverage 已包含在 tag_result 内）----
    ui.add_space(4.0);
    if !state.tag_result.is_empty() {
        ui.add(
            egui::Label::new(egui::RichText::new(state.tag_result.as_str()).color(theme::TEXT))
                .wrap(),
        );
    }

    // ---- Workflow 链接面（desktop_gui.py:2916-3050 渲染） ------
    match state.tag_workflow_lookup_state.as_str() {
        "pending" => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(state.tag_workflow_message.as_str());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_enabled(
                        false,
                        egui::Button::new("重新查找 Workflow 运行 / Look up workflow run again"),
                    );
                });
            });
        }
        "found" => {
            if let Some(url) = state.tag_workflow_run_url() {
                if ui
                    .link(
                        egui::RichText::new(state.tag_workflow_link_label.as_str())
                            .color(theme::LINK),
                    )
                    .clicked()
                {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            } else if !state.tag_workflow_link_label.is_empty() {
                ui.label(state.tag_workflow_link_label.as_str());
            }
        }
        "not_found" | "failed" => {
            ui.horizontal(|ui| {
                ui.label(state.tag_workflow_message.as_str());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !state.busy,
                            egui::Button::new(
                                "重新查找 Workflow 运行 / Look up workflow run again",
                            ),
                        )
                        .clicked()
                    {
                        *job = state.retry_tag_workflow_lookup();
                    }
                });
            });
        }
        _ => {}
    }

    // ---- 候选列表（tag 搜索时 3 行 Listbox；desktop_gui.py:386-397，row4）----
    let tag_candidates = state.tag_candidates.clone();
    if !tag_candidates.is_empty() {
        ui.add_space(2.0);
        let list_h = 62.0;
        scroll_field(
            ui,
            "tag_candidates",
            ui.available_width(),
            list_h,
            false,
            |ui| {
                for candidate in &tag_candidates {
                    let _ = theme::list_row(ui, candidate.as_str(), false, true);
                }
            },
        );
    }

    // ---- 创建弹窗（desktop_gui.py:2680-2719 的最小 egui 对应）--
    if let Some(mut dialog) = state.tag_dialog.clone() {
        let title = if dialog.online {
            "创建远端 Tag（GitHub 在线核对）/ Create tag (online)"
        } else {
            "创建远端 Tag / Create remote tag"
        };
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new(title)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(dialog_frame())
            .show(ui.ctx(), |ui| {
                ui.set_min_width(560.0);
                ui.label(format!("仓库 / Repository: {}", dialog.repository));
                ui.label(format!("目标分支 / Branch: origin/{}", dialog.branch));
                ui.label(format!("目标 Commit / Commit: {}", dialog.target_sha));
                ui.separator();
                ui.label("Tag 名 / Tag name");
                theme::text_field(ui, &mut dialog.input, !state.busy, 260.0);
                if !dialog.suggestion_status.is_empty() {
                    ui.horizontal(|ui| {
                        if dialog.pending_suggestion {
                            ui.spinner();
                        }
                        ui.label(dialog.suggestion_status.as_str());
                    });
                }
                ui.separator();
                ui.horizontal(|ui| {
                    let can_confirm = !dialog.input.trim().is_empty()
                        && !dialog.pending_suggestion
                        && !state.busy;
                    if theme::accent_button(ui, "确认创建远端 Tag / Create remote tag", can_confirm)
                    {
                        confirmed = true;
                    }
                    if ui.button("取消 / Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });
        if let Some(current) = state.tag_dialog.as_mut() {
            current.input = dialog.input;
        }
        if cancelled {
            state.tag_dialog_cancel();
        } else if confirmed {
            *job = state.tag_dialog_confirm();
        }
    }

    // ---- 错误对话框（_tag_error_dialog 的最小 egui 对应） ------
    if let Some(error) = state.tag_error_dialog.clone() {
        let mut dismissed = false;
        egui::Window::new(error.title.as_str())
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(dialog_frame())
            .show(ui.ctx(), |ui| {
                ui.label(error.message.as_str());
                if ui.button("确定 / OK").clicked() {
                    dismissed = true;
                }
            });
        if dismissed {
            state.tag_error_dialog = None;
        }
    }
}

// ============================================================================
// Changes 页（desktop_gui.py:586-613、3313-3390）
// ============================================================================

fn draw_changes_page(ui: &mut egui::Ui, state: &mut AppState, job: &mut Option<Job>) {
    let summary = state.summary.clone();
    theme::group_box_styled(
        ui,
        "比较摘要 / Comparison summary",
        theme::CARD_TITLE,
        |ui| {
            ui.add(
                egui::Label::new(
                    egui::RichText::new(summary.as_str())
                        .size(theme::FONT_SIZE_SUBTITLE)
                        .color(theme::SUBTITLE),
                )
                .wrap(),
            );
        },
    );
    ui.add_space(4.0);

    let total_w = ui.available_width();
    // Python Panedwindow 初始左栏约 435px；至少容纳 260+65+55+55 的 Treeview 列宽。
    let left_w = (total_w * 0.43).clamp(436.0, 520.0);
    let right_w = (total_w - left_w - 8.0).max(200.0);
    let body_h = ui.available_height().max(160.0);
    let roots = state.file_tree_roots.clone();
    let base_label = comparison_branch_label(state, "base");
    let source_label = comparison_branch_label(state, "source");

    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        // 左：文件树 Treeview（Python 列宽 260/65/55/55，不足时横向滚动）。
        ui.vertical(|ui| {
            ui.set_width(left_w);
            let table_w = (left_w - 4.0).max(430.0);
            let columns = [
                theme::TableColumn {
                    title: "变更文件 / Changed files",
                    width: table_w - 175.0,
                },
                theme::TableColumn {
                    title: "文件数",
                    width: 65.0,
                },
                theme::TableColumn {
                    title: "+",
                    width: 55.0,
                },
                theme::TableColumn {
                    title: "−",
                    width: 55.0,
                },
            ];
            scroll_field(ui, "file_tree", left_w, body_h, true, |ui| {
                theme::table_header(ui, &columns, table_w);
                for root in &roots {
                    draw_file_tree_node(ui, state, root, &columns, table_w, 0);
                }
            });
        });
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.set_width(right_w);
            ui.label(
                egui::RichText::new(format!("PR · {source_label} → {base_label}"))
                    .size(theme::FONT_SIZE_SUBTITLE)
                    .color(theme::CARD_TITLE),
            );
            if let Some(result) = state.comparison.as_ref().filter(|result| {
                result["complete"] == true && result["files"].as_array().is_some_and(Vec::is_empty)
            }) {
                ui.add_space(18.0);
                ui.strong("当前方向没有文件变化 / No file changes in this direction");
                if let Some(count) = result["behind_by"].as_u64().filter(|count| *count > 0) {
                    ui.label(format!("{base_label} 有 {count} 个独有提交 / {count} commits only in Base"));
                    if ui.add_enabled(state.can_compare(), egui::Button::new(SWAP_LABEL)).clicked() {
                        *job = state.swap_and_compare();
                    }
                }
            } else {
                scroll_field(ui, "patch_view", right_w, (body_h - 26.0).max(96.0), true, |ui| {
                    draw_patch_lines(ui, &state.patch_text);
                });
            }
        });
    });
}

/// 比较分支显示名：优先 `comparison.base/source`，否则回退已选分支（去掉 `origin/`）。
fn comparison_branch_label(state: &AppState, key: &str) -> String {
    if let Some(name) = state
        .comparison
        .as_ref()
        .and_then(|comparison| comparison.get(key))
        .and_then(serde_json::Value::as_str)
        .filter(|name| !name.is_empty())
    {
        return name.to_string();
    }
    let fallback = if key == "base" { &state.base } else { &state.source };
    fallback
        .strip_prefix("origin/")
        .unwrap_or(fallback.as_str())
        .to_string()
}

/// 按行着色绘制 patch（`+` 绿、`-` 红、`@@` 蓝），沿用原单面板规则。
fn draw_patch_lines(ui: &mut egui::Ui, patch_text: &str) {
    for line in patch_text.lines() {
        let (fg, bg) = if line.starts_with('+') && !line.starts_with("+++") {
            (
                Color32::from_rgb(0x11, 0x63, 0x29),
                Some(Color32::from_rgb(0xe6, 0xff, 0xec)),
            )
        } else if line.starts_with('-') && !line.starts_with("---") {
            (
                Color32::from_rgb(0x82, 0x07, 0x1e),
                Some(Color32::from_rgb(0xff, 0xeb, 0xe9)),
            )
        } else if line.starts_with("@@") {
            (
                Color32::from_rgb(0x05, 0x50, 0xae),
                Some(Color32::from_rgb(0xdd, 0xf4, 0xff)),
            )
        } else {
            (theme::TEXT, None)
        };
        let mut rich = egui::RichText::new(line).monospace().color(fg);
        if let Some(bg) = bg {
            rich = rich.background_color(bg);
        }
        ui.add(egui::Label::new(rich).selectable(true));
    }
}

/// 递归渲染 Changes 文件树（desktop_gui.py:3313-3374 的显示层）。
fn draw_file_tree_node(
    ui: &mut egui::Ui,
    state: &mut AppState,
    node_id: &str,
    columns: &[theme::TableColumn; 4],
    width: f32,
    depth: usize,
) {
    let Some(node) = state
        .file_tree_nodes
        .iter()
        .find(|node| node.id == node_id)
        .cloned()
    else {
        return;
    };
    let indent = (depth as f32) * 12.0 + 2.0;
    if node.file_index.is_some() {
        let selected = state.file_tree_selection.as_deref() == Some(node.id.as_str());
        let cells = [
            (node.text.as_str(), columns[0].width),
            (node.count.as_str(), columns[1].width),
            (node.additions.as_str(), columns[2].width),
            (node.deletions.as_str(), columns[3].width),
        ];
        if theme::table_row_aligned(
            ui,
            width,
            indent,
            &cells,
            selected,
            None,
            &[false, true, true, true],
        ) {
            state.open_file_tree_node(&node.id);
        }
        return;
    }
    let marker = if node.open { "▼" } else { "▶" };
    let label = format!("{marker} {}", node.text);
    let cells = [
        (label.as_str(), columns[0].width),
        (node.count.as_str(), columns[1].width),
        (node.additions.as_str(), columns[2].width),
        (node.deletions.as_str(), columns[3].width),
    ];
    if theme::table_row_aligned(
        ui,
        width,
        indent,
        &cells,
        false,
        None,
        &[false, true, true, true],
    ) {
        state.toggle_file_tree_node(&node.id);
    }
    if node.open {
        for child in &node.children {
            draw_file_tree_node(ui, state, child, columns, width, depth + 1);
        }
    }
}

// ============================================================================
// PR 页（desktop_gui.py:615-686、3402-3675）
// ============================================================================

fn draw_pr_page(ui: &mut egui::Ui, state: &mut AppState, job: &mut Option<Job>) {
    // Python 的 PR 页是 #f2f5f8 画布，内部纵向滚动。
    egui::Frame::NONE
        .fill(theme::CANVAS_BG)
        .inner_margin(egui::Margin::same(4))
        .show(ui, |ui| {
            let frame_inner_w = ui.available_width();
            let view_h = ui.available_height().max(120.0);
            ui.set_min_width(frame_inner_w);
            ui.set_min_height(view_h);
            egui::ScrollArea::vertical()
                .id_salt("pr_scroll")
                .max_height(view_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let inner_w = ui.available_width();
                    let label_w = (theme::text_width(ui, "正文 / Description") + 8.0).max(131.0);
                    let field_w = (inner_w - label_w - ui.spacing().item_spacing.x).max(160.0);
                    // 标题 / Title
                    ui.horizontal(|ui| {
                        fixed_column_ui(
                            ui,
                            label_w,
                            24.0,
                            egui::Layout::left_to_right(egui::Align::Min),
                            |ui| {
                                ui.label(egui::RichText::new("标题 / Title").color(theme::TEXT));
                            },
                        );
                        if theme::text_field(ui, &mut state.title, !state.busy, field_w).changed() {
                            state.note_title_edited();
                        }
                    });
                    ui.add_space(4.0);
                    // 正文 / Description
                    ui.horizontal_top(|ui| {
                        fixed_column_ui(
                            ui,
                            label_w,
                            24.0,
                            egui::Layout::left_to_right(egui::Align::Min),
                            |ui| {
                                ui.label(
                                    egui::RichText::new("正文 / Description").color(theme::TEXT),
                                );
                            },
                        );
                        let body_edited = theme::multiline_field(ui, field_w, 120.0, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut state.body)
                                    .frame(egui::Frame::NONE)
                                    .text_color(theme::TEXT)
                                    .desired_width((field_w - 10.0).max(40.0))
                                    .desired_rows(8),
                            )
                            .changed()
                        });
                        if body_edited {
                            state.note_body_edited();
                        }
                    });
                    ui.add_space(8.0);

                    // 审核人卡片（desktop_gui.py:626-644）。
                    theme::group_box(ui, "仓库可分配审核人 / Assignable reviewers", |ui| {
                        let frame_w = ui.available_width();
                        let gap = ui.spacing().item_spacing.x;
                        let add_w = theme::button_width(ui, "添加 → / Add");
                        let remove_w = theme::button_width(ui, "移除 / Remove");
                        // 两列列表 + Add/Remove 按钮 + 3 个间距恰好占满卡片内宽。
                        let col_w = ((frame_w - add_w - remove_w - 3.0 * gap) / 2.0).max(80.0);
                        let search_w =
                            (frame_w - theme::button_width(ui, "搜索 / Search") - gap).max(120.0);
                        let mut search_text = state.reviewer_query.clone();
                        let mut query_edited = false;
                        ui.horizontal(|ui| {
                            if theme::text_field(ui, &mut search_text, !state.busy, search_w)
                                .changed()
                            {
                                query_edited = true;
                            }
                            if query_edited {
                                state.reviewer_query = search_text;
                            }
                            if ui
                                .add_enabled(
                                    state.can_search_reviewers(),
                                    egui::Button::new("搜索 / Search"),
                                )
                                .clicked()
                            {
                                *job = state.search_reviewers();
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal_top(|ui| {
                            // 候选列表（Listbox，5 行）。
                            let candidate_labels = state.reviewer_result_labels();
                            let mut clicked_candidate: Option<usize> = None;
                            scroll_field(ui, "pr_candidates", col_w, 100.0, false, |ui| {
                                for (index, label) in candidate_labels.iter().enumerate() {
                                    let selected = state.reviewer_result_selection == Some(index);
                                    if theme::list_row(
                                        ui,
                                        label,
                                        selected,
                                        state.reviewer_result_selection.is_some()
                                            || !candidate_labels.is_empty(),
                                    ) {
                                        clicked_candidate = Some(index);
                                    }
                                }
                            });
                            if let Some(index) = clicked_candidate {
                                state.select_reviewer_candidate(Some(index));
                            }
                            if ui
                                .add_enabled(
                                    state.can_add_reviewer(),
                                    egui::Button::new("添加 → / Add"),
                                )
                                .clicked()
                            {
                                state.add_reviewer();
                            }
                            let selected_labels = state.reviewer_selected_labels();
                            let mut clicked_selected: Option<usize> = None;
                            scroll_field(ui, "pr_selected_reviewers", col_w, 100.0, false, |ui| {
                                for (index, label) in selected_labels.iter().enumerate() {
                                    let selected = state.reviewer_selected == Some(index);
                                    if theme::list_row(ui, label, selected, true) {
                                        clicked_selected = Some(index);
                                    }
                                }
                            });
                            if let Some(index) = clicked_selected {
                                state.select_reviewer_selected(Some(index));
                            }
                            if ui
                                .add_enabled(
                                    state.can_remove_reviewer(),
                                    egui::Button::new("移除 / Remove"),
                                )
                                .clicked()
                            {
                                state.remove_reviewer();
                            }
                        });
                    });
                    ui.add_space(6.0);

                    // 操作行（desktop_gui.py:646-659）：右对齐。
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if theme::accent_button(
                                ui,
                                "核对并创建 / Review & Create",
                                state.can_start_create(),
                            ) {
                                *job = state.confirm_create();
                            }
                            if ui
                                .add_enabled(
                                    state.can_inspect(),
                                    egui::Button::new("检查已有 PR / Inspect"),
                                )
                                .clicked()
                            {
                                *job = state.inspect();
                            }
                            if ui
                                .add_enabled(
                                    state.can_save_settings(),
                                    egui::Button::new("保存设置 / Save"),
                                )
                                .clicked()
                            {
                                *job = state.save_settings();
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(state.create_disabled_reason()).color(theme::TEXT),
                        )
                        .wrap(),
                    );

                    // inspect / 结果（desktop_gui.py:3501-3514）。
                    ui.add_space(4.0);
                    if !state.pr_result_text.is_empty() {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(state.pr_result_text.as_str())
                                    .color(theme::TEXT),
                            )
                            .wrap(),
                        );
                    }
                    if !state.result_url.is_empty() {
                        let url = state.result_url.clone();
                        if ui
                            .link(egui::RichText::new(url.as_str()).color(theme::LINK))
                            .clicked()
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        }
                    }
                });
        });

    // 确认模态：`pending_pr_confirmation` 为 Some 时等待用户选择。
    if let Some(confirmation) = state.pending_pr_confirmation.clone() {
        let mut decided: Option<bool> = None;
        egui::Modal::new(egui::Id::unique("pr_create_confirmation"))
            .frame(dialog_frame())
            .show(ui.ctx(), |ui| {
                ui.set_width(620.0);
                ui.strong("核对并确认 PR / Review and confirm PR");
                // Keep both actions reachable even when the PR body spans many screens.
                egui::ScrollArea::vertical()
                    .max_height(480.0)
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(confirmation.summary.as_str()).color(theme::TEXT),
                            )
                            .wrap(),
                        );
                    });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if theme::accent_button(ui, "确认并创建 / Confirm and create", true) {
                        decided = Some(true);
                    }
                    if ui.button("返回编辑 / Back").clicked() {
                        decided = Some(false);
                    }
                });
            });
        match decided {
            Some(true) => {
                *job = state.confirm_pr_creation();
            }
            Some(false) => {
                state.cancel_pr_confirmation();
            }
            None => {}
        }
    }

    // 创建失败错误对话框。
    if let Some(error) = state.pr_create_error.clone() {
        let mut dismissed = false;
        egui::Window::new(error.title.as_str())
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(dialog_frame())
            .show(ui.ctx(), |ui| {
                ui.label(error.message.as_str());
                if ui.button("确定 / OK").clicked() {
                    dismissed = true;
                }
            });
        if dismissed {
            state.dismiss_pr_create_error();
        }
    }
}

// ============================================================================
// Commits 页（desktop_gui.py:518-540、3187-3231）
// ============================================================================

fn draw_commits_page(ui: &mut egui::Ui, state: &mut AppState, job: &mut Option<Job>) {
    let commit_summary = state.commit_summary.clone();
    ui.label(egui::RichText::new(commit_summary.as_str()).color(theme::TEXT));
    ui.add_space(4.0);
    // desktop_gui.py:3191-3201：三个分组行始终渲染（含 0 条），子提交挂在其下。
    let groups = state.commit_groups.clone();
    let selection = state.commit_selection.clone();
    let commit_view = state.commit_view.clone();
    let total_w = ui.available_width();
    let total_h = ui.available_height();
    let list_h = ((total_h - 90.0) * 0.55).clamp(120.0, 320.0);

    // 上：提交列表（ttk.Treeview，列宽按 Python 设定：90/190/150/420）。
    let table_w = (total_w - 4.0).max(590.0);
    let columns = [
        theme::TableColumn {
            title: "Commit",
            width: 90.0,
        },
        theme::TableColumn {
            title: "作者时间 / Author time",
            width: 190.0,
        },
        theme::TableColumn {
            title: "作者 / Author",
            width: 150.0,
        },
        theme::TableColumn {
            title: "提交标题 / Subject",
            width: (table_w - 430.0).max(420.0),
        },
    ];
    let mut chosen: Option<String> = None;
    scroll_field(ui, "commit_groups", total_w, list_h, true, |ui| {
        theme::table_header(ui, &columns, table_w);
        for group in &groups {
            let group_cells = [(group.text.as_str(), table_w)];
            let _ = theme::table_row(ui, table_w, 0.0, &group_cells, false, None);
            for row in &group.rows {
                let selected = selection.as_deref() == Some(row.id.as_str());
                let cells = [
                    (row.short_sha.as_str(), columns[0].width),
                    (row.authored_at.as_str(), columns[1].width),
                    (row.author.as_str(), columns[2].width),
                    (row.subject.as_str(), columns[3].width),
                ];
                if theme::table_row(ui, table_w, 14.0, &cells, selected, None) {
                    chosen = Some(row.id.clone());
                }
            }
        }
    });
    if let Some(id) = chosen {
        *job = state.select_commit(&id);
    }

    ui.add_space(4.0);
    // 下：提交详情（ttk.LabelFrame + Text 等宽只读）。
    theme::group_box(ui, "提交详情 / Commit details", |ui| {
        let detail_w = ui.available_width().max(200.0);
        let detail_h = ui.available_height().max(100.0);
        scroll_field(ui, "commit_detail", detail_w, detail_h, true, |ui| {
            ui.label(
                egui::RichText::new(commit_view.as_str())
                    .monospace()
                    .color(theme::TEXT),
            );
        });
    });
}

/// 连接诊断文案（desktop_gui.py:841-860 `_show_connection_help`）。
const CONNECTION_HELP_TEXT: &str = "1. 在该仓库所在的 Windows 或 WSL 终端运行 git remote get-url origin，核对地址。\n   Run git remote get-url origin in the repository’s Windows or WSL terminal.\n   显式 ssh.github.com:443 或 SSH 主机别名不受支持；请用标准 GitHub.com origin。\n   For SSH on port 443, keep a standard GitHub.com origin and configure the SSH client.\n\n2. Token 连接失败：检查有效期、目标仓库授权和组织审批/SSO。\n   PAT rejected: check expiry, repository access and organization approval/SSO.\n\n3. 已连接但 Fetch 失败：未手输或保存 PAT 时，SSH origin 使用 Git 的 SSH 配置。\n   用 git ls-remote origin HEAD 检查读取权限；SSH 可另用 ssh -T git@github.com。\n   A manual or app-saved PAT uses HTTPS for standard GitHub SSH origins; check HTTPS access on port 443.\n   手输或应用保存的 PAT 会对标准 GitHub SSH origin 改走 HTTPS，检查 443 端口是否可达。\n\n详细排查见 docs/操作说明.md / See docs/操作说明.md for details.";
