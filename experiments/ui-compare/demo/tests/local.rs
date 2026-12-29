//! ND-Astralan · 显式指定目录才连接本机测试服务。无真实用户数据。
use demo::{Action, Reply, Request, Settings};
#[test]
#[ignore = "手动测试，需在 AETHERISLE_CHECK_DIR 下放置 aetherisle-chat.exe，且 8081 有本机单模型服务"]
fn local_roundtrip() {
    let Some(dir) = std::env::var_os("AETHERISLE_CHECK_DIR") else {
        panic!("缺少测试目录");
    };
    let path = std::path::PathBuf::from(dir);
    let cfg = path.join("test.json");
    let mut settings = Settings {
        offset: 8071,
        ..Settings::default()
    };
    assert!(!cfg.exists());
    assert!(settings.save(&cfg).is_ok());
    assert_eq!(Settings::load(&cfg), Ok(settings.clone()));
    settings.photo = false;
    assert!(settings.save(&cfg).is_ok());
    assert_eq!(Settings::load(&cfg), Ok(settings.clone()));
    let run = |action, session| {
        let req = Request {
            variant: "isolated",
            port: settings.port,
            action,
            session,
        };
        match req.run(&path) {
            Ok(result) => result,
            Err(e) => panic!("{e}"),
        }
    };
    let Reply::Model { name } = run(Action::Detect, None) else {
        panic!("模型探测失败");
    };
    println!("model={name}");
    let Reply::Turn { session, text } = run(Action::Send("请只回复四字：星桥七号".into()), None)
    else {
        panic!("无首轮回答");
    };
    println!("turn1={text}");
    let Reply::History {
        session: id,
        text: history,
    } = run(Action::Latest, None)
    else {
        panic!("重开失败");
    };
    assert_eq!(id, session);
    assert!(history.contains(&text));
    let Reply::Turn {
        session: id2,
        text: answer,
    } = run(
        Action::Send("请复述上一轮你的回答，仅四字".into()),
        Some(id),
    )
    else {
        panic!("无法续聊");
    };
    assert_eq!(id2, session);
    println!("turn2={answer}");
    let Reply::History {
        session: last,
        text: all,
    } = run(Action::Latest, None)
    else {
        panic!("重开失败");
    };
    assert_eq!(last, session);
    assert!(
        all.starts_with(&history)
            && all.contains("请复述上一轮")
            && all.ends_with(&format!("{answer}\n\n"))
    );
    let fail = Request {
        variant: "isolated",
        port: 0,
        action: Action::Detect,
        session: None,
    };
    assert!(fail.run(&path).is_err());
}
