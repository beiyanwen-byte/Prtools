//! Tk/ttk `clam` 经典外观复刻（对齐 Python `desktop_gui.py:230-245`）。
//!
//! Python 版显式启用 `clam` 主题（背景 `#dcdad5`、白色字段、深灰选中），
//! 并自定义了标题/副标题/卡片标题/Treeview 行高/强调按钮样式。Rust 版
//! 在这里集中复刻同一套配色与控件外观，页面代码只调用这些辅助函数。

use super::fonts::BOLD_FAMILY_NAME;
use eframe::egui::{
    self, Color32, CornerRadius, FontFamily, FontId, Margin, Pos2, Rect, Sense, Stroke, StrokeKind,
    TextStyle, Vec2,
};

/// 窗口底色（clam 主题背景 `#dcdad5`）。
pub const BG: Color32 = Color32::from_rgb(0xdc, 0xda, 0xd5);
/// 输入框/表格/列表底色。
pub const FIELD_BG: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
/// 字段边框（clam darkcolor）。
pub const FIELD_BORDER: Color32 = Color32::from_rgb(0x9e, 0x9a, 0x91);
/// 分组框边框。
pub const GROUP_BORDER: Color32 = Color32::from_rgb(0x9e, 0x9a, 0x91);
/// 正文文字。
pub const TEXT: Color32 = Color32::from_rgb(0x00, 0x00, 0x00);
/// 禁用文字。
pub const DISABLED_TEXT: Color32 = Color32::from_rgb(0x8a, 0x86, 0x7d);
/// 选中行底色（clam selectbackground `#4c4c4c`）。
pub const SELECT_BG: Color32 = Color32::from_rgb(0x4a, 0x69, 0x84);
/// 选中行文字。
pub const SELECT_TEXT: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);
/// Listbox 选中行底色（Tk Listbox 默认 `#c3c3c3`）。
pub const LIST_SELECT_BG: Color32 = Color32::from_rgb(0xc3, 0xc3, 0xc3);
/// Listbox 选中行文字（Tk Listbox 默认黑色）。
pub const LIST_SELECT_TEXT: Color32 = TEXT;
/// 当前页签底色（与面板连通）。
pub const TAB_ACTIVE: Color32 = BG;
/// 非当前页签底色。
pub const TAB_INACTIVE: Color32 = Color32::from_rgb(0xba, 0xb5, 0xab);
/// 运行详情 / PR 滚动画布 / 标签表头底色（Python `#f2f5f8`）。
pub const CANVAS_BG: Color32 = Color32::from_rgb(0xf2, 0xf5, 0xf8);
/// 普通按钮边框。
pub const BUTTON_BORDER: Color32 = Color32::from_rgb(0x9e, 0x9a, 0x91);
/// 普通按钮底色。
pub const BUTTON_BG: Color32 = BG;
/// 表格表头底色。
pub const HEADING_BG: Color32 = BG;
/// 强调按钮底色（`#0969da`）。
pub const ACCENT: Color32 = Color32::from_rgb(0x09, 0x69, 0xda);
/// 链接蓝（`#0969da`）。
pub const LINK: Color32 = Color32::from_rgb(0x09, 0x69, 0xda);
/// 标题深蓝（`#172b4d`）。
pub const TITLE: Color32 = Color32::from_rgb(0x17, 0x2b, 0x4d);
/// 副标题/说明灰蓝（`#57606a`）。
pub const SUBTITLE: Color32 = Color32::from_rgb(0x57, 0x60, 0x6a);
/// 卡片标题（`#344054`）。
pub const CARD_TITLE: Color32 = Color32::from_rgb(0x34, 0x40, 0x54);
/// 表格行分隔线（`#e5e9ef`）。
pub const ROW_LINE: Color32 = Color32::from_rgb(0xe5, 0xe9, 0xef);
/// 状态栏底色（`DeskStatus.TLabel` 背景 `#f1f5f9`）。
pub const STATUS_BG: Color32 = Color32::from_rgb(0xf1, 0xf5, 0xf9);
/// 状态栏文字（`DeskStatus.TLabel` 前景 `#334155`）。
pub const STATUS_FG: Color32 = Color32::from_rgb(0x33, 0x41, 0x55);
/// 强调按钮悬停/激活底色（`Accent.TButton` active `#0550ae`）。
pub const ACCENT_ACTIVE: Color32 = Color32::from_rgb(0x05, 0x50, 0xae);
/// 强调按钮禁用底色（`Accent.TButton` disabled `#d0d7de`）。
pub const ACCENT_DISABLED_BG: Color32 = Color32::from_rgb(0xd0, 0xd7, 0xde);
/// 强调按钮禁用文字（`Accent.TButton` disabled `#6e7781`）。
pub const ACCENT_DISABLED_FG: Color32 = Color32::from_rgb(0x6e, 0x77, 0x81);

/// 正文字号：TkDefaultFont 10pt（约 13.3px）。
pub const FONT_SIZE_BODY: f32 = 13.3;
/// Treeview 行/表头字号：`Desk.Treeview` 9pt（约 12px）。
pub const FONT_SIZE_TREE: f32 = 12.0;
/// 副标题/卡片标题字号：Segoe UI 10pt（约 13.3px）。
pub const FONT_SIZE_SUBTITLE: f32 = 13.3;
/// 主标题字号：Segoe UI 18pt bold（约 24px）。
pub const FONT_SIZE_TITLE: f32 = 24.0;
/// 等宽字号：Consolas 10pt（约 13.3px）。
pub const FONT_SIZE_MONO: f32 = 13.3;
/// 树表行高（`Desk.Treeview` rowheight=26）。
pub const TABLE_ROW_HEIGHT: f32 = 26.0;
/// 表头高度（与行高一致，容纳 9pt bold 标题）。
pub const TABLE_HEADER_HEIGHT: f32 = 26.0;
/// Listbox 行高。
pub const LIST_ROW_HEIGHT: f32 = 20.0;
/// Notebook 页签高度。
pub const TAB_HEIGHT: f32 = 25.0;
/// 强调按钮内边距（`Accent.TButton` padding=(12,6)）。
pub const ACCENT_PADDING: Vec2 = Vec2::new(12.0, 6.0);

/// 安装全局 Tk 风格（替代默认 egui 深/浅主题）。
pub fn apply_tk_style(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Light);
    let mut v = egui::Visuals::light();
    v.panel_fill = BG;
    v.window_fill = BG;
    v.extreme_bg_color = FIELD_BG;
    v.faint_bg_color = Color32::from_rgb(0xf2, 0xf1, 0xee);
    v.window_stroke = Stroke::new(1.0, FIELD_BORDER);
    v.window_corner_radius = CornerRadius::same(0);
    v.menu_corner_radius = CornerRadius::same(0);
    v.selection.bg_fill = SELECT_BG;
    v.selection.stroke = Stroke::new(1.0, SELECT_TEXT);
    v.hyperlink_color = LINK;
    v.override_text_color = Some(TEXT);

    let widget = |bg: Color32, stroke: Color32, fg: Color32| egui::style::WidgetVisuals {
        bg_fill: bg,
        weak_bg_fill: bg,
        bg_stroke: Stroke::new(1.0, stroke),
        fg_stroke: Stroke::new(1.0, fg),
        corner_radius: CornerRadius::same(1),
        expansion: 0.0,
    };
    v.widgets.noninteractive = egui::style::WidgetVisuals {
        bg_fill: BG,
        weak_bg_fill: BG,
        bg_stroke: Stroke::new(1.0, GROUP_BORDER),
        fg_stroke: Stroke::new(1.0, TEXT),
        corner_radius: CornerRadius::same(0),
        expansion: 0.0,
    };
    v.widgets.inactive = widget(BUTTON_BG, BUTTON_BORDER, TEXT);
    v.widgets.hovered = widget(
        Color32::from_rgb(0xee, 0xeb, 0xe7),
        Color32::from_rgb(0x6f, 0x6b, 0x63),
        TEXT,
    );
    v.widgets.active = widget(
        Color32::from_rgb(0xba, 0xb5, 0xab),
        Color32::from_rgb(0x6f, 0x6b, 0x63),
        TEXT,
    );
    v.widgets.open = widget(FIELD_BG, BUTTON_BORDER, TEXT);
    ctx.set_visuals(v);
    ctx.global_style_mut(|style| {
        style.spacing.item_spacing = Vec2::new(6.0, 4.0);
        style.spacing.button_padding = Vec2::new(8.0, 3.0);
        style.spacing.interact_size = Vec2::new(40.0, 23.0);
        style.spacing.combo_width = 150.0;
        style.spacing.window_margin = Margin::same(8);
        // Python 版使用 Segoe UI 9pt/10pt/18pt（约 12/13.3/24px）与 Consolas 10pt。
        style.text_styles.insert(
            TextStyle::Body,
            FontId::new(FONT_SIZE_BODY, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Button,
            FontId::new(FONT_SIZE_BODY, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Small,
            FontId::new(FONT_SIZE_BODY, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Heading,
            FontId::new(FONT_SIZE_TITLE, FontFamily::Proportional),
        );
        style.text_styles.insert(
            TextStyle::Monospace,
            FontId::new(FONT_SIZE_MONO, FontFamily::Monospace),
        );
    });
}

/// ttk.LabelFrame：标题压在分组框顶边缺口上的分组容器。
pub fn group_box<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    group_box_with_size(ui, title, TEXT, FONT_SIZE_BODY, false, add)
}

/// 带标题颜色的 ttk.LabelFrame（`DeskCard.TLabelframe` 用 10pt bold `#344054`）。
pub fn group_box_styled<R>(
    ui: &mut egui::Ui,
    title: &str,
    title_color: Color32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    group_box_with_size(ui, title, title_color, FONT_SIZE_SUBTITLE, true, add)
}

fn group_box_with_size<R>(
    ui: &mut egui::Ui,
    title: &str,
    title_color: Color32,
    title_size: f32,
    bold: bool,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let title_font = if bold {
        FontId::new(title_size, FontFamily::Name(BOLD_FAMILY_NAME.into()))
    } else {
        FontId::new(title_size, FontFamily::Proportional)
    };
    let title_galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), title_font, TEXT);
    let title_width = title_galley.size().x;
    let title_height = title_galley.size().y;

    ui.add_space(4.0);
    let outer = egui::Frame::NONE
        .fill(BG)
        .inner_margin(Margin {
            left: 9,
            right: 9,
            top: (title_height * 0.5 + 4.0).ceil() as i8,
            bottom: 9,
        })
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            add(ui)
        });
    let rect = outer.response.rect;
    let painter = ui.painter();
    let border = Stroke::new(1.0, GROUP_BORDER);
    let left = rect.left();
    let right = rect.right();
    let top = rect.top();
    let bottom = rect.bottom();
    let title_left = left + 8.0;
    let title_right = title_left + title_width + 2.0;
    // 擦除标题位置上的上边框。
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(title_left - 1.0, top - 1.0),
            Pos2::new(title_right + 1.0, top + 1.0),
        ),
        0.0,
        BG,
    );
    painter.line_segment(
        [Pos2::new(left, top), Pos2::new(title_left - 1.0, top)],
        border,
    );
    painter.line_segment(
        [Pos2::new(title_right + 1.0, top), Pos2::new(right, top)],
        border,
    );
    painter.line_segment([Pos2::new(left, top), Pos2::new(left, bottom)], border);
    painter.line_segment([Pos2::new(right, top), Pos2::new(right, bottom)], border);
    painter.line_segment([Pos2::new(left, bottom), Pos2::new(right, bottom)], border);
    painter.galley(
        Pos2::new(title_left, top - title_height * 0.5 - 0.5),
        title_galley,
        title_color,
    );
    outer.inner
}

/// 白底细框容器（Entry / Treeview / Text 的公共外观）。
pub fn field_area<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::NONE
        .fill(FIELD_BG)
        .stroke(Stroke::new(1.0, FIELD_BORDER))
        .corner_radius(CornerRadius::same(0))
        .inner_margin(Margin::same(1))
        .show(ui, add)
        .inner
}

/// 只读/静态字段（白底细框，对齐 Tk Entry readonly 外观）。
pub fn value_field(ui: &mut egui::Ui, text: &str, width: f32) {
    egui::Frame::NONE
        .fill(FIELD_BG)
        .stroke(Stroke::new(1.0, FIELD_BORDER))
        .corner_radius(CornerRadius::same(0))
        .inner_margin(Margin {
            left: 5,
            right: 5,
            top: 3,
            bottom: 3,
        })
        .show(ui, |ui| {
            // `width` 为控件外框宽度（含内边距与 1px 边框）。
            let inner_w = (width - 12.0).max(0.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.add(
                egui::Label::new(egui::RichText::new(text).color(TEXT))
                    .truncate()
                    .selectable(false),
            );
        });
}

/// 白底细框可编辑输入框（Tk Entry 外观）。
pub fn text_field(
    ui: &mut egui::Ui,
    text: &mut String,
    enabled: bool,
    width: f32,
) -> egui::Response {
    egui::Frame::NONE
        .fill(FIELD_BG)
        .stroke(Stroke::new(1.0, FIELD_BORDER))
        .corner_radius(CornerRadius::same(0))
        .inner_margin(Margin {
            left: 4,
            right: 4,
            top: 2,
            bottom: 2,
        })
        .show(ui, |ui| {
            // `width` 为控件外框宽度（含内边距与 1px 边框）。
            let inner_w = (width - 10.0).max(0.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.add_enabled(
                enabled,
                egui::TextEdit::singleline(text)
                    .frame(egui::Frame::NONE)
                    .text_color(if enabled { TEXT } else { DISABLED_TEXT })
                    .desired_width((inner_w - 8.0).max(20.0)),
            )
        })
        .inner
}

/// 口令输入框（`TextEdit::password(true)`，Tk Entry `show="•"`）。
pub fn secret_field(
    ui: &mut egui::Ui,
    text: &mut String,
    enabled: bool,
    width: f32,
) -> egui::Response {
    egui::Frame::NONE
        .fill(FIELD_BG)
        .stroke(Stroke::new(1.0, FIELD_BORDER))
        .corner_radius(CornerRadius::same(0))
        .inner_margin(Margin {
            left: 4,
            right: 4,
            top: 2,
            bottom: 2,
        })
        .show(ui, |ui| {
            let inner_w = (width - 10.0).max(0.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.add_enabled(
                enabled,
                egui::TextEdit::singleline(text)
                    .frame(egui::Frame::NONE)
                    .password(true)
                    .text_color(if enabled { TEXT } else { DISABLED_TEXT })
                    .desired_width((inner_w - 8.0).max(20.0)),
            )
        })
        .inner
}

/// 白底细框多行文本区（Tk Text，可编辑或只读）。
pub fn multiline_field<R>(
    ui: &mut egui::Ui,
    width: f32,
    height: f32,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::NONE
        .fill(FIELD_BG)
        .stroke(Stroke::new(1.0, FIELD_BORDER))
        .corner_radius(CornerRadius::same(0))
        .inner_margin(Margin::same(3))
        .show(ui, |ui| {
            let inner_w = (width - 8.0).max(0.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.set_min_height((height - 8.0).max(0.0));
            add(ui)
        })
        .inner
}

/// Tk Combobox 外观（白底 + 右侧箭头；禁用时灰字）。
pub fn combo_box(
    ui: &mut egui::Ui,
    id: &str,
    enabled: bool,
    selected: &str,
    width: f32,
    options: &[String],
) -> Option<usize> {
    let mut chosen = None;
    ui.scope(|ui| {
        let style = ui.style_mut();
        style.visuals.widgets.inactive.weak_bg_fill = FIELD_BG;
        style.visuals.widgets.inactive.bg_fill = FIELD_BG;
        style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, FIELD_BORDER);
        style.visuals.widgets.inactive.corner_radius = CornerRadius::same(0);
        style.visuals.widgets.inactive.fg_stroke =
            Stroke::new(1.0, if enabled { TEXT } else { DISABLED_TEXT });
        style.visuals.widgets.hovered.weak_bg_fill = FIELD_BG;
        style.visuals.widgets.hovered.bg_fill = FIELD_BG;
        style.visuals.widgets.hovered.corner_radius = CornerRadius::same(0);
        style.spacing.button_padding = Vec2::new(6.0, 3.0);
        ui.add_enabled_ui(enabled, |ui| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(egui::RichText::new(selected).color(if enabled {
                    TEXT
                } else {
                    DISABLED_TEXT
                }))
                .width(width)
                .show_ui(ui, |ui| {
                    for (index, option) in options.iter().enumerate() {
                        if ui
                            .selectable_label(option == selected, option.as_str())
                            .clicked()
                        {
                            chosen = Some(index);
                        }
                    }
                });
        });
    });
    chosen
}

/// 白底细框 + 右侧下拉箭头的可编辑筛选框（Tk Combobox 外观）。
///
/// 返回 `(输入框响应, 外框矩形, 箭头是否被点击)`；外框矩形用于把建议列表
/// 贴在输入框正下方（Tk `place(in_=box, rely=1, relwidth=1)`，
/// desktop_gui.py:3815）。箭头点击对应 Tk Combobox 下拉按钮，打开完整候选列表。
pub fn edit_combo(
    ui: &mut egui::Ui,
    text: &mut String,
    enabled: bool,
    width: f32,
) -> (egui::Response, Rect, bool) {
    let mut arrow_clicked = false;
    let frame = egui::Frame::NONE
        .fill(FIELD_BG)
        .stroke(Stroke::new(1.0, FIELD_BORDER))
        .corner_radius(CornerRadius::same(0))
        .inner_margin(Margin {
            left: 4,
            right: 4,
            top: 2,
            bottom: 2,
        })
        .show(ui, |ui| {
            let inner_w = (width - 10.0).max(0.0);
            ui.set_min_width(inner_w);
            ui.set_max_width(inner_w);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                let response = ui.add_enabled(
                    enabled,
                    egui::TextEdit::singleline(text)
                        .frame(egui::Frame::NONE)
                        .text_color(if enabled { TEXT } else { DISABLED_TEXT })
                        .desired_width((inner_w - 28.0).max(20.0)),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let (arrow_rect, arrow_response) =
                        ui.allocate_exact_size(egui::vec2(18.0, 16.0), Sense::click());
                    let color = if enabled {
                        Color32::from_rgb(0x60, 0x60, 0x60)
                    } else {
                        DISABLED_TEXT
                    };
                    let font = TextStyle::Body.resolve(ui.style());
                    ui.painter().text(
                        arrow_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "▾",
                        font,
                        color,
                    );
                    if enabled && arrow_response.clicked() {
                        arrow_clicked = true;
                    }
                });
                response
            })
            .inner
        });
    (frame.inner, frame.response.rect, arrow_clicked)
}

/// 分支筛选建议列表（Tk Listbox 浮层：贴输入框下方、同宽、最多 7 行、浅灰选中）。
///
/// `values` 为当前建议；`selected` 为高亮索引。返回被点击的条目索引
/// （Tk `_click_branch_suggestion` 的 `nearest(event.y)`，desktop_gui.py:3834-3841）。
pub fn branch_suggestion_list(
    ui: &mut egui::Ui,
    anchor: Rect,
    values: &[String],
    selected: Option<usize>,
) -> Option<usize> {
    let rows = values.len().min(7);
    if rows == 0 {
        return None;
    }
    let row_h = LIST_ROW_HEIGHT;
    // 外框 = 内边距 1 + 滚动内容 + 内边距 1；与输入框外框（含 1px 边框）同宽同左。
    let height = row_h * rows as f32 + 2.0;
    let mut clicked = None;
    egui::Area::new(egui::Id::unique("branch-suggestion-list"))
        .order(egui::Order::Foreground)
        .fixed_pos(Pos2::new(anchor.left(), anchor.bottom()))
        .constrain(false)
        .show(ui.ctx(), |ui| {
            egui::Frame::NONE
                .fill(FIELD_BG)
                .stroke(Stroke::new(1.0, FIELD_BORDER))
                .corner_radius(CornerRadius::same(0))
                .inner_margin(Margin::same(1))
                .show(ui, |ui| {
                    // 滚动区自身不含额外边距；固定宽度与输入框外框一致（Tk relwidth=1）。
                    ui.set_width(anchor.width() - 2.0);
                    ui.set_max_width(anchor.width() - 2.0);
                    egui::ScrollArea::vertical()
                        .id_salt("branch-suggestion-scroll")
                        .max_height(height)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.set_width(anchor.width() - 2.0);
                            ui.spacing_mut().item_spacing.y = 0.0;
                            // 列出全部候选，可见高度由 ScrollArea 限制为最多 7 行（Tk
                            // `Listbox(height=7)` + `see(index)`：选中项会滚动到可见区域）。
                            for (index, value) in values.iter().enumerate() {
                                let row_rect = Rect::from_min_size(
                                    ui.cursor().min,
                                    Vec2::new(anchor.width() - 2.0, row_h),
                                );
                                if list_row(ui, value.as_str(), selected == Some(index), true) {
                                    clicked = Some(index);
                                }
                                if selected == Some(index) {
                                    ui.scroll_to_rect(row_rect, None);
                                }
                            }
                        });
                });
        });
    clicked
}

/// `Accent.TButton`：蓝底白字（禁用时灰底灰字，悬停 `#0550ae`），
/// 字体 9pt bold 语义 + padding (12,6)，用于“核对并创建 / Review & Create”。
pub fn accent_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    let fg = if enabled {
        Color32::from_rgb(0xff, 0xff, 0xff)
    } else {
        ACCENT_DISABLED_FG
    };
    let font = FontId::new(FONT_SIZE_TREE, FontFamily::Name(BOLD_FAMILY_NAME.into()));
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, fg);
    let size = Vec2::new(
        galley.size().x + 2.0 * ACCENT_PADDING.x,
        (galley.size().y + 2.0 * ACCENT_PADDING.y).max(ui.spacing().interact_size.y),
    );
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(size, sense);
    let paint_fill = if !enabled {
        ACCENT_DISABLED_BG
    } else if response.hovered() || response.is_pointer_button_down_on() {
        ACCENT_ACTIVE
    } else {
        ACCENT
    };
    ui.painter().rect_filled(rect, 0.0, paint_fill);
    let text_pos = Pos2::new(
        rect.center().x - galley.size().x * 0.5,
        rect.center().y - galley.size().y * 0.5,
    );
    ui.painter().galley(text_pos, galley, fg);
    enabled && response.clicked()
}

/// Treeview 行（白色背景上的可选行；选中时深灰底白字）。
pub fn tree_row(ui: &mut egui::Ui, indent: f32, text: &str, selected: bool) -> bool {
    let height = TABLE_ROW_HEIGHT;
    let width = ui.available_width().max(60.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0.0, SELECT_BG);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, 0.0, Color32::from_rgb(0xe8, 0xf0, 0xfa));
    }
    let color = if selected { SELECT_TEXT } else { TEXT };
    let clip = ui.painter().with_clip_rect(rect);
    let galley = clip.layout_no_wrap(
        text.to_owned(),
        FontId::new(FONT_SIZE_TREE, FontFamily::Proportional),
        color,
    );
    clip.galley(
        Pos2::new(
            rect.left() + indent,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        color,
    );
    response.clicked()
}

/// Treeview 表头列。
#[derive(Clone)]
pub struct TableColumn {
    pub title: &'static str,
    pub width: f32,
}

/// 绘制 Treeview 表头（浅灰底 + 细边框 + 列分隔线）。
pub fn table_header(ui: &mut egui::Ui, columns: &[TableColumn], width: f32) {
    let height = TABLE_HEADER_HEIGHT;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(rect));
    painter.rect_filled(rect, 0.0, HEADING_BG);
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, Color32::from_rgb(0xbd, 0xb9, 0xb1)),
        StrokeKind::Inside,
    );
    let mut x = rect.left();
    for (index, column) in columns.iter().enumerate() {
        let right = (x + column.width).min(rect.right());
        if index > 0 && right > x {
            painter.line_segment(
                [Pos2::new(x, rect.top()), Pos2::new(x, rect.bottom())],
                Stroke::new(1.0, Color32::from_rgb(0xbd, 0xb9, 0xb1)),
            );
        }
        if right > x {
            let cell =
                Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(right, rect.bottom()));
            let clip = painter.with_clip_rect(cell.shrink2(Vec2::new(2.0, 1.0)));
            let galley = clip.layout_no_wrap(
                column.title.to_owned(),
                FontId::new(FONT_SIZE_TREE, FontFamily::Name(BOLD_FAMILY_NAME.into())),
                TEXT,
            );
            clip.galley(
                Pos2::new(cell.left() + 4.0, cell.center().y - galley.size().y * 0.5),
                galley,
                TEXT,
            );
        }
        x += column.width;
    }
}

/// 绘制一行 Treeview 单元格（支持缩进、选中高亮、自定义文字色）。
pub fn table_row(
    ui: &mut egui::Ui,
    width: f32,
    indent: f32,
    cells: &[(&str, f32)],
    selected: bool,
    text_color: Option<Color32>,
) -> bool {
    table_row_aligned(ui, width, indent, cells, selected, text_color, &[])
}

/// 同 [`table_row`]，可对指定列右对齐（Tk Treeview `anchor="e"`）。
pub fn table_row_aligned(
    ui: &mut egui::Ui,
    width: f32,
    indent: f32,
    cells: &[(&str, f32)],
    selected: bool,
    text_color: Option<Color32>,
    right_align: &[bool],
) -> bool {
    let height = TABLE_ROW_HEIGHT;
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0.0, SELECT_BG);
    } else if response.hovered() {
        ui.painter()
            .rect_filled(rect, 0.0, Color32::from_rgb(0xe8, 0xf0, 0xfa));
    }
    let color = if selected {
        SELECT_TEXT
    } else {
        text_color.unwrap_or(TEXT)
    };
    // Treeview 的缩进只属于首列；其余列始终与表头对齐。
    let mut x = rect.left();
    for (index, (text, cell_width)) in cells.iter().enumerate() {
        let right = (x + cell_width).min(rect.right());
        if right > x {
            let cell =
                Rect::from_min_max(Pos2::new(x, rect.top()), Pos2::new(right, rect.bottom()));
            let clip = ui
                .painter()
                .with_clip_rect(cell.shrink2(Vec2::new(1.0, 0.0)));
            let galley = clip.layout_no_wrap(
                (*text).to_owned(),
                FontId::new(FONT_SIZE_TREE, FontFamily::Proportional),
                color,
            );
            let text_x = if right_align.get(index).copied().unwrap_or(false) {
                right - 4.0 - galley.size().x
            } else {
                x + if index == 0 { indent + 2.0 } else { 4.0 }
            };
            clip.galley(
                Pos2::new(text_x, rect.center().y - galley.size().y * 0.5),
                galley,
                color,
            );
        }
        x += cell_width;
    }
    response.clicked()
}

/// Listbox 行（评审人候选/已选列表）：白底，选中深灰。
pub fn list_row(ui: &mut egui::Ui, text: &str, selected: bool, enabled: bool) -> bool {
    let height = LIST_ROW_HEIGHT;
    let width = ui.available_width().max(40.0);
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    if selected {
        ui.painter().rect_filled(rect, 0.0, LIST_SELECT_BG);
    }
    let color = if selected {
        LIST_SELECT_TEXT
    } else if enabled {
        TEXT
    } else {
        DISABLED_TEXT
    };
    let clip = ui
        .painter()
        .with_clip_rect(rect.shrink2(Vec2::new(2.0, 0.0)));
    let galley = clip.layout_no_wrap(
        text.to_owned(),
        FontId::new(FONT_SIZE_BODY, FontFamily::Proportional),
        color,
    );
    clip.galley(
        Pos2::new(rect.left() + 4.0, rect.center().y - galley.size().y * 0.5),
        galley,
        color,
    );
    response.clicked()
}

/// 小号灰色说明文字。
pub fn hint(text: &str) -> egui::RichText {
    egui::RichText::new(text).color(SUBTITLE)
}

/// 以正文按钮字体测量单行文本宽度（用于在绘制前计算列宽/剩余宽度）。
pub fn text_width(ui: &egui::Ui, text: &str) -> f32 {
    ui.painter()
        .layout_no_wrap(
            text.to_owned(),
            FontId::new(FONT_SIZE_BODY, FontFamily::Proportional),
            TEXT,
        )
        .size()
        .x
}

/// 普通按钮（含左右内边距）的外框宽度。
pub fn button_width(ui: &egui::Ui, text: &str) -> f32 {
    text_width(ui, text) + 2.0 * ui.spacing().button_padding.x
}

/// Tk Notebook：页签条 + 带边框的内容面板。
///
/// 返回 `(被点击的页签索引, 内容闭包返回值)`；`active` 页签的底边与面板连通。
pub fn tab_panel<R>(
    ui: &mut egui::Ui,
    tabs: &[&str],
    active: usize,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> (Option<usize>, R) {
    let tab_height = TAB_HEIGHT;
    let gap = 2.0;
    let avail = ui.available_width();
    let gaps = gap * (tabs.len().saturating_sub(1)) as f32;
    // 先缩小留白，必要时用表格字号，避免长页签比短页签多丢几个字。
    let measure = |size| {
        let font = FontId::new(size, FontFamily::Proportional);
        let labels: Vec<_> = tabs.iter().map(|title| {
            ui.painter().layout_no_wrap(title.to_string(), font.clone(), TEXT)
        }).collect();
        let text_width: f32 = labels.iter().map(|g| g.size().x).sum();
        let padding = (avail - gaps - text_width) / tabs.len().max(1) as f32;
        (labels, padding)
    };
    let (mut galleys, mut padding) = measure(FONT_SIZE_BODY);
    if padding < 8.0 {
        (galleys, padding) = measure(FONT_SIZE_TREE);
    }
    let mut clicked = None;
    let mut active_range: Option<(f32, f32)> = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (index, galley) in galleys.into_iter().enumerate() {
            let width = (galley.size().x + padding.min(22.0)).max(8.0);
            let (rect, response) =
                ui.allocate_exact_size(Vec2::new(width, tab_height), Sense::click());
            let is_active = index == active;
            let fill = if is_active { TAB_ACTIVE } else { TAB_INACTIVE };
            ui.painter().rect_filled(rect, 0.0, fill);
            if !is_active && response.hovered() {
                ui.painter()
                    .rect_filled(rect, 0.0, Color32::from_rgb(0xe9, 0xe7, 0xe2));
            }
            let stroke = Stroke::new(1.0, Color32::from_rgb(0x9e, 0x9a, 0x91));
            if is_active {
                ui.painter().line_segment(
                    [
                        Pos2::new(rect.left(), rect.top()),
                        Pos2::new(rect.right(), rect.top()),
                    ],
                    stroke,
                );
                ui.painter().line_segment(
                    [
                        Pos2::new(rect.left(), rect.top()),
                        Pos2::new(rect.left(), rect.bottom()),
                    ],
                    stroke,
                );
                ui.painter().line_segment(
                    [
                        Pos2::new(rect.right(), rect.top()),
                        Pos2::new(rect.right(), rect.bottom()),
                    ],
                    stroke,
                );
                active_range = Some((rect.left(), rect.right()));
            } else {
                ui.painter()
                    .rect_stroke(rect, 0.0, stroke, StrokeKind::Inside);
            }
            let text_pos = Pos2::new(
                rect.center().x - galley.size().x * 0.5,
                rect.center().y - galley.size().y * 0.5,
            );
            ui.painter()
                .with_clip_rect(rect.shrink2(Vec2::new(2.0, 0.0)))
                .galley(text_pos, galley, TEXT);
            if response.clicked() {
                clicked = Some(index);
            }
        }
    });

    // 内容面板（先画填充和内容，再补边框，跳过活动页签下方的顶边）。
    let panel = egui::Frame::NONE
        .fill(BG)
        .inner_margin(Margin::same(8))
        .show(ui, |ui| {
            // 填满父级分配的剩余高度，避免页面内容把后续状态栏顶出窗口。
            ui.set_min_height(ui.available_height().max(0.0));
            add(ui)
        });
    let rect = panel.response.rect;
    let painter = ui.painter();
    let stroke = Stroke::new(1.0, Color32::from_rgb(0x9e, 0x9a, 0x91));
    let left = rect.left();
    let right = rect.right();
    let top = rect.top();
    let bottom = rect.bottom();
    match active_range {
        Some((tab_left, tab_right)) if tab_left > left && tab_right < right => {
            painter.line_segment([Pos2::new(left, top), Pos2::new(tab_left, top)], stroke);
            painter.line_segment([Pos2::new(tab_right, top), Pos2::new(right, top)], stroke);
        }
        _ => {
            painter.line_segment([Pos2::new(left, top), Pos2::new(right, top)], stroke);
        }
    }
    painter.line_segment([Pos2::new(left, top), Pos2::new(left, bottom)], stroke);
    painter.line_segment([Pos2::new(right, top), Pos2::new(right, bottom)], stroke);
    painter.line_segment([Pos2::new(left, bottom), Pos2::new(right, bottom)], stroke);
    (clicked, panel.inner)
}
