//! ND-Astralan · 两个窗口共用一个协议。位置使用逻辑像素，不随显示器缩放率变化。
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub photo: bool,
    pub remember: bool,
    pub offset: u32,
    pub port: u16,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            photo: true,
            remember: true,
            offset: 0,
            port: 8081,
        }
    }
}
impl Settings {
    pub fn normalize(&mut self) {
        self.offset = if self.remember {
            self.offset.min(62 * (super::HISTORY as u32 - 1))
        } else {
            0
        };
        if self.port == 0 {
            self.port = 8081;
        }
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let bytes = match fs::read(path) {
            Ok(data) => data,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e.to_string()),
        };
        match serde_json::from_slice::<Self>(&bytes) {
            Ok(mut prefs) => {
                prefs.normalize();
                Ok(prefs)
            }
            Err(e) => Err(e.to_string()),
        }
    }
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let mut prefs = self.clone();
        prefs.normalize();
        let data = match serde_json::to_vec_pretty(&prefs) {
            Ok(data) => data,
            Err(e) => return Err(e.to_string()),
        };
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        if let Err(e) = fs::write(&tmp, data) {
            return Err(e.to_string());
        }
        fs::rename(tmp, path).map_err(|e| e.to_string())
    }
}

pub fn folder() -> PathBuf {
    match std::env::current_exe() {
        Ok(mut p) => {
            p.pop();
            p
        }
        Err(_) => std::process::exit(2),
    }
}

// 普通发送只走现有 AetherIsle 的 --local 通道，问题通过标准输入传递，避免出现在进程命令行。
// 各窗口、端口分开存档。只在本窗口同一会话中显式续聊，不隐式拿 latest。
pub enum Action {
    Send(String),
    Latest,
    Detect,
}

pub struct Request {
    pub variant: &'static str,
    pub port: u16,
    pub session: Option<String>,
    pub action: Action,
}
#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Reply {
    Model { name: String },
    History { session: String, text: String },
    Turn { session: String, text: String },
}
impl Reply {
    pub fn session(&self) -> Option<&str> {
        match self {
            Self::History { session, .. } | Self::Turn { session, .. } => Some(session),
            Self::Model { .. } => None,
        }
    }
}
impl Request {
    pub fn run(&self, dir: &Path) -> Result<Reply, String> {
        if self.port == 0 {
            return Err("端口必须在 1 到 65535 之间".into());
        }
        let mut cmd = Command::new(dir.join("aetherisle-chat.exe"));
        cmd.arg("--local")
            .arg("--home")
            .arg(
                dir.join("chats")
                    .join(format!("{}-{}", self.variant, self.port)),
            )
            .arg("--base-url")
            .arg(format!("http://127.0.0.1:{}/v1", self.port))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .env_remove("AETHERISLE_API_KEY")
            .env_remove("AIWS_API_KEY")
            .env_remove("OPENAI_API_KEY");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        match &self.action {
            Action::Send(text) => {
                if text.trim().is_empty() {
                    return Err("请先输入消息".into());
                }
                cmd.args(["chat", "--format", "stream-json", "--oneshot"])
                    .stdin(Stdio::piped());
                if let Some(id) = &self.session {
                    cmd.arg("--continue").arg(id);
                }
            }
            Action::Latest => {
                cmd.args(["--continue", "latest", "sessions"]);
            }
            Action::Detect => {
                cmd.arg("models");
            }
        }
        let mut child = match cmd.spawn() {
            Ok(v) => v,
            Err(_) => return Err("无法启动 aetherisle-chat.exe，请检查程序目录".into()),
        };
        let sent = match &self.action {
            Action::Send(text) => match child.stdin.take() {
                Some(mut file) => file.write_all(text.as_bytes()).is_ok(),
                None => false,
            },
            _ => true,
        };
        let out = match child.wait_with_output() {
            Ok(o) => o,
            Err(_) => return Err("读取 AetherIsle 输出失败".into()),
        };
        if !sent || !out.status.success() {
            return Err(match self.action {
                Action::Latest => "尚无会话或读取失败，请检查档案".into(),
                Action::Detect => format!("检测失败，请检查本机 {} 端口的单模型服务", self.port),
                Action::Send(_) => "发送失败，已保留输入。请检查本机模型与存储".into(),
            });
        }
        if matches!(self.action, Action::Send(_)) {
            return parse_result(&out.stdout);
        }
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
            return Err("AetherIsle 返回格式错误".into());
        };
        if matches!(self.action, Action::Detect) {
            if let Some(name) = v["model"]
                .as_str()
                .and_then(|s| s.rsplit(['/', '\\']).next())
            {
                return Ok(Reply::Model {
                    name: name.to_owned(),
                });
            }
            return Err("无法识别模型".into());
        }
        let (Some(id), Some(messages)) = (v["session_id"].as_str(), v["messages"].as_array())
        else {
            return Err("缺少会话记录".into());
        };
        let mut text = String::new();
        for item in messages {
            let who = match item["role"].as_str() {
                Some("user") => "你",
                Some("assistant") => "星澜",
                _ => continue,
            };
            if let Some(body) = item["content"].as_str() {
                text.push_str(&format!("{who}　{body}\n\n"));
            }
        }
        Ok(Reply::History {
            session: id.to_owned(),
            text,
        })
    }
}
fn parse_result(bytes: &[u8]) -> Result<Reply, String> {
    for line in bytes.split(|c| *c == b'\n').rev() {
        let Ok(v) = serde_json::from_slice::<serde_json::Value>(line) else {
            continue;
        };
        if v["type"] != "result" || v["exit_code"] != 0 {
            continue;
        }
        if let (Some(id), Some(text)) = (v["session_id"].as_str(), v["text"].as_str()) {
            if !text.trim().is_empty() && !id.is_empty() {
                return Ok(Reply::Turn {
                    session: id.into(),
                    text: text.into(),
                });
            }
        }
    }
    Err("AetherIsle 未返回完整回答，问题已保留".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offset() {
        let mut s = Settings {
            offset: 12345,
            ..Settings::default()
        };
        s.normalize();
        assert_eq!(s.offset, 12345);
        s.remember = false;
        s.normalize();
        assert_eq!(s.offset, 0);
        s.remember = true;
        s.offset = u32::MAX;
        s.normalize();
        assert!(s.offset < 31000);
    }
    #[test]
    fn no_fake_reply() {
        assert!(parse_result(br#"{"type":"text","text":"partial"}"#).is_err());
        assert!(
            matches!(parse_result("{\"type\":\"result\",\"exit_code\":0,\"text\":\"星澜\",\"session_id\":\"1\"}\n".as_bytes()),Ok(Reply::Turn{text,..}) if text=="星澜")
        );
    }
}
