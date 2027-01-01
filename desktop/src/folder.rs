//! ND-Astralan · 仅向已就绪的本机主页面提供 Windows 文件夹选择器。
use std::cell::Cell;
use tao::{platform::windows::WindowExtWindows, window::Window};
use webview2_com::CoTaskMemPWSTR;
use windows::{
    Win32::{
        Foundation::{ERROR_CANCELLED, HWND},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
        UI::Shell::{
            FOS_DONTADDTORECENT, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR,
            FOS_NOTESTFILECREATE, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
            IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    },
    core::w,
};
use wry::WebView;

pub const PREFIX: &str = "pick-folder:";
type Selection = Result<Option<String>, String>;

// WebView2 回调和窗口事件之间可能发生刷新。只有当前文档发过 ready，才能安装函数。
#[derive(Clone, Copy, Default)]
enum Phase {
    #[default]
    Loading,
    Ready,
    Enabled,
}

#[derive(Default)]
pub struct Picker {
    page: Cell<u64>,
    phase: Cell<Phase>,
}

fn main_page(url: &str, port: u16) -> bool {
    port != 0 && crate::permitted(url, port)
}

// 只接受 crypto.randomUUID() 的 UUID v4，消息里没有路径或命令参数。
fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, byte)| match i {
            8 | 13 | 18 | 23 => byte == b'-',
            14 => byte == b'4',
            19 => matches!(byte, b'8' | b'9' | b'a' | b'b'),
            _ => byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'),
        })
}

impl Picker {
    // 新文档即使复用同一端口，也不能接收旧页面尚未完成的选择。
    pub fn reset(&self) {
        self.phase.set(Phase::Loading);
        self.page.set(self.page.get().wrapping_add(1));
    }

    pub fn accept(&self, message: &str, source: &str, port: u16) -> bool {
        if !main_page(source, port) {
            return false;
        }
        if message == "ready" {
            if matches!(self.phase.get(), Phase::Loading) {
                self.phase.set(Phase::Ready);
            }
            return true;
        }
        matches!(self.request(message), Some(_))
    }

    fn request<'a>(&self, message: &'a str) -> Option<&'a str> {
        let Some(body) = message.strip_prefix(PREFIX) else {
            return None;
        };
        let Some((page, id)) = body.split_once(':') else {
            return None;
        };
        if matches!(self.phase.get(), Phase::Enabled)
            && page == self.page.get().to_string()
            && valid_id(id)
        {
            return Some(id);
        }
        None
    }

    pub fn enable(&self, view: &WebView, port: u16) -> wry::Result<()> {
        if !matches!(self.phase.get(), Phase::Ready) {
            return Ok(());
        }
        match view.url() {
            Ok(url) if main_page(&url, port) => {}
            Ok(_) => return Ok(()),
            Err(error) => return Err(error),
        }
        if let Err(error) = view.evaluate_script(&self.install_script(port)) {
            return Err(error);
        }
        self.phase.set(Phase::Enabled);
        Ok(())
    }

    fn install_script(&self, port: u16) -> String {
        format!(
            r##"if (window === window.top && location.href.split("#", 1)[0] === "http://127.0.0.1:{port}/") {{
                window.aetherislePickFolder = requestId => {{
                    if (typeof requestId === "string" && requestId.length === 36) {{
                        window.ipc.postMessage("{PREFIX}{page}:" + requestId);
                    }}
                }};
            }}"##,
            page = self.page.get()
        )
    }

    pub fn handle(
        &self,
        message: &str,
        view: &WebView,
        window: &Window,
        port: u16,
    ) -> wry::Result<()> {
        let Some(id) = self.request(message) else {
            return Ok(());
        };
        match view.url() {
            Ok(url) if main_page(&url, port) => {}
            Ok(_) => return Ok(()),
            Err(error) => return Err(error),
        }
        // 在窗口事件循环中进入模态对话框，避免在 WebView2 的 IPC 回调中重入。
        let page = self.page.get();
        let selection = pick(window);
        if self.page.get() != page {
            return Ok(());
        }
        match view.url() {
            Ok(url) if main_page(&url, port) => view.evaluate_script(&reply(port, id, selection)),
            Ok(_) => Ok(()),
            Err(error) => Err(error),
        }
    }
}

fn reply(port: u16, id: &str, selection: Selection) -> String {
    let (path, error) = match selection {
        Ok(path) => (path, None),
        Err(error) => (None, Some(error)),
    };
    // 三个参数各自编码为 JSON 值，保留中文、反斜杠和引号，不拼接原始路径。
    let id = serde_json::Value::from(id);
    let path = serde_json::Value::from(path);
    let error = serde_json::Value::from(error);
    format!(
        r##"if (window === window.top && location.href.split("#", 1)[0] === "http://127.0.0.1:{port}/" && typeof window.aetherislePickFolder === "function") {{
            window.aetherisleFolderPicked?.({id},{path},{error});
        }}"##
    )
}

// Tao / Wry 已在窗口线程初始化 STA。创建和配置对话框时不显示窗口。
fn create_dialog() -> Result<IFileOpenDialog, String> {
    // SAFETY: 在已初始化 COM 的线程上创建系统对话框，接口和标题在调用时有效。
    unsafe {
        let dialog: IFileOpenDialog =
            match CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER) {
                Ok(dialog) => dialog,
                Err(error) => return Err(format!("创建文件夹对话框失败：{error}")),
            };
        let defaults = match dialog.GetOptions() {
            Ok(options) => options,
            Err(error) => return Err(format!("读取文件夹对话框选项失败：{error}")),
        };
        // 由系统验证已有目录，不试写、不加入最近使用记录、不改变进程工作目录。
        let options = defaults
            | FOS_PICKFOLDERS
            | FOS_FORCEFILESYSTEM
            | FOS_PATHMUSTEXIST
            | FOS_FILEMUSTEXIST
            | FOS_NOCHANGEDIR
            | FOS_NOTESTFILECREATE
            | FOS_DONTADDTORECENT;
        if let Err(error) = dialog.SetOptions(options) {
            return Err(format!("设置文件夹对话框选项失败：{error}"));
        }
        if let Err(error) = dialog.SetTitle(w!("选择已有文件夹")) {
            return Err(format!("设置文件夹对话框标题失败：{error}"));
        }
        Ok(dialog)
    }
}

fn pick(window: &Window) -> Selection {
    let dialog = match create_dialog() {
        Ok(dialog) => dialog,
        Err(error) => return Err(error),
    };
    let owner = HWND(window.hwnd() as *mut _);
    // SAFETY: 父窗口在 Show 返回前保持有效。结果及其路径都在当前线程读取并释放。
    unsafe {
        match dialog.Show(Some(owner)) {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_CANCELLED.to_hresult() => return Ok(None),
            Err(error) => return Err(format!("显示文件夹对话框失败：{error}")),
        }
        let item = match dialog.GetResult() {
            Ok(item) => item,
            Err(error) => return Err(format!("获取所选文件夹失败：{error}")),
        };
        // 接管系统分配的字符串，所有返回分支都由守卫释放。拒绝有损路径转换。
        let name = match item.GetDisplayName(SIGDN_FILESYSPATH) {
            Ok(raw) if !raw.is_null() => CoTaskMemPWSTR::from(raw),
            Ok(_) => return Err("系统未返回文件夹路径".into()),
            Err(error) => return Err(format!("获取文件夹路径失败：{error}")),
        };
        match name.as_ref().as_pcwstr().to_string() {
            Ok(path) if !path.is_empty() => Ok(Some(path)),
            Ok(_) => Err("系统返回了空文件夹路径".into()),
            Err(error) => Err(format!("文件夹路径编码无效：{error}")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "7081bd0a-f01f-46dc-a690-e3f340e0ad46";
    const ROOT: &str = "http://127.0.0.1:43123/";

    #[test]
    fn only_the_ready_main_document_can_pick() {
        let picker = Picker::default();
        let message = format!("{PREFIX}0:{ID}");
        assert!(picker.accept("ready", ROOT, 43123));
        assert!(!picker.accept(&message, ROOT, 43123));
        picker.phase.set(Phase::Enabled);
        assert!(picker.accept(&message, &format!("{ROOT}#work"), 43123));
        for source in [
            "http://start.localhost/",
            "https://example.com/",
            "http://127.0.0.1:43124/",
            "http://127.0.0.1:43123/api/status",
            "http://127.0.0.1:43123/?from=outside",
        ] {
            assert!(!picker.accept("ready", source, 43123));
            assert!(!picker.accept(&message, source, 43123));
        }
        assert!(!picker.accept("ready", "http://start.localhost/", 0));
        assert!(!valid_id(&ID.replace("-46dc", "-16dc")));
        assert!(!valid_id(&ID.replace("-a690", "-f690")));
        assert!(!valid_id(&ID.replace('d', "'")));
        assert!(!picker.accept(&format!("{message}:extra"), ROOT, 43123));
        picker.reset();
        assert!(matches!(picker.phase.get(), Phase::Loading));
        assert!(picker.accept("ready", ROOT, 43123));
        assert!(matches!(picker.phase.get(), Phase::Ready));
        picker.reset();
        assert!(matches!(picker.phase.get(), Phase::Loading));
        assert!(picker.accept("ready", ROOT, 43123));
        picker.phase.set(Phase::Enabled);
        assert!(!picker.accept(&message, ROOT, 43123));
    }

    #[test]
    fn replies_preserve_paths_cancellation_and_errors() {
        let sample = "\\\\服务器\\观测 🌌\\O'Neil\\\"引号\"\n";
        for (result, path, error) in [
            (Ok(Some(sample.to_owned())), Some(sample), None),
            (Ok(None), None, None),
            (Err("失败\n详情".to_owned()), None, Some("失败\n详情")),
        ] {
            let script = reply(43123, ID, result);
            let Some((_, tail)) = script.split_once("window.aetherisleFolderPicked?.(") else {
                panic!("缺少文件夹选择回调")
            };
            let Some((args, _)) = tail.rsplit_once(");") else {
                panic!("缺少回调参数")
            };
            let parsed = serde_json::from_str::<(String, Option<String>, Option<String>)>(
                &format!("[{args}]"),
            );
            let Ok((actual_id, actual_path, actual_error)) = parsed else {
                panic!("回调不是有效 JSON")
            };
            assert_eq!(actual_id, ID);
            assert_eq!(actual_path.as_deref(), path);
            assert_eq!(actual_error.as_deref(), error);
        }
    }

    #[test]
    fn configures_native_dialog_without_showing_it() {
        use windows::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize,
        };
        // SAFETY: 测试线程独立初始化 STA，释放对话框后配对结束，不调用 Show。
        unsafe {
            if let Err(error) = CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok() {
                panic!("初始化测试 COM 线程失败：{error}");
            }
            let options = match create_dialog() {
                Ok(dialog) => dialog.GetOptions(),
                Err(error) => {
                    CoUninitialize();
                    panic!("{error}");
                }
            };
            CoUninitialize();
            let Ok(options) = options else {
                panic!("未能读取对话框选项")
            };
            let required = FOS_PICKFOLDERS
                | FOS_FORCEFILESYSTEM
                | FOS_PATHMUSTEXIST
                | FOS_FILEMUSTEXIST
                | FOS_NOCHANGEDIR
                | FOS_NOTESTFILECREATE
                | FOS_DONTADDTORECENT;
            assert_eq!(options & required, required);
        }
    }
}
