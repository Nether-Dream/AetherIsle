//! ND-Astralan · 侧栏是窗口偏好，切换档案或刷新时仍使用本次窗口的最新选择。
use serde::{Deserialize, Serialize};
use std::{fs, io::Write, path::Path};

#[derive(Default, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sidebar {
    // 必须明确传入宽度或 null，不能省略字段。
    #[serde(deserialize_with = "Deserialize::deserialize")]
    width: Option<u16>,
    collapsed: bool,
}

impl Sidebar {
    pub fn parse(text: &str) -> Option<Self> {
        // serde 也能按位置解码数组，这里只接受对象。
        if !text.trim_start().starts_with('{') {
            return None;
        }
        match serde_json::from_str::<Self>(text) {
            Ok(value) if matches!(value.width, None | Some(215..=440)) => Some(value),
            _ => None,
        }
    }

    // 缺失时使用默认值，已有文件无法识别时禁写。
    pub fn load(path: &Path) -> Option<Self> {
        match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_file() => match fs::read_to_string(path) {
                Ok(text) => Self::parse(&text),
                Err(_) => None,
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(Self::default()),
            _ => None,
        }
    }

    pub fn save(&self, path: &Path, initial: Option<&Self>) {
        let Some(previous) = initial else { return };
        if self == previous || Self::load(path).as_ref() != initial {
            return;
        }
        let Ok(data) = serde_json::to_vec(self) else {
            return;
        };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        let Ok(mut file) = fs::File::create_new(&tmp) else {
            return;
        };
        if file.write_all(&data).is_ok() {
            drop(file);
            let _saved = fs::rename(tmp, path);
        }
    }
}
