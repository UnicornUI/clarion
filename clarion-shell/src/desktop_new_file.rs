// SPDX-License-Identifier: GPL-3.0-or-later
//! New-file commands in the desktop context menu.
//!
//! The menu offers a fixed set of text formats. Each format owns its extension,
//! the default stem and the minimal template written when the file is created,
//! so the desktop view only has to carry the chosen kind through the inline
//! naming field.
use std::path::PathBuf;

/// The stem the inline field starts with. The extension is never part of the
/// editable text.
pub(crate) const DEFAULT_STEM: &str = "未命名";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NewFileKind {
    Text,
    Markdown,
    Json,
    Shell,
    Html,
    Css,
    Python,
}

impl NewFileKind {
    /// Menu order: the plainest format first, scripts last.
    pub(crate) const ALL: [NewFileKind; 7] = [
        NewFileKind::Text,
        NewFileKind::Markdown,
        NewFileKind::Json,
        NewFileKind::Shell,
        NewFileKind::Html,
        NewFileKind::Css,
        NewFileKind::Python,
    ];

    pub(crate) fn extension(self) -> &'static str {
        match self {
            NewFileKind::Text => "txt",
            NewFileKind::Markdown => "md",
            NewFileKind::Json => "json",
            NewFileKind::Shell => "sh",
            NewFileKind::Html => "html",
            NewFileKind::Css => "css",
            NewFileKind::Python => "py",
        }
    }

    /// The menu label, including the fixed extension so seven similar rows stay
    /// distinguishable.
    pub(crate) fn label(self) -> &'static str {
        match self {
            NewFileKind::Text => "文本文档 (.txt)",
            NewFileKind::Markdown => "Markdown 文档 (.md)",
            NewFileKind::Json => "JSON 文件 (.json)",
            NewFileKind::Shell => "Shell 脚本 (.sh)",
            NewFileKind::Html => "HTML 文件 (.html)",
            NewFileKind::Css => "CSS 文件 (.css)",
            NewFileKind::Python => "Python 脚本 (.py)",
        }
    }

    /// Scripts are created executable; documents stay 0644.
    pub(crate) fn executable(self) -> bool {
        matches!(self, NewFileKind::Shell | NewFileKind::Python)
    }

    /// A placeholder path used only to pick the desktop icon for the inline
    /// tile; the file does not exist yet.
    pub(crate) fn preview_path(self) -> PathBuf {
        PathBuf::from(format!("{DEFAULT_STEM}.{}", self.extension()))
    }

    /// The editable stem: a trailing copy of this kind's extension is dropped so
    /// typing `笔记.md` never creates `笔记.md.md`.
    pub(crate) fn stem(self, name: &str) -> String {
        let name = name.trim();
        let suffix = format!(".{}", self.extension());
        if name.len() >= suffix.len() && name.to_ascii_lowercase().ends_with(&suffix) {
            name[..name.len() - suffix.len()].trim_end().to_string()
        } else {
            name.to_string()
        }
    }

    pub(crate) fn file_name(self, name: &str) -> String {
        format!("{}.{}", self.stem(name), self.extension())
    }

    pub(crate) fn numbered_file_name(self, name: &str, index: usize) -> String {
        format!("{} ({}).{}", self.stem(name), index, self.extension())
    }

    /// An unused default stem for the inline field.
    pub(crate) fn available_name(self, entries: &[String]) -> String {
        let taken = |name: &str| {
            let file = self.file_name(name);
            entries.iter().any(|entry| entry == &file)
        };
        if !taken(DEFAULT_STEM) {
            return DEFAULT_STEM.to_string();
        }
        for index in 2..=entries.len() + 2 {
            let name = format!("{DEFAULT_STEM} {index}");
            if !taken(&name) {
                return name;
            }
        }
        DEFAULT_STEM.to_string()
    }

    /// The minimal skeleton written into a new file.
    pub(crate) fn template(self, name: &str) -> String {
        let stem = self.stem(name);
        match self {
            NewFileKind::Text => String::new(),
            NewFileKind::Markdown => format!("# {stem}\n\n"),
            NewFileKind::Json => "{}\n".to_string(),
            NewFileKind::Shell => "#!/usr/bin/env bash\n\nset -euo pipefail\n".to_string(),
            NewFileKind::Html => format!(
                "<!doctype html>\n<html lang=\"zh-CN\">\n<head>\n  <meta charset=\"utf-8\">\n  <title>{}</title>\n</head>\n<body>\n</body>\n</html>\n",
                escape_html(&stem)
            ),
            NewFileKind::Css => format!("/* {} */\n", stem.replace("*/", "* /")),
            NewFileKind::Python => "#!/usr/bin/env python3\n\n".to_string(),
        }
    }
}

fn escape_html(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&#39;"),
            _ => escaped.push(ch),
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_extensions_are_collapsed() {
        assert_eq!(NewFileKind::Markdown.file_name("笔记"), "笔记.md");
        assert_eq!(NewFileKind::Markdown.file_name("笔记.md"), "笔记.md");
        assert_eq!(NewFileKind::Markdown.file_name("笔记.MD"), "笔记.md");
        assert_eq!(NewFileKind::Text.file_name("a.txt.txt"), "a.txt.txt");
        assert_eq!(NewFileKind::Text.file_name("  spaced  "), "spaced.txt");
    }

    #[test]
    fn numbered_names_keep_one_extension() {
        assert_eq!(NewFileKind::Shell.numbered_file_name("run.sh", 2), "run (2).sh");
    }

    #[test]
    fn available_names_skip_taken_files() {
        let entries = vec!["未命名.txt".to_string(), "未命名 2.txt".to_string()];
        assert_eq!(NewFileKind::Text.available_name(&entries), "未命名 3");
        assert_eq!(NewFileKind::Text.available_name(&[]), "未命名");
    }

    #[test]
    fn templates_are_minimal_skeletons() {
        assert_eq!(NewFileKind::Text.template("笔记"), "");
        assert_eq!(NewFileKind::Markdown.template("提灯"), "# 提灯\n\n");
        assert_eq!(NewFileKind::Json.template("data"), "{}\n");
        assert_eq!(
            NewFileKind::Shell.template("run"),
            "#!/usr/bin/env bash\n\nset -euo pipefail\n"
        );
        assert_eq!(
            NewFileKind::Python.template("run"),
            "#!/usr/bin/env python3\n\n"
        );
        assert_eq!(NewFileKind::Css.template("a*/b"), "/* a* /b */\n");
        let html = NewFileKind::Html.template("a<b>");
        assert!(html.starts_with("<!doctype html>\n"));
        assert!(html.contains("<title>a&lt;b&gt;</title>"));
        assert!(html.contains("</html>\n"));
    }

    #[test]
    fn only_scripts_are_executable() {
        for kind in NewFileKind::ALL {
            assert_eq!(
                kind.executable(),
                matches!(kind, NewFileKind::Shell | NewFileKind::Python)
            );
        }
    }
}
