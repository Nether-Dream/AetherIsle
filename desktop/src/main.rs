//! ND-Astralan · 桌面入口只负责窗口、启动和恢复。所有会话都由同目录的 AetherIsle 管理。
#![windows_subsystem = "windows"]
#[cfg(all(test, windows))]
#[path = "../tests/support/faults.rs"]
mod faults;
#[cfg(windows)]
mod folder;
mod limits;
#[cfg(windows)]
mod process;
mod reading;
mod sidebar;
use std::{
    cell::Cell,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{ChildStdin, Command, Stdio},
    rc::Rc,
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy},
    window::WindowBuilder,
};
use wry::{NewWindowResponse, WebViewBuilder, http::Response};

enum UiEvent {
    Page(String),
    Online(u16, ChildStdin),
    Stopped,
    RendererExited,
    BrowserExited,
    #[cfg(test)]
    GpuExited,
		#[cfg( all( test, windows ) )]
		PreviewFinished( Result< (), String > ),
}

// 只读同步管道返回的端口。启动失败时不尝试猜测端口，也不接管外部 Web 服务。
fn serve(root: &Path, proxy: EventLoopProxy<UiEvent>) {
    let mut cmd = Command::new(root.join("AetherIsle.exe"));
    cmd.current_dir(root).arg("--portable");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    cmd.args(["web", "--port", "0", "--desktop-stdio"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    std::thread::spawn(move || {
        if let Ok(mut service) = cmd.spawn() {
            if let (Some(pipe), Some(output)) = (service.stdin.take(), service.stdout.take()) {
                let mut line = String::new();
                let mut reader = BufReader::new(output);
                if reader.read_line(&mut line).is_ok() {
                    if let Ok(port @ 1..=65535) = line.trim().parse::<u16>() {
                        let _started = proxy.send_event(UiEvent::Online(port, pipe));
                    }
                }
            }
            let _closed = service.wait();
        }
        let _sent = proxy.send_event(UiEvent::Stopped);
    });
}

fn permitted(url: &str, port: u16) -> bool {
    if port == 0 {
        return matches!(
            url,
            "http://start.localhost/" | "https://start.localhost/" | "start://localhost/"
        );
    }
    let Some(path) = url.strip_prefix(&format!("http://127.0.0.1:{port}/")) else {
        return false;
    };
    path.is_empty() || path.starts_with('#')
}

fn main() {
    // 便携档案始终跟随窗口程序所在目录，快捷方式的工作目录不影响定位。
    let Ok(mut root) = std::env::current_exe() else {
        std::process::exit(2);
    };
    if !root.pop() {
        std::process::exit(2);
    }
    run(root);
}

fn run(root: PathBuf) {
    let mut builder = EventLoopBuilder::<UiEvent>::with_user_event();
    #[cfg(all(test, windows))]
    {
        use tao::platform::windows::EventLoopBuilderExtWindows;
        builder.with_any_thread(true);
    }
    let mut events = builder.build();
    let proxy = events.create_proxy();
    let pages = proxy.clone();
    let port = Rc::new(Cell::new(0u16));
    let current = port.clone();
    #[cfg(windows)]
    let picker = Rc::new(folder::Picker::default());
    #[cfg(windows)]
    let (ipc_picker, ipc_port) = (picker.clone(), port.clone());
    let Ok(window) = WindowBuilder::new()
        .with_title("AetherIsle")
        .with_visible(!cfg!(test))
        .with_inner_size(LogicalSize::new(1200.0, 790.0))
        .with_min_inner_size(LogicalSize::new(760.0, 560.0))
        .build(&events)
    else {
        return;
    };
    let photo = root.join("config/N90-FHD.jpg");
    let view = WebViewBuilder::new()
        .with_background_color((31, 30, 51, 255))
        .with_navigation_handler(move |url| permitted(&url, current.get()))
        .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
        .with_custom_protocol("start".into(), move |_, request| {
            let (mime, data) = match request.uri().path() {
                "/" => (
                    "text/html; charset=utf-8",
                    include_bytes!("setup.html").to_vec(),
                ),
                "/sky.jpg" => (
                    "image/jpeg",
                    match std::fs::read(&photo) {
                        Ok(bytes) => bytes,
                        Err(_) => Vec::new(),
                    },
                ),
                _ => ("text/plain", Vec::new()),
            };
            match Response::builder()
                .header("Content-Type", mime)
                .body(std::borrow::Cow::Owned(data))
            {
                Ok(response) => response,
                Err(_) => Response::new(std::borrow::Cow::Owned(Vec::new())),
            }
        })
        .with_url("start://localhost/")
        .with_initialization_script(
            r#"if (window === window.top && location.hostname === "127.0.0.1") {
                window.aetherisleSidebar = () => new Promise(resolve => {
                    window.restoreSidebar = resolve;
                    window.ipc.postMessage("sidebar-load");
                });
            }"#,
        )
        .with_ipc_handler(move |msg| {
            // ND-Astralan · 先检查 WebView2 报告的消息来源，再向窗口线程投递请求。
            #[cfg(windows)]
            if (msg.body() == "ready" || msg.body().starts_with(folder::PREFIX))
                && !ipc_picker.accept(msg.body(), &msg.uri().to_string(), ipc_port.get())
            {
                return;
            }
            let _sent = pages.send_event(UiEvent::Page(msg.body().to_owned()));
        });
    #[cfg(windows)]
    let view = {
        let loading = picker.clone();
        view.with_on_page_load_handler(move |event, _| {
            if matches!(event, wry::PageLoadEvent::Started) {
                loading.reset();
            }
        })
    };
    #[cfg(all(test, windows))]
    let view = if let Ok(port) = std::env::var("AETHERISLE_ATTACHMENT_TEST_PORT") {
        let Ok(port) = port.parse::<u16>() else {
            panic!("无效的本机测试端口")
        };
        view.with_initialization_script(&format!(
            "window.checkPort={port};\n{}",
            include_str!("../tests/desktop.attachments.js")
        ))
    } else {
        let Ok(port) = std::env::var("AETHERISLE_LIVE_TEST_PORT") else {
            panic!("缺少隔离模拟服务端口")
        };
        let Ok(port) = port.parse::<u16>() else {
            panic!("无效的模拟服务端口")
        };
        assert!(port != 0 && port != 8081);
        view.with_initialization_script(&format!(
            "window.checkPort={port};window.checkReopen={};\n{}",
            root.join("config/personal.json").is_file(),
            include_str!("../tests/desktop.live.js")
        ))
    };
    let view = match view.build(&window) {
        Ok(view) => view,
        Err(_) => {
            window.set_title("AetherIsle · 无法启动 WebView2，请打开同目录的 AetherIsle.exe");
            use tao::platform::run_return::EventLoopExtRunReturn;
            events.run_return(|event, _, flow| {
                *flow = if matches!(
                    event,
                    Event::WindowEvent {
                        event: WindowEvent::CloseRequested,
                        ..
                    }
                ) {
                    ControlFlow::Exit
                } else {
                    ControlFlow::Wait
                };
            });
            return;
        }
    };
    #[cfg(windows)]
    if !process::watch(&view, proxy.clone()) {
        window.set_title("AetherIsle · 无法监听页面故障");
    }
    let mut retries = limits::Reloads::default();
    let mut pipe = None;
    let mut starting = false;
    let mut failed = false;
    let mut draft = String::new();
    // ND-Astralan · 仅在有未落盘的输入时等待页面确认，不把附件拷贝到宿主。
    let mut pending_draft = false;
    let mut closing = None;
    let mut discard_warned = false;
    let location = root.join("config/reading.json");
    let mut reading = reading::Reading::load(&location);
    let sidebar_path = root.join("config/sidebar-v1.json");
    let initial_sidebar = sidebar::Sidebar::load(&sidebar_path);
    let mut sidebar = None;
    #[cfg(all(test, windows))]
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(90);
    #[cfg(all(test, windows))]
    let mut passed = false;
    use tao::platform::run_return::EventLoopExtRunReturn;
    events.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        if let Some(until) = closing {
            if std::time::Instant::now() >= until {
                closing = None;
                discard_warned = true;
                window.set_title("AetherIsle · 等待保存超时，再次关闭将放弃未保存的修改");
            } else {
                *flow = ControlFlow::WaitUntil(until);
            }
        }
        #[cfg(all(test, windows))]
        {
            *flow = ControlFlow::WaitUntil(deadline);
            if std::time::Instant::now() >= deadline {
                *flow = ControlFlow::Exit;
                return;
            }
						// 截图异步返回，测试页收到落盘回执后才能切换页面或退出。
						if let Event::UserEvent( UiEvent::PreviewFinished( result ) ) = &event {
							match result {
								Ok( () ) => {
									if let Err( error ) = view.evaluate_script( "window.previewSaved = true" ) {
										eprintln!( "无法通知测试页截图已保存 {error}" );
										*flow = ControlFlow::Exit;
									}
								}
								Err( error ) => {
									eprintln!( "桌面截图未保存 {error}" );
									*flow = ControlFlow::Exit;
								}
							}
							return;
						}
            if let Event::UserEvent(UiEvent::Page(msg)) = &event {
                if matches!(msg.as_str(), "dragEnter" | "dragOver" | "drop")
                    && std::env::var_os("AETHERISLE_ATTACHMENT_TEST_PORT").is_some()
                {
                    tests::drag_files(&view, &root, msg);
                    return;
                }
                if matches!(
                    msg.as_str(),
                    "preview-models"
                        | "preview-effort"
                        | "preview-mapping"
                        | "preview-drop"
                        | "preview-draft"
                        | "preview-profiles"
                        | "preview-setup"
                        | "preview-welcome"
                        | "preview-settings"
                        | "preview-chat"
												| "preview-workbench"
												| "preview-linked"
                ) {
										tests::preview( &view, root.join( format!( "{msg}.b64" ) ), proxy.clone() );
                    return;
                }
                if msg == "check-render" {
                    if let Some(pid) = faults::gpu_pid(&view) {
                        println!("独立测试窗口 GPU 进程 {pid}");
                    }
                    faults::simulate(&view, false);
                    return;
                }
                if let Some(result) = msg.strip_prefix("check:") {
                    println!("{result}");
                    passed = result == "ok";
                    *flow = ControlFlow::Exit;
                    return;
                }
                if matches!(msg.as_str(), "setup" | "ready") {
                    println!("{msg}");
                }
            }
        }
        let close_requested = matches!(
            &event,
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
        );
        #[cfg(all(test, windows))]
        let close_requested = close_requested
            || matches!(&event, Event::UserEvent(UiEvent::Page(msg)) if msg == "check-close");
        match event {
            _ if close_requested && pending_draft && !discard_warned && pipe.is_some() => {
                if closing.is_some() {
                    return;
                }
                window.set_title("AetherIsle · 正在保存草稿…");
                if view.evaluate_script("window.aetherisleBeforeClose()").is_err() {
                    discard_warned = true;
                    window.set_title("AetherIsle · 无法保存草稿，再次关闭将放弃未保存的修改");
                } else {
                    let until = std::time::Instant::now() + std::time::Duration::from_secs(8);
                    closing = Some(until);
                    *flow = ControlFlow::WaitUntil(until);
                }
            }
            _ if close_requested => *flow = ControlFlow::Exit,
            Event::UserEvent(UiEvent::Page(msg)) if port.get() == 0 => {
                // 首次启动也直接进入档案，模型连接交给桌面和浏览器共用的选择器。
                if !starting && (msg == "open" || (msg == "setup" && !failed)) {
                    starting = true;
                    failed = false;
                    serve(&root, proxy.clone());
                }
                let _shown = view.evaluate_script(&format!("showSetup({failed})"));
            }
            Event::UserEvent(UiEvent::Online(address, owner)) => {
                starting = false;
                pipe = Some(owner);
                port.set(address);
                if view
                    .load_url(&format!("http://127.0.0.1:{address}/"))
                    .is_err()
                {
                    window.set_title("AetherIsle · 无法打开本机页面，请重新打开窗口");
                }
            }
            Event::UserEvent(UiEvent::Stopped) => {
                #[cfg(windows)]
                picker.reset();
                starting = false;
                failed = true;
                if pipe.take().is_some() {
                    window.set_title("AetherIsle · 服务已停止，请重新打开窗口");
                } else {
                    let _show = view.evaluate_script("window.ipc.postMessage('setup')");
                }
            }
            Event::UserEvent(UiEvent::Page(msg)) => {
                #[cfg(windows)]
                if msg.starts_with(folder::PREFIX) {
                    if let Some(_) = &pipe
                        && let Err(error) = picker.handle(&msg, &view, &window, port.get())
                    {
                        window.set_title(&format!("AetherIsle · 无法返回文件夹选择结果：{error}"));
                    }
                    return;
                }
                if msg == "draft-pending" {
                    pending_draft = true;
                } else if msg == "draft-stored" {
                    pending_draft = false;
                    discard_warned = false;
                    if closing.is_none() {
                        window.set_title("AetherIsle");
                    }
                } else if (closing.is_some() || discard_warned) && msg == "close-ready" {
                    #[cfg(all(test, windows))]
                    {
                        passed = true;
                    }
                    *flow = ControlFlow::Exit;
                } else if msg == "close-blocked" {
                    closing = None;
                    discard_warned = true;
                    window.set_title("AetherIsle · 草稿未保存，再次关闭将放弃未保存的修改");
                } else if let Some(text) = msg.strip_prefix("draft:") {
                    draft = text.to_owned();
                } else if msg == "sidebar-load" {
                    let saved = serde_json::json!(sidebar.as_ref().or(initial_sidebar.as_ref()));
                    let _restored =
                        view.evaluate_script(&format!("window.restoreSidebar?.({saved})"));
                } else if let Some(text) = msg.strip_prefix("sidebar:") {
                    if let Some(next) = sidebar::Sidebar::parse(text) {
                        sidebar = Some(next);
                    }
                } else if let Some(text) = msg.strip_prefix("position:") {
                    reading.update(text);
                } else if msg == "ready" {
                    pending_draft = false;
                    closing = None;
                    discard_warned = false;
                    let text = serde_json::json!(draft);
                    let position = serde_json::json!(reading.position);
                    let _restored =
                        view.evaluate_script(&format!("window.restoreDraft({text},{position})"));
                    window.set_title("AetherIsle");
                    #[cfg(windows)]
                    if let Some(_) = &pipe
                        && let Err(error) = picker.enable(&view, port.get())
                    {
                        window.set_title(&format!("AetherIsle · 无法启用文件夹选择器：{error}"));
                    }
                }
            }
            Event::UserEvent(UiEvent::RendererExited) => {
                #[cfg(windows)]
                picker.reset();
                if retries.allow(std::time::Instant::now()) && view.reload().is_ok() {
                    window.set_title("AetherIsle · 恢复页面中…");
                } else {
                    window.set_title("AetherIsle · 页面恢复失败，请重新打开窗口");
                }
            }
            Event::UserEvent(UiEvent::BrowserExited) => {
                #[cfg(windows)]
                picker.reset();
                window.set_title("AetherIsle · WebView2 已退出，请重新打开窗口")
            }
            _ => {}
        }
    });
    if pipe.is_some() {
        reading.save(&location);
        if let Some(sidebar) = sidebar {
            sidebar.save(&sidebar_path, initial_sidebar.as_ref());
        }
    }
    drop(pipe);
    #[cfg(all(test, windows))]
    assert!(passed, "桌面入口验收未完成");
}

#[cfg(test)]
mod tests {
    use super::*;
    // 仅在隔离测试中读取三份固定样本。网页不能指定路径，鼠标和用户窗口不参与。
    #[cfg(windows)]
    pub(super) fn drag_files(view: &wry::WebView, root: &std::path::Path, phase: &str) {
        use webview2_com::{
            CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
            Microsoft::Web::WebView2::Win32::ICoreWebView2Controller4,
        };
        use windows_core::Interface;
        use wry::WebViewExtWindows;
        let Ok(controller) = view.controller().cast::<ICoreWebView2Controller4>() else {
            panic!("无法检查 WebView2 外部拖放开关")
        };
        let mut enabled = windows_core::BOOL::default();
        // SAFETY: 在窗口线程上读取该控件的开关，输出地址指向活跃的本地变量。
        if let Err(error) = unsafe { controller.AllowExternalDrop(&mut enabled) } {
            panic!("读取外部拖放开关失败 {error}");
        }
        assert!(enabled.as_bool(), "WebView2 禁止外部拖放");
        let files =
            ["config/N90-FHD.jpg", "项目进展.docx", "观测笔记.md"].map(|name| root.join(name));
        assert!(files.iter().all(|path| path.is_file()));
        let args = serde_json::json!({
            "type": phase, "x": 510, "y": 280,
            "data": { "files": files, "items": [], "dragOperationsMask": 1 }
        })
        .to_string();
        let method = CoTaskMemPWSTR::from("Input.dispatchDragEvent");
        let args = CoTaskMemPWSTR::from(args.as_str());
        let completed =
            CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|status, raw| {
                if let Err(error) = status {
                    eprintln!("控件拖放失败 {error} {raw}");
                }
                Ok(())
            }));
        // SAFETY: 与下方预览共用窗口线程，参数的所有者在调用返回前保持有效。
        if let Err(error) = unsafe {
            view.webview().CallDevToolsProtocolMethod(
                *method.as_ref().as_pcwstr(),
                *args.as_ref().as_pcwstr(),
                &completed,
            )
        } {
            panic!("发送控件拖放事件失败 {error}");
        }
    }

    // 仅截取从空目录运行的测试页面，不截取桌面或其他应用。
    #[cfg(windows)]
		pub(super) fn preview( view: &wry::WebView, path: PathBuf, proxy: EventLoopProxy< UiEvent > ) {
        use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR};
        use wry::WebViewExtWindows;
        let name = CoTaskMemPWSTR::from("Page.captureScreenshot");
        let args = CoTaskMemPWSTR::from(r#"{"format":"png","captureBeyondViewport":false}"#);
				let events = proxy.clone();
				let completed = CallDevToolsProtocolMethodCompletedHandler::create( Box::new( move |status, raw| {
					let result = match status {
						Err( error ) => Err( format!( "WebView2 返回错误 {error}" ) ),
						Ok( () ) => save_preview( &path, &raw ),
					};
					if events.send_event( UiEvent::PreviewFinished( result ) ).is_err() {
						eprintln!( "测试窗口已关闭，无法回传截图结果" );
					}
					Ok( () )
				} ) );
        // SAFETY: 调用发生在控件所属线程，参数在调用期间保持有效。
        let _capture = unsafe {
            view.webview().CallDevToolsProtocolMethod(
                *name.as_ref().as_pcwstr(),
                *args.as_ref().as_pcwstr(),
                &completed,
            )
        };
				if let Err( error ) = _capture {
					let result = Err( format!( "无法发起截图 {error}" ) );
					if proxy.send_event( UiEvent::PreviewFinished( result ) ).is_err() {
						eprintln!( "测试窗口已关闭，无法回传截图错误" );
					}
				}
    }
		#[cfg( windows )]
		fn save_preview( path: &Path, raw: &str ) -> Result< (), String > {
			let data = match serde_json::from_str::< serde_json::Value >( raw ) {
				Ok( data ) => data,
				Err( error ) => return Err( format!( "截图响应格式错误 {error}" ) ),
			};
			let Some( image ) = data["data"].as_str() else {
				return Err( String::from( "截图响应缺少图像" ) );
			};
			std::fs::write( path, image ).map_err( |error| format!( "{} 写入失败 {error}", path.display() ) )
		}
    #[cfg(windows)]
    #[test]
    #[ignore = "由 check-portable.cjs 创建空目录及本机模拟模型后运行"]
    fn desktop_attachments() {
        let Some(path) = std::env::var_os("AETHERISLE_DESKTOP_CHECK_DIR") else {
            panic!("缺少隔离测试目录")
        };
        let root = PathBuf::from(path);
        assert!(std::env::var_os("AETHERISLE_ATTACHMENT_TEST_PORT").is_some());
        assert!(root.is_absolute() && root.join("AetherIsle.exe").is_file());
        assert!(!root.join("profiles").exists() && !root.join("webview").exists());
        assert!(!root.join("config/personal.json").exists());
        assert_eq!(
            std::env::var_os("WEBVIEW2_USER_DATA_FOLDER"),
            Some(root.join("webview").into_os_string())
        );
        run(root);
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "仅使用新建的隔离目录和本机测试模型"]
    fn desktop_live() {
        let Some(path) = std::env::var_os("AETHERISLE_DESKTOP_CHECK_DIR") else {
            panic!("缺少测试目录")
        };
        let root = PathBuf::from(path);
        assert!(
            root.is_absolute()
                && root.join("AetherIsle.exe").is_file()
                && !root.join("config/personal.json").exists()
        );
        assert!(!root.join("profiles").exists() && !root.join("webview").exists());
        assert_eq!(
            std::env::var_os("WEBVIEW2_USER_DATA_FOLDER"),
            Some(root.join("webview").into_os_string())
        );
        run(root.clone());
        let saved = reading::Reading::load(&root.join("config/reading.json"));
        let position = serde_json::json!(saved.position);
        assert_eq!(position["y"], 320);
				let read_settings = |file: &str| {
					let Ok( bytes ) = std::fs::read( root.join( "config" ).join( file ) ) else {
						panic!( "无法读取设置文件 {file}" )
					};
					let Ok( config ) = serde_json::from_slice::< serde_json::Value >( &bytes ) else {
						panic!( "设置文件 {file} 格式错误" )
					};
					config
				};
				let config = read_settings( "personal.json" );
				assert!( config["session"].is_string() );
				assert_eq!( config["session"], position["id"] );
				// 发送快捷键保存在全局设置里，档案中的旧字段只供兼容。
				assert_eq!( read_settings( "interface.json" )["ctrl_enter"], true );
    }
    #[cfg(windows)]
    #[test]
    #[ignore = "仅在同一测试目录的 desktop_live 通过后启动"]
    fn desktop_reopen() {
        let Some(path) = std::env::var_os("AETHERISLE_DESKTOP_CHECK_DIR") else {
            panic!("缺少测试目录")
        };
        let root = PathBuf::from(path);
        assert!(
            root.is_absolute()
                && root.join("config/personal.json").is_file()
                && root.join("preview-setup.b64").is_file()
        );
        assert_eq!(
            std::env::var_os("WEBVIEW2_USER_DATA_FOLDER"),
            Some(root.join("webview").into_os_string())
        );
        run(root);
    }
    #[test]
    fn navigation_stays_with_our_server() {
        assert!(permitted("http://start.localhost/", 0));
        assert!(permitted("http://127.0.0.1:42313/#id", 42313));
        for invalid in [
            "http://start.localhost/",
            "http://127.0.0.1:423130/",
            "http://127.0.0.1:42313@other/",
            "https://example.com/",
            "http://127.0.0.1:42313/api/status",
        ] {
            assert!(!permitted(invalid, 42313));
        }
    }
}
