//! 字体配置：优先系统字体（Windows `Segoe UI` / `Consolas`），
//! 回退到 egui 默认字体并以内嵌 Noto Sans CJK SC 兜底中文（AC-N41）。
//!
//! Python 版使用 `Segoe UI` 与 `Consolas`；egui 不提供字重选择（`RichText::strong`
//! 只改变文字颜色），因此这里只负责字形族回退链，粗体由 `strong()` 语义近似。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

/// 内嵌 OFL CJK 字体兜底（AC-N41；无外部资源文件）。
///
/// Noto Sans CJK Regular (SIL OFL 1.1，许可见 `assets/NotoSansCJK-LICENSE.txt`)，
/// TTC 集合内 face index 2 = `Noto Sans CJK SC`。
pub const CJK_FONT: &[u8] = include_bytes!("../../assets/NotoSansCJK-Regular.ttc");
pub const CJK_FONT_FACE_INDEX: u32 = 2;
pub const CJK_FONT_NAME: &str = "noto_sans_cjk_sc";
pub const SYSTEM_PROPORTIONAL_NAME: &str = "system_proportional";
pub const SYSTEM_MONOSPACE_NAME: &str = "system_monospace";
pub const SYSTEM_BOLD_NAME: &str = "system_bold";
pub const BOLD_FAMILY_NAME: &str = "bold";

/// 运行时从系统读取的字体字节（缺失时为 `None`，安静回退）。
#[derive(Clone, Default)]
pub struct SystemFontData {
    pub proportional: Option<Vec<u8>>,
    pub monospace: Option<Vec<u8>>,
    pub bold: Option<Vec<u8>>,
}

/// Windows 系统字体路径：`%WINDIR%\Fonts\segoeui.ttf` 与 `consola.ttf`。
pub fn windows_font_paths(windir: &Path) -> (PathBuf, PathBuf) {
    let fonts = windir.join("Fonts");
    (fonts.join("segoeui.ttf"), fonts.join("consola.ttf"))
}

/// Windows 粗体路径：`%WINDIR%\Fonts\segoeuib.ttf`。
pub fn windows_bold_font_path(windir: &Path) -> PathBuf {
    windir.join("Fonts").join("segoeuib.ttf")
}

/// 最小字体文件头检查，避免把损坏/非字体文件交给 egui 解析。
pub fn looks_like_font(bytes: &[u8]) -> bool {
    let Some(head) = bytes.get(..4) else {
        return false;
    };
    head == &[0x00, 0x01, 0x00, 0x00][..]
        || head == &b"OTTO"[..]
        || head == &b"ttcf"[..]
        || head == &b"true"[..]
        || head == &b"typ1"[..]
}

fn read_font_if_valid(path: &Path) -> Option<Vec<u8>> {
    let bytes = std::fs::read(path).ok()?;
    looks_like_font(&bytes).then_some(bytes)
}

/// 读取当前平台的系统字体；失败或不存在时返回空（回退到内嵌/默认字体）。
pub fn system_font_data() -> SystemFontData {
    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let (segoe, consola) = windows_font_paths(&windir);
        SystemFontData {
            proportional: read_font_if_valid(&segoe),
            monospace: read_font_if_valid(&consola),
            bold: read_font_if_valid(&windows_bold_font_path(&windir)),
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Python Tk 在 Linux 上的默认字体为 DejaVu Sans / DejaVu Sans Mono；
        // 存在时优先加载，缺失则回退 egui 默认字体 + 内嵌 Noto CJK。
        const SANS: &[&str] = &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            "/usr/share/fonts/TTF/DejaVuSans.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans.ttf",
        ];
        const MONO: &[&str] = &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            "/usr/share/fonts/dejavu/DejaVuSansMono.ttf",
        ];
        const BOLD: &[&str] = &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/TTF/DejaVuSans-Bold.ttf",
            "/usr/share/fonts/dejavu/DejaVuSans-Bold.ttf",
        ];
        let find = |paths: &[&str]| {
            paths
                .iter()
                .find_map(|path| read_font_if_valid(Path::new(path)))
        };
        SystemFontData {
            proportional: find(SANS),
            monospace: find(MONO),
            bold: find(BOLD),
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        SystemFontData::default()
    }
}

/// 构建 egui 字体定义：系统字体置于族首，CJK 兜底置于族尾。
pub fn build_font_definitions(system: SystemFontData) -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    let mut proportional = None;
    if let Some(bytes) = system.proportional {
        fonts.font_data.insert(
            SYSTEM_PROPORTIONAL_NAME.to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        proportional = Some(SYSTEM_PROPORTIONAL_NAME.to_owned());
    }
    let mut monospace = None;
    if let Some(bytes) = system.monospace {
        fonts.font_data.insert(
            SYSTEM_MONOSPACE_NAME.to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        monospace = Some(SYSTEM_MONOSPACE_NAME.to_owned());
    }
    let mut bold = None;
    if let Some(bytes) = system.bold {
        fonts.font_data.insert(
            SYSTEM_BOLD_NAME.to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        bold = Some(SYSTEM_BOLD_NAME.to_owned());
    }
    let mut cjk = egui::FontData::from_static(CJK_FONT);
    cjk.index = CJK_FONT_FACE_INDEX;
    fonts
        .font_data
        .insert(CJK_FONT_NAME.to_owned(), Arc::new(cjk));

    for (family, prefix) in [
        (egui::FontFamily::Proportional, proportional),
        (egui::FontFamily::Monospace, monospace),
    ] {
        let list = fonts.families.entry(family).or_default();
        if let Some(name) = prefix {
            list.insert(0, name);
        }
        list.push(CJK_FONT_NAME.to_owned());
    }
    // 粗体族：优先系统粗体，其余字符按常规族回退（含内嵌 CJK）。
    let mut bold_list = Vec::new();
    if let Some(name) = bold {
        bold_list.push(name);
    }
    if let Some(list) = fonts.families.get(&egui::FontFamily::Proportional) {
        bold_list.extend(list.iter().cloned());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name(BOLD_FAMILY_NAME.into()), bold_list);
    fonts
}

/// 安装全局字体（与 `main.rs` 共用；测试也调用此函数保证字体一致）。
pub fn configure_fonts(ctx: &egui::Context) {
    ctx.set_fonts(build_font_definitions(system_font_data()));
}
