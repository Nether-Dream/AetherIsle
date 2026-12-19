//! ND-Astralan · 记住上次读到哪里。只有会话 ID 与纵向位置可以写入便携目录。
use serde::{Deserialize, Serialize};
use std::{fs, path::Path};

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Position {
    id: String,
    // 位于末尾时保存空值，下一次打开仍跟随最新内容。
    y: Option<u32>,
}

pub struct Reading {
    pub position: Option<Position>,
    writable: bool,
    changed: bool,
}
impl Reading {
    pub fn load(path: &Path) -> Self {
        let (position, writable) = match fs::read(path) {
            Ok(bytes) => match serde_json::from_slice::<Position>(&bytes) {
                Ok(saved) => (Some(saved), true),
                Err(_) => (None, false),
            },
            Err(e) => (None, e.kind() == std::io::ErrorKind::NotFound),
        };
        Self {
            position,
            writable,
            changed: false,
        }
    }

    pub fn update(&mut self, raw: &str) {
        let Ok(next) = serde_json::from_str::<Position>(raw) else {
            return;
        };
        if next.id.len() != 36 || !next.id.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-') {
            return;
        }
        if self.position.as_ref() != Some(&next) {
            self.position = Some(next);
            self.changed = true;
        }
    }

    pub fn save(&self, path: &Path) {
        if !self.writable || !self.changed {
            return;
        }
        let Ok(data) = serde_json::to_vec(&self.position) else {
            return;
        };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if fs::write(&tmp, data).is_ok() {
            let _saved = fs::rename(tmp, path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn position_isolated_from_draft() {
        let mut reading = Reading {
            position: None,
            writable: true,
            changed: false,
        };
        reading.update(r#"{"id":"b38904f5-27fa-4d8f-91eb-d19222cf489a","y":150,"draft":"草稿"}"#);
        assert!(!reading.changed);
        reading.update(r#"{"id":"b38904f5-27fa-4d8f-91eb-d19222cf489a","y":150}"#);
        assert!(matches!(
            reading.position,
            Some(Position { y: Some(150), .. })
        ));
    }
}
