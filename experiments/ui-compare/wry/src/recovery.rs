//! ND-Astralan · 只在窗口活着时保存界面状态。草稿不写入配置或数据库。
use demo::{Action, Reply};

#[derive(Default, serde::Serialize)]
pub struct Screen {
    pub draft: String,
    pub mode: u8,
    pub scroll: Option<u32>,
    pub pending: Option<&'static str>,
    // 已载入的历史只有正文。后续每一轮才有单独的问题和回答。
    chat: Vec<(Option<String>, String)>,
    error: Option<String>,
}

impl Screen {
    pub fn begin(&mut self, command: &str) -> Option<Action> {
        if self.pending.is_some() {
            return None;
        }
        let (kind, action) = match command {
            "detect" => ("detect", Action::Detect),
            "latest" => ("latest", Action::Latest),
            _ => {
                let Some(text) = command.strip_prefix("send:") else {
                    return None;
                };
                self.draft = text.to_owned();
                ("send", Action::Send(text.to_owned()))
            }
        };
        self.pending = Some(kind);
        self.error = None;
        Some(action)
    }

    // 即使此时页面已退出，也先在宿主接住结果。恢复界面只读这里，绝不重发请求。
    pub fn finish(&mut self, result: &Result<Reply, String>) {
        self.pending = None;
        match result {
            Ok(Reply::Turn { text, .. }) => {
                self.chat
                    .push((Some(std::mem::take(&mut self.draft)), text.clone()));
            }
            Ok(Reply::History { text, .. }) => {
                self.chat = vec![(None, text.clone())];
            }
            Ok(Reply::Model { .. }) => return,
            Err(message) => {
                self.error = Some(message.clone());
                return;
            }
        }
        self.mode = 4;
        self.scroll = None;
    }

    pub fn select(&mut self, mode: u8) {
        self.mode = mode;
        self.scroll = None;
        self.error = None;
        if mode == 0 {
            self.chat.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_turn_is_never_reissued() {
        let mut screen = Screen::default();
        assert!(matches!(screen.begin("send:你好"), Some(Action::Send(_))));
        assert!(screen.begin("send:你好").is_none());
        screen.finish(&Ok(Reply::Turn {
            session: "id".into(),
            text: "好".into(),
        }));
        assert_eq!(screen.chat, vec![(Some("你好".into()), "好".into())]);
        assert!(screen.pending.is_none() && screen.draft.is_empty());
        assert_eq!(screen.mode, 4);
        assert!(screen.begin("send:下一句").is_some());
        screen.finish(&Err("本机服务断开".into()));
        assert_eq!(screen.draft, "下一句");
        assert_eq!(screen.chat.len(), 1);
        screen.select(0);
        assert!(screen.chat.is_empty());
    }
}
