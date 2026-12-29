//! ND-Astralan · WebView2 进程通知。回调里只投递消息，避免重入浏览器。
use crate::UiEvent;
use tao::event_loop::EventLoopProxy;
use webview2_com::{Microsoft::Web::WebView2::Win32::*, ProcessFailedEventHandler};
use wry::{WebView, WebViewExtWindows};

pub fn watch(view: &WebView, events: EventLoopProxy<UiEvent>) -> bool {
    let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        let Some(args) = args else { return Ok(()) };
        let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
        // SAFETY: 当前回调持有有效的事件对象，输出参数指向本地变量。
        if let Err(error) = unsafe { args.ProcessFailedKind(&mut kind) } {
            return Err(error);
        }
        let event = match kind {
            COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED => UiEvent::RendererExited,
            COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED => UiEvent::BrowserExited,
            // GPU 子进程由 WebView2 自行重建。短暂卡顿、GPU 退出都不刷新页面。
            #[cfg(test)]
            COREWEBVIEW2_PROCESS_FAILED_KIND_GPU_PROCESS_EXITED => UiEvent::GpuExited,
            _ => return Ok(()),
        };
        let _sent = events.send_event(event);
        Ok(())
    }));
    let mut token = 0;
    // SAFETY: 在创建窗口的线程注册。处理器只保留事件发送端，生命周期随控件结束。
    unsafe {
        view.webview()
            .add_ProcessFailed(&handler, &mut token)
            .is_ok()
    }
}
