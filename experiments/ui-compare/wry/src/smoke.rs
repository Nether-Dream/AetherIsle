//! ND-Astralan · 隐藏窗口的验收流程。故障注入和进程查询均不编入成品。
use crate::UiEvent;
use crate::faults::{gpu_pid, simulate};
use std::time::{Duration, Instant};
use tao::{event::Event, event_loop::ControlFlow};
use wry::WebView;

pub struct Smoke {
    faults: bool,
    exits: u32,
    sends: u32,
    limit: Instant,
    pub checked: bool,
}

impl Smoke {
    pub fn new(root: &std::path::Path) -> Self {
        let faults = matches!(std::env::var("AETHERISLE_CHECK_RECOVERY"),Ok(flag) if flag=="1");
        if faults {
            let profile = root.join("webview");
            assert_eq!(
                std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").as_deref(),
                Some(profile.as_os_str())
            );
            assert!(
                profile.is_absolute() && !profile.exists(),
                "只允许使用独立的新测试目录"
            );
        }
        Self {
            faults,
            exits: 0,
            sends: 0,
            limit: Instant::now() + Duration::from_secs(100),
            checked: false,
        }
    }

    pub fn inject(&self, page: &str) -> String {
        let script = if self.faults {
            include_str!("recovery.live.js")
        } else {
            include_str!("controls.live.js")
        };
        page.replace("</html>", &format!("<script>{script}</script></html>"))
    }

    pub fn ready(&self, view: &WebView) {
        if self.faults {
            assert!(
                view.evaluate_script(&format!("testRecovery({})", self.exits))
                    .is_ok()
            );
        }
    }

    pub fn handle(
        &mut self,
        event: &Event<'_, UiEvent>,
        view: &WebView,
        flow: &mut ControlFlow,
    ) -> bool {
        if Instant::now() >= self.limit {
            *flow = ControlFlow::Exit;
            return true;
        }
        *flow = ControlFlow::WaitUntil(self.limit);
        match event {
            Event::UserEvent(UiEvent::GpuExited) => {
                println!("GpuProcessExited");
                let _notified = view.evaluate_script("window.gpuExited=true");
            }
            Event::UserEvent(UiEvent::RendererExited) => {
                self.exits += 1;
                println!("RenderProcessExited {}", self.exits);
            }
            Event::UserEvent(UiEvent::Page(msg)) if msg.starts_with("smoke:") => {
                println!("{msg}");
                self.checked = msg == "smoke:ok";
                if self.checked && self.faults {
                    assert_eq!((self.exits, self.sends), (2, 1));
                }
                *flow = ControlFlow::Exit;
                return true;
            }
            Event::UserEvent(UiEvent::Page(msg)) if self.faults => {
                match msg.as_str() {
                    "test-pid" => {
                        if let Some(pid) = gpu_pid(view) {
                            let _sent = view.evaluate_script(&format!("window.gpuPid={pid}"));
                        }
                    }
                    "test-gpu" | "test-render" => simulate(view, msg == "test-gpu"),
                    _ if msg.starts_with("test-pids:") => println!("{msg}"),
                    _ => {
                        if msg.starts_with("ask:send:") {
                            self.sends += 1;
                        }
                        return false;
                    }
                }
                return true;
            }
            _ => {}
        }
        false
    }
}
