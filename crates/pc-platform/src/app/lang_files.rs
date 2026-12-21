//! 外部语言包文件：程序目录 `lang/<tag>.lang` 的读写与枚举。
//!
//! 语言码与文件内容的解析/合并规则在 `pc_core::lang`（纯函数）；这里只管
//! "在哪读写、有哪些文件"，不判文案好坏。
//!
//! 为什么外部语言放程序目录而不是 `%APPDATA%`：规划口径一直是"exe 旁 `lang/` 纯文本
//! 键值文件，用户可自行编辑或新增"；启动加载与选项窗导入都认这一个目录。

use std::path::{Path, PathBuf};

use pc_core::lang::{self, LangPack};

/// 外部语言目录：程序目录下的 `lang/`。取不到程序目录时 `None`。
pub fn lang_dir() -> Option<PathBuf> {
    crate::foundation::paths::exe_dir()
        .ok()
        .map(|d| d.join("lang"))
}

/// `dir/<tag>.lang`；tag 不合法（可能带路径分隔符）时 `None`。
pub fn file_in(dir: &Path, tag: &str) -> Option<PathBuf> {
    lang::valid_tag(tag).then(|| dir.join(format!("{tag}.lang")))
}

/// 读外部覆盖/外部语言原文；文件不存在或读不了都是 `None`（调用方回退内置）。
pub fn read_external(tag: &str) -> Option<String> {
    let dir = lang_dir()?;
    let path = file_in(&dir, tag)?;
    crate::config_io::read(&path).ok().flatten()
}

/// 按当前程序目录加载语言包：内置打底 + 外部 `lang/<tag>.lang` 覆盖。
pub fn load_pack(tag: &str) -> LangPack {
    let external = read_external(tag);
    lang::load(tag, external.as_deref()).0
}

/// 一条外部语言（语言下拉列表用）：代码与显示名。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalLang {
    pub tag: String,
    pub name: String,
}

/// 列举 `dir` 下的外部语言（跳过内置语言、坏文件名与读不了的文件）；按 tag 排序。
pub fn list_external_in(dir: &Path) -> Vec<ExternalLang> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<ExternalLang> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("lang") {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        if !lang::valid_tag(stem) || lang::BUILTIN_TAGS.contains(&stem) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let meta = lang::parse_meta(&text);
        let tag = meta
            .tag
            .filter(|t| lang::valid_tag(t))
            .unwrap_or_else(|| stem.to_string());
        if lang::BUILTIN_TAGS.contains(&tag.as_str()) {
            continue;
        }
        let name = meta.name.filter(|n| !n.is_empty()).unwrap_or_else(|| {
            lang::native_name(&tag)
                .map(str::to_string)
                .unwrap_or_else(|| tag.clone())
        });
        if !out.iter().any(|x| x.tag == tag) {
            out.push(ExternalLang { tag, name });
        }
    }
    out.sort_by(|a, b| a.tag.cmp(&b.tag));
    out
}

/// 列举程序目录 `lang/` 下的外部语言。
pub fn list_external() -> Vec<ExternalLang> {
    lang_dir()
        .map(|d| list_external_in(&d))
        .unwrap_or_default()
}

/// 把一份语言文件写进 `dir/<tag>.lang`（覆盖同名）。
pub fn install_in(dir: &Path, tag: &str, text: &str) -> Result<PathBuf, String> {
    let path = file_in(dir, tag).ok_or_else(|| "invalid language tag".to_string())?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    crate::atomic_write(&path, text).map_err(|e| e.to_string())?;
    Ok(path)
}

/// 把一份语言文件写进程序目录 `lang/<tag>.lang`。
pub fn install(tag: &str, text: &str) -> Result<PathBuf, String> {
    let dir = lang_dir().ok_or_else(|| "cannot locate program directory".to_string())?;
    install_in(&dir, tag, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_and_install_round_trip_in_a_temp_dir() {
        let dir = std::env::temp_dir().join(format!(
            "pc-lang-files-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // 内置语言覆盖文件不进"可选语言"列表。
        std::fs::write(dir.join("zh-CN.lang"), "root.empty = 自定义\n").unwrap();
        std::fs::write(dir.join("bad name.lang"), "x = y\n").unwrap();
        install_in(
            &dir,
            "fr-FR",
            "# language-tag: fr-FR\n# language-name: Français\nroot.empty = Vide\n",
        )
        .unwrap();
        std::fs::write(dir.join("de-DE.lang"), "root.empty = Leer\n").unwrap();

        let list = list_external_in(&dir);
        let tags: Vec<&str> = list.iter().map(|x| x.tag.as_str()).collect();
        assert_eq!(tags, vec!["de-DE", "fr-FR"]);
        assert_eq!(list[1].name, "Français");
        assert_eq!(list[0].name, "de-DE", "没写 language-name 时退回 tag");

        // 安装覆盖已有文件。
        install_in(&dir, "fr-FR", "# language-tag: fr-FR\n# language-name: Français (CA)\n").unwrap();
        let again = list_external_in(&dir);
        assert_eq!(again.iter().find(|x| x.tag == "fr-FR").unwrap().name, "Français (CA)");

        // 非法 tag 直接拒绝（不能借 tag 穿越目录）。
        assert!(install_in(&dir, "../evil", "x = y\n").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
