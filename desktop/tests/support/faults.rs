//! ND-Astralan · 只编入测试的独立 WebView2 故障模拟。
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use wry::{WebView, WebViewExtWindows};
// 只在故障测试中读取本窗口所属的 WebView2 进程组，避免查询系统 GPU 性能计数器。
pub fn gpu_pid(view: &WebView) -> Option<i32> {
    use windows_core::Interface;
    let Ok(environment) = view.environment().cast::<ICoreWebView2Environment8>() else {
        return None;
    };
    // SAFETY: UI 线程中读取同一环境的进程快照，输出位置均为有效的本地变量。
    unsafe {
        let Ok(list) = environment.GetProcessInfos() else {
            return None;
        };
        let mut count = 0;
        if list.Count(&mut count).is_err() {
            return None;
        }
        for index in 0..count {
            let Ok(info) = list.GetValueAtIndex(index) else {
                continue;
            };
            let mut kind = COREWEBVIEW2_PROCESS_KIND::default();
            let mut pid = 0;
            if info.Kind(&mut kind).is_ok()
                && kind == COREWEBVIEW2_PROCESS_KIND_GPU
                && info.ProcessId(&mut pid).is_ok()
                && pid > 0
            {
                return Some(pid);
            }
        }
    }
    None
}

// 只编进测试程序。仅向本测试控件发送开发者工具命令，不访问系统驱动。
pub fn simulate(view: &WebView, gpu: bool) {
    use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR};
    let method = CoTaskMemPWSTR::from(if gpu {
        "Browser.crashGpuProcess"
    } else {
        "Page.crash"
    });
    let params = CoTaskMemPWSTR::from("{}");
    // 目标进程退出时命令回调可能失败。以独立的 ProcessFailed 事件、PID 及页面内容验收。
    let callback =
        CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, _| {
            if let Err(e) = result {
                println!("故障注入命令回调 gpu={gpu} {e}");
            }
            Ok(())
        }));
    // SAFETY: 两个 UTF-16 字符串覆盖本次调用，异步处理器不借用任何栈数据。
    let result = unsafe {
        view.webview().CallDevToolsProtocolMethod(
            *method.as_ref().as_pcwstr(),
            *params.as_ref().as_pcwstr(),
            &callback,
        )
    };
    assert!(result.is_ok(), "未能启动进程恢复测试");
}
