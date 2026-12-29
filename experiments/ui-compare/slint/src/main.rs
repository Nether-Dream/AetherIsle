//! ND-Astralan · B 组用 Slint 自己的窗口与软件渲染器。静置时不运行轮询。
#![windows_subsystem = "windows"]
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::{
    cell::RefCell,
    rc::Rc,
    time::{Duration, Instant},
};

slint::slint! {
    export { Prototype } from "ui.slint";
}

struct Playback {
    timer: Timer,
    probe: RefCell<demo::Probe>,
    frames: Vec<String>,
    prefs: RefCell<demo::Settings>,
    session: RefCell<Option<String>>,
    save_timer: Timer,
    writable: bool,
    path: std::path::PathBuf,
}

fn play(ui: &Prototype, demo_state: &Rc<Playback>, mode: i32, question: SharedString) {
    demo_state.timer.stop();
    ui.set_running(false);
    if mode == -1 {
        ui.set_status("已暂停　·　点击侧栏重新回放".into());
        return;
    }
    if ui.get_mode() == 1 && !ui.get_bench() {
        remember(ui, demo_state);
    }
    ui.set_options(false);
    ui.set_mode(mode);
    ui.set_status("离线样本　 /　N90".into());
    if mode == 1 {
        let offset = demo_state.prefs.borrow().offset;
        ui.set_scroll_y(-(offset as f32));
        if !ui.get_bench() {
            ui.set_status("500 条样本　·　手动滚动".into());
            return;
        }
    }
    if mode == 0 {
        ui.set_transcript(SharedString::new());
        *demo_state.session.borrow_mut() = None;
        ui.set_status("本机模型　/　新会话".into());
        return;
    }
    ui.set_question(if question.trim().is_empty() {
        "这片星云里有什么？".into()
    } else {
        question
    });
    ui.set_answer(SharedString::new());
    if mode == 3 {
        if let Some(s) = demo_state.frames.last() {
            ui.set_answer(s.into());
        }
        return;
    }
    ui.set_running(true);
    let weak = ui.as_weak();
    let state = Rc::downgrade(demo_state);
    let mut tick = 0;
    let mut last = Instant::now();
    let mut gap = 0;
    demo_state.timer.start(
        TimerMode::Repeated,
        Duration::from_millis(demo::INTERVAL_MS),
        move || {
            let (Some(ui), Some(state)) = (weak.upgrade(), state.upgrade()) else {
                return;
            };
            let now = Instant::now();
            gap = gap.max(now.duration_since(last).as_millis());
            last = now;
            tick += 1;
            let label = if mode == 1 {
                ui.invoke_position_at(tick as f32 / demo::TICKS as f32);
                "500 条　·　滚动 "
            } else {
                ui.set_answer(state.frames[tick - 1].as_str().into());
                "流式回放　·　"
            };
            if tick < demo::TICKS {
                ui.set_status(format!("{label}{tick}%").into());
                return;
            }
            state.timer.stop();
            ui.set_running(false);
            ui.set_status(format!("{label}100%　/　最长间隔 {gap} ms").into());
            if !ui.get_bench() {
                return;
            }
            if mode == 1 {
                state.probe.borrow_mut().mark(&format!("stream {gap}"));
                play(&ui, &state, 2, SharedString::new());
            } else {
                state.probe.borrow_mut().mark(&format!("done {gap}"));
                Timer::single_shot(Duration::from_millis(300), || {
                    if let Err(_closed) = slint::quit_event_loop() {}
                });
            }
        },
    );
}

fn save(ui: &Prototype, state: &Playback) {
    if state.writable && !ui.get_bench() {
        ui.set_save_error(state.prefs.borrow().save(&state.path).is_err());
    }
}
fn remember(ui: &Prototype, state: &Playback) {
    if ui.get_remember() && ui.get_mode() == 1 && !ui.get_bench() {
        state.prefs.borrow_mut().offset = (-ui.get_scroll_y()).round() as u32;
    }
}

// winit 在不同 DPI 的显示器之间移动时，缩放通知和尺寸通知可能分开到达。
// 停止拖动后按当前物理客户区重算逻辑尺寸，只补画一次，不常驻高频定时器。
fn install_repaint(ui: &Prototype) {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
    let weak = ui.as_weak();
    let settle = Timer::default();
    ui.window().on_winit_window_event(move |_, event| {
        if matches!(
            event,
            WindowEvent::Moved(_)
                | WindowEvent::Resized(_)
                | WindowEvent::ScaleFactorChanged { .. }
        ) {
            let weak = weak.clone();
            settle.start(
                TimerMode::SingleShot,
                Duration::from_millis(120),
                move || {
                    let Some(ui) = weak.upgrade() else {
                        return;
                    };
                    let w = ui.window();
                    let length = w.size();
                    if length.width == 0 || length.height == 0 {
                        return;
                    }
                    let size = length.to_logical(w.scale_factor());
                    let _resize =
                        w.try_dispatch_event(slint::platform::WindowEvent::Resized { size });
                    ui.set_repaint(!ui.get_repaint());
                    w.request_redraw();
                },
            );
        }
        EventResult::Propagate
    });
}
// 控件回调和模型请求共用同一路径。测试传入独立目录，不触碰个人数据。
fn bind(ui: &Prototype, probe: demo::Probe, root: std::path::PathBuf) -> Rc<Playback> {
    let rows: Vec<SharedString> = demo::lines().into_iter().map(SharedString::from).collect();
    ui.set_history(ModelRc::new(VecModel::from(rows)));
    ui.set_bench(probe.bench);
    let path = root.join("ui-B.json");
    let (prefs, writable) = match demo::Settings::load(&path) {
        Ok(s) if !probe.bench => (s, true),
        Ok(_) => (demo::Settings::default(), false),
        Err(_) => (demo::Settings::default(), false),
    };
    ui.set_use_photo(prefs.photo);
    ui.set_remember(prefs.remember);
    ui.set_port(i32::from(prefs.port));
    ui.set_save_error(!writable && !probe.bench);
    let shared = Rc::new(Playback {
        path,
        writable,
        prefs: RefCell::new(prefs),
        session: RefCell::new(None),
        save_timer: Timer::default(),
        timer: Timer::default(),
        probe: RefCell::new(probe),
        frames: demo::frames(),
    });
    let state = Rc::clone(&shared);
    let weak = ui.as_weak();
    ui.on_select_mode(move |mode, text| {
        if let Some(ui) = weak.upgrade() {
            if !ui.get_bench() && !ui.get_busy() {
                play(&ui, &state, mode, text);
            }
        }
    });
    let state = shared.clone();
    let weak = ui.as_weak();
    ui.on_save(move || {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        let port = ui.get_port() as u16;
        if state.prefs.borrow().port != port {
            ui.set_check_result("尚未检测".into());
            play(&ui, &state, 0, SharedString::new());
            ui.set_options(true);
        }
        let mut p = state.prefs.borrow_mut();
        p.photo = ui.get_use_photo();
        p.remember = ui.get_remember();
        p.port = port;
        p.normalize();
        drop(p);
        save(&ui, &state);
    });
    let state = shared.clone();
    let weak = ui.as_weak();
    ui.on_record(move |pos| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        if ui.get_bench() || !ui.get_remember() {
            return;
        }
        state.prefs.borrow_mut().offset = pos.round() as u32;
        let owner = Rc::downgrade(&state);
        let weak = weak.clone();
        state.save_timer.start(
            TimerMode::SingleShot,
            Duration::from_millis(300),
            move || {
                if let (Some(ui), Some(state)) = (weak.upgrade(), owner.upgrade()) {
                    save(&ui, &state);
                }
            },
        );
    });
    let state = shared.clone();
    let weak = ui.as_weak();
    ui.on_ask(move |action, body| {
        let Some(ui) = weak.upgrade() else {
            return;
        };
        if ui.get_busy() || ui.get_bench() || (action == 0 && body.trim().is_empty()) {
            return;
        }
        remember(&ui, &state);
        let request = demo::Request {
            variant: "B",
            port: ui.get_port() as u16,
            action: match action {
                1 => demo::Action::Latest,
                2 => demo::Action::Detect,
                _ => demo::Action::Send(body.to_string()),
            },
            session: state.session.borrow().clone(),
        };
        ui.set_busy(true);
        ui.set_running(false);
        if action == 2 {
            ui.set_check_result("正在检测…".into());
        } else {
            ui.set_options(false);
            ui.set_status(if action == 1 {
                "读取本机会话…".into()
            } else {
                "正在等待本机模型…".into()
            });
        }
        let (sender, receiver) = std::sync::mpsc::channel();
        let folder = root.clone();
        std::thread::spawn(move || {
            let _sent = sender.send(request.run(&folder));
        });
        let owner = Rc::downgrade(&state);
        let weak = weak.clone();
        state
            .timer
            .start(TimerMode::Repeated, Duration::from_millis(60), move || {
                let (Some(ui), Some(state)) = (weak.upgrade(), owner.upgrade()) else {
                    return;
                };
                let result = match receiver.try_recv() {
                    Ok(r) => r,
                    Err(std::sync::mpsc::TryRecvError::Empty) => return,
                    Err(_) => Err("对话中断".to_string()),
                };
                state.timer.stop();
                ui.set_busy(false);
                match result {
                    Ok(demo::Reply::Model { name }) => ui.set_check_result(name.into()),
                    Ok(demo::Reply::History { session, text }) => {
                        *state.session.borrow_mut() = Some(session);
                        ui.set_transcript(text.into());
                        ui.set_mode(4);
                        ui.set_status("已恢复最近会话".into());
                    }
                    Ok(demo::Reply::Turn { session, text }) => {
                        *state.session.borrow_mut() = Some(session);
                        ui.set_transcript(
                            format!("{}你　{}\n\n星澜　{}\n\n", ui.get_transcript(), body, text)
                                .into(),
                        );
                        ui.set_mode(4);
                        ui.set_input(SharedString::new());
                        ui.set_status("已保存至本机会话".into());
                    }
                    Err(e) if action == 2 => ui.set_check_result(e.into()),
                    Err(e) => ui.set_status(e.into()),
                }
            });
    });
    shared
}

fn main() {
    let mut probe = demo::Probe::start();
    let ui = match Prototype::new() {
        Ok(v) => v,
        Err(_) => {
            probe.mark("window-error");
            std::process::exit(2);
        }
    };
    match slint::Image::load_from_path(&demo::asset()) {
        Ok(image) => ui.set_photo(image),
        Err(_) => {
            probe.mark("image-error");
            std::process::exit(3);
        }
    }
    let shared = bind(&ui, probe, demo::folder());
    install_repaint(&ui);
    if let Err(_error) = ui.show() {
        shared.probe.borrow_mut().mark("show-error");
        std::process::exit(4);
    }
    if ui.get_bench() {
        let weak = ui.as_weak();
        let state = Rc::clone(&shared);
        // 近似启动时间，记录窗口显示后首个 32 毫秒定时回调，并非显示器首帧。
        Timer::single_shot(Duration::from_millis(32), move || {
            state.probe.borrow_mut().mark("ready");
            Timer::single_shot(Duration::from_millis(demo::IDLE_MS), move || {
                if let Some(ui) = weak.upgrade() {
                    state.probe.borrow_mut().mark("scroll");
                    play(&ui, &state, 1, SharedString::new());
                }
            });
        });
    }
    if let Err(_error) = slint::run_event_loop() {
        shared.probe.borrow_mut().mark("loop-error");
        std::process::exit(5);
    }
    if !ui.get_bench() {
        remember(&ui, &shared);
        save(&ui, &shared);
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use slint::winit_030::{
        SlintEvent,
        winit::{event_loop::EventLoop, platform::windows::EventLoopBuilderExtWindows},
    };

    fn setup() {
        let mut builder = EventLoop::<SlintEvent>::with_user_event();
        builder.with_any_thread(true);
        assert!(
            slint::BackendSelector::new()
                .with_winit_event_loop_builder(builder)
                .select()
                .is_ok()
        );
    }
    #[test]
    fn controls_without_display() {
        setup();
        let Ok(ui) = Prototype::new() else {
            panic!("创建组件失败");
        };
        let root = std::env::temp_dir().join(format!(
            "aetherisle-ui-test-{}-{}",
            std::process::id(),
            match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                Ok(t) => t.as_nanos(),
                Err(_) => 0,
            }
        ));
        assert!(std::fs::create_dir(&root).is_ok());
        let state = bind(&ui, demo::Probe::start(), root.clone());
        ui.invoke_select_mode(1, SharedString::new());
        assert!(!ui.get_running());
        ui.set_scroll_y(-4579.);
        ui.invoke_record(4579.);
        ui.invoke_select_mode(0, SharedString::new());
        ui.set_use_photo(false);
        ui.invoke_save();
        assert!(!ui.get_save_error());
        let Ok(restored) = Prototype::new() else {
            panic!("重新创建组件失败");
        };
        let _restored_state = bind(&restored, demo::Probe::start(), root);
        assert!(!restored.get_use_photo());
        restored.invoke_select_mode(1, SharedString::new());
        assert_eq!(restored.get_scroll_y(), -4579.);
        restored.set_remember(false);
        restored.invoke_save();
        restored.invoke_select_mode(0, SharedString::new());
        restored.invoke_select_mode(1, SharedString::new());
        assert_eq!(restored.get_scroll_y(), 0.);
        // 隔离目录里没有 CLI，发送失败要能继续修改原问题。
        ui.set_input("草稿不能丢".into());
        ui.invoke_ask(0, ui.get_input());
        assert!(ui.get_busy());
        let start = Instant::now();
        while ui.get_busy() && start.elapsed() < Duration::from_secs(4) {
            std::thread::sleep(Duration::from_millis(30));
            slint::platform::update_timers_and_animations();
        }
        assert!(!ui.get_busy());
        assert_eq!(ui.get_input().as_str(), "草稿不能丢");
        assert!(ui.get_status().contains("aetherisle-chat.exe"));
        assert!(state.session.borrow().is_none());
    }

    #[test]
    #[ignore = "需要隔离的 AETHERISLE_CHECK_DIR 和本机单模型服务"]
    fn live_controls() {
        setup();
        let Some(dir) = std::env::var_os("AETHERISLE_CHECK_DIR") else {
            panic!("缺少测试目录");
        };
        let root = std::path::PathBuf::from(dir);
        assert!(!root.join("ui-B.json").exists() && !root.join("chats/B-8081").exists());
        let Ok(ui) = Prototype::new() else {
            panic!("初始化失败");
        };
        let state = bind(&ui, demo::Probe::start(), root.clone());
        ui.set_options(true);
        ui.set_use_photo(false);
        ui.invoke_save();
        let wait = |view: &Prototype| {
            let start = Instant::now();
            while view.get_busy() && start.elapsed() < Duration::from_secs(80) {
                std::thread::sleep(Duration::from_millis(30));
                slint::platform::update_timers_and_animations();
            }
            assert!(!view.get_busy());
        };
        ui.invoke_ask(2, SharedString::new());
        wait(&ui);
        println!("model={}", ui.get_check_result());
        assert!(!ui.get_check_result().contains("失败") && ui.get_check_result() != "尚未检测");
        ui.set_input("只回复这四个字：星空相见".into());
        ui.invoke_ask(0, ui.get_input());
        wait(&ui);
        assert!(ui.get_input().is_empty() && ui.get_transcript().contains("星澜"));
        let Ok(reopened) = Prototype::new() else {
            panic!("重开失败");
        };
        let second = bind(&reopened, demo::Probe::start(), root);
        assert!(!reopened.get_use_photo());
        reopened.invoke_ask(1, SharedString::new());
        wait(&reopened);
        assert!(second.session.borrow().is_some());
        assert_eq!(*state.session.borrow(), *second.session.borrow());
        assert_eq!(reopened.get_transcript(), ui.get_transcript());
    }
}
