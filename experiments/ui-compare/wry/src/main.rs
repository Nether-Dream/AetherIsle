//! ND-Astralan · 本地界面，显式发送才启动对话进程。
#![windows_subsystem = "windows"]
#[cfg(all(test, windows))]
#[path = "../../../../desktop/tests/support/faults.rs"]
mod faults;
// 实验窗口与正式窗口共用重载上限及 WebView2 通知，两套界面分别编译。
#[path = "../../../../desktop/src/limits.rs"]
mod limits;
#[cfg(windows)]
#[path = "../../../../desktop/src/process.rs"]
mod process;
mod recovery;
#[cfg(all(test, windows))]
mod smoke;
use std::{borrow::Cow, time::Duration};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::WindowBuilder,
};
use wry::{WebViewBuilder, http::Response};

const VARIANT: &str = "A";
const TITLE: &str = "AetherIsle · A / WebView2";

enum UiEvent {
    Page(String),
    Reply(Result<demo::Reply, String>),
    #[cfg(windows)]
    RendererExited,
    #[cfg(windows)]
    BrowserExited,
    #[cfg(all(test, windows))]
    GpuExited,
}

fn main() {
    run(demo::folder());
}

fn run(root: std::path::PathBuf) {
    let mut probe = demo::Probe::start();
    let mut builder = EventLoopBuilder::<UiEvent>::with_user_event();
    #[cfg(all(test, windows))]
    {
        use tao::platform::windows::EventLoopBuilderExtWindows;
        builder.with_any_thread(true);
    }
    let event_loop = builder.build();
    let proxy = event_loop.create_proxy();
    let config = root.join(format!("ui-{VARIANT}.json"));
    let (mut prefs, writable) = match demo::Settings::load(&config) {
        Ok(s) if !probe.bench => (s, true),
        Ok(_) => (demo::Settings::default(), false),
        Err(_) => (demo::Settings::default(), false),
    };
    let mut dirty = false;
    let mut screen = recovery::Screen::default();
    let mut loaded = false;
    let mut recovering = false;
    #[cfg(windows)]
    let mut reloads = limits::Reloads::default();
    let mut session = None;
    let result_proxy = proxy.clone();
    let window = match WindowBuilder::new()
        .with_visible(!cfg!(test))
        .with_title(TITLE)
        .with_inner_size(LogicalSize::new(1160.0, 730.0))
        .with_min_inner_size(LogicalSize::new(760.0, 560.0))
        .build(&event_loop)
    {
        Ok(v) => v,
        Err(_) => {
            probe.mark("window-error");
            std::process::exit(2);
        }
    };
    let settings = match serde_json::to_string(&prefs) {
        Ok(s) => s,
        Err(_) => return,
    };
    let page = include_str!("index.html")
        .replace("__PREFS__", &settings)
        .replace("__WRITABLE__", &writable.to_string())
        .replace("__HISTORY__", &demo::lines().join("\n"))
        .replace("__FRAMES__", &demo::frames().join("\n"))
        .replace("__BENCH__", &probe.bench.to_string())
        .replace("__IDLE__", &demo::IDLE_MS.to_string())
        .replace("__INTERVAL__", &demo::INTERVAL_MS.to_string());
    #[cfg(all(test, windows))]
    let mut smoke = smoke::Smoke::new(&root);
    #[cfg(all(test, windows))]
    let page = smoke.inject(&page);
    let image = match std::fs::read(demo::asset()) {
        Ok(bytes) => bytes,
        Err(_) => {
            probe.mark("image-error");
            std::process::exit(3);
        }
    };
    // 由 WebView2 根据当前图形环境选择硬件加速或软件回退。渲染方式不影响会话目录。
    let webview = WebViewBuilder::new()
        .with_navigation_handler(|url| {
            matches!(
                url.as_str(),
                "http://aetherisle.localhost/" | "aetherisle://localhost/" | "https://aetherisle.localhost/"
            )
        })
        .with_background_color((18, 21, 34, 255))
        .with_custom_protocol("aetherisle".into(), move |_, req| {
            let (mime, bytes): (&str, Vec<u8>) = match req.uri().path() {
                "/" => ("text/html; charset=utf-8", page.as_bytes().to_vec()),
                "/N90.jpg" => ("image/jpeg", image.clone()),
                _ => ("text/plain", Vec::new()),
            };
            match Response::builder()
                .header("Content-Type", mime)
                .body(Cow::Owned(bytes))
            {
                Ok(r) => r,
                Err(_) => Response::new(Cow::Owned(Vec::new())),
            }
        })
        .with_url("aetherisle://localhost/")
        .with_ipc_handler(move |msg| {
            if let Err(_closed) = proxy.send_event(UiEvent::Page(msg.body().to_owned())) {}
        })
        .build(&window);
    let webview = match webview {
        Ok(v) => v,
        Err(_) => {
            probe.mark("webview-error");
            std::process::exit(4);
        }
    };
    #[cfg(windows)]
    if !probe.bench && !process::watch(&webview, result_proxy.clone()) {
        window.set_title("AetherIsle · 无法监听页面故障");
    }
    let mut stop = None;
    let events = |event: Event<'_, UiEvent>,
                  _: &tao::event_loop::EventLoopWindowTarget<UiEvent>,
                  control_flow: &mut ControlFlow| {
        let _keep_alive = (&window, &webview);
        *control_flow = ControlFlow::Wait;
        #[cfg(all(test, windows))]
        if smoke.handle(&event, &webview, control_flow) {
            return;
        }
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if dirty && writable {
                    let _saved = prefs.save(&config);
                }
                *control_flow = ControlFlow::Exit;
            }
            #[cfg(windows)]
            Event::UserEvent(UiEvent::RendererExited) => {
                recovering = true;
                if reloads.allow(std::time::Instant::now()) && webview.reload().is_ok() {
                    window.set_title("AetherIsle · 正在恢复页面…");
                } else {
                    window.set_title("AetherIsle · 页面恢复失败，请重新打开窗口");
                }
            }
            #[cfg(windows)]
            Event::UserEvent(UiEvent::BrowserExited) => {
                recovering = true;
                window.set_title("AetherIsle · WebView2 已退出，请重新打开窗口");
            }
            Event::UserEvent(UiEvent::Page(msg)) if probe.bench => {
                probe.mark(&msg);
                if msg.starts_with("done ") || msg.ends_with("-error") {
                    stop = Some(std::time::Instant::now() + Duration::from_millis(300));
                }
            }
            Event::UserEvent(UiEvent::Page(msg)) => {
                if msg == "ready" {
                    if loaded || recovering {
                        let state = serde_json::json!({"screen":screen,"prefs":prefs});
                        if webview
                            .evaluate_script(&format!("restoreScreen({state})"))
                            .is_ok()
                        {
                            recovering = false;
                            window.set_title(TITLE);
                        } else {
                            window.set_title("AetherIsle · 无法恢复页面，请重新打开窗口");
                        }
                    }
                    loaded = true;
                    #[cfg(all(test, windows))]
                    smoke.ready(&webview);
                } else if let Some(text) = msg.strip_prefix("draft:") {
                    if screen.pending.is_none() {
                        screen.draft = text.to_owned();
                    }
                } else if let Some(text) = msg.strip_prefix("scroll:") {
                    if screen.mode == 4 {
                        if let Ok(y) = text.parse() {
                            screen.scroll = Some(y);
                        }
                    }
                } else if let Some(text) = msg.strip_prefix("view:") {
                    if let Ok(mode @ 1..=3) = text.parse::<u8>() {
                        screen.select(mode);
                    }
                } else if let Some(text) = msg.strip_prefix("prefs:") {
                    if let Ok(mut next) = serde_json::from_str::<demo::Settings>(text) {
                        next.normalize();
                        if prefs.port != next.port {
                            session = None;
                        }
                        prefs = next;
                        dirty = true;
                    }
                } else if msg == "flush" && dirty && writable {
                    if prefs.save(&config).is_ok() {
                        dirty = false;
                    } else {
                        let _notice = webview.evaluate_script("saveFailed()");
                    }
                } else if msg == "reset" && screen.pending.is_none() {
                    session = None;
                    screen.select(0);
                } else if let Some(text) = msg.strip_prefix("ask:") {
                    if let Some(action) = screen.begin(text) {
                        let req = demo::Request {
                            variant: VARIANT,
                            port: prefs.port,
                            session: session.clone(),
                            action,
                        };
                        let events = result_proxy.clone();
                        let directory = root.clone();
                        std::thread::spawn(move || {
                            let result = req.run(&directory);
                            let _sent = events.send_event(UiEvent::Reply(result));
                        });
                    }
                }
            }
            Event::UserEvent(UiEvent::Reply(result)) => {
                screen.finish(&result);
                let value = match result {
                    Ok(reply) => {
                        if let Some(id) = reply.session() {
                            session = Some(id.to_owned());
                        }
                        serde_json::json!(reply)
                    }
                    Err(e) => serde_json::json!({"error":e}),
                };
                if !recovering {
                    let _rendered = webview.evaluate_script(&format!("showResult({value})"));
                }
            }
            _ => {}
        }
        if let Some(end) = stop {
            *control_flow = if std::time::Instant::now() >= end {
                ControlFlow::Exit
            } else {
                ControlFlow::WaitUntil(end)
            };
        }
    };
    use tao::platform::run_return::EventLoopExtRunReturn;
    let mut event_loop = event_loop;
    event_loop.run_return(events);
    #[cfg(all(test, windows))]
    assert!(smoke.checked, "真实 WebView2 测试未完成");
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "需要隔离的 AETHERISLE_CHECK_DIR 和本机单模型服务"]
fn live_controls() {
    let Some(dir) = std::env::var_os("AETHERISLE_CHECK_DIR") else {
        panic!("缺少测试目录");
    };
    let root = std::path::PathBuf::from(dir);
    assert!(!root.join("ui-A.json").exists() && !root.join("chats/A-8081").exists());
    run(root.clone());
    assert!(root.join("chats/A-8081/rust-state-v1.db").is_file());
    assert!(
        matches!(demo::Settings::load(&root.join("ui-A.json")),Ok(p) if !p.photo && p.port==8081 && p.offset>0)
    );
}
