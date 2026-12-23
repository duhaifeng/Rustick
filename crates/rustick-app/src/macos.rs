use std::ffi::CString;
use std::sync::OnceLock;

use eframe::egui::{self, ViewportCommand};
use objc2::encode::Encode;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::sel;
use objc2_app_kit::{
    NSApplication, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::MainThreadMarker;

static CTX: OnceLock<egui::Context> = OnceLock::new();

/// 管理器窗口标题固定为 Rustick；便签窗口是「Rustick — 标题」。
pub fn is_manager_window(title: &str) -> bool {
    title == "Rustick"
}

/// 安装 Dock 点击恢复，并在每帧同步窗口行为。
pub fn install(ctx: &egui::Context) {
    let _ = CTX.set(ctx.clone());
    install_handlers();
}

pub fn sync(ctx: &egui::Context) {
    install(ctx);
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    // AppKit 窗口列表：管理器可最小化进应用图标；便签/设置不单独占 Dock。
    let app = NSApplication::sharedApplication(mtm);
    for window in app.windows().iter() {
        if is_manager_window(&window.title().to_string()) {
            continue;
        }
        configure_child_window(&window);
    }
}

fn hide_manager(ctx: &egui::Context) {
    ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
    ctx.send_viewport_cmd(ViewportCommand::Visible(false));
    ctx.request_repaint();
}

fn restore_manager() {
    if let Some(ctx) = CTX.get() {
        ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(ViewportCommand::Focus);
        ctx.request_repaint();
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    #[allow(deprecated)]
    app.activateIgnoringOtherApps(true);
    for window in app.windows().iter() {
        if !is_manager_window(&window.title().to_string()) {
            continue;
        }
        if window.isMiniaturized() {
            unsafe { window.deminiaturize(None) };
        }
        window.makeKeyAndOrderFront(None);
        break;
    }
}

fn configure_child_window(window: &NSWindow) {
    unsafe {
        let mut behavior = window.collectionBehavior();
        behavior.insert(NSWindowCollectionBehavior::Transient);
        behavior.insert(NSWindowCollectionBehavior::IgnoresCycle);
        window.setCollectionBehavior(behavior);
        window.setExcludedFromWindowsMenu(true);
    }
    let mut mask = window.styleMask();
    if mask.contains(NSWindowStyleMask::Miniaturizable) {
        mask.remove(NSWindowStyleMask::Miniaturizable);
        window.setStyleMask(mask);
    }
    if window.isMiniaturized() {
        unsafe { window.deminiaturize(None) };
    }
}

fn install_handlers() {
    let reopen_types = format!(
        "{}@:{}{}",
        Bool::ENCODING,
        <*mut AnyObject>::ENCODING,
        Bool::ENCODING
    );
    let miniaturize_types = format!("{}@:{}", Bool::ENCODING, <*mut AnyObject>::ENCODING);
    unsafe {
        add_instance_method(
            "WinitApplicationDelegate",
            sel!(applicationShouldHandleReopen:hasVisibleWindows:),
            std::mem::transmute::<
                unsafe extern "C" fn(&AnyObject, Sel, &AnyObject, Bool) -> Bool,
                Imp,
            >(handle_reopen),
            &reopen_types,
        );
        add_instance_method(
            "WinitWindowDelegate",
            sel!(windowShouldMiniaturize:),
            std::mem::transmute::<unsafe extern "C" fn(&AnyObject, Sel, &NSWindow) -> Bool, Imp>(
                should_miniaturize,
            ),
            &miniaturize_types,
        );
    }
}

unsafe extern "C" fn handle_reopen(
    _this: &AnyObject,
    _cmd: Sel,
    _sender: &AnyObject,
    _has_visible: Bool,
) -> Bool {
    restore_manager();
    // 已经自己恢复管理器，不再走 AppKit 默认 reopen。
    Bool::NO
}

unsafe extern "C" fn should_miniaturize(
    _this: &AnyObject,
    _cmd: Sel,
    window: &NSWindow,
) -> Bool {
    if is_manager_window(&window.title().to_string()) {
        if let Some(ctx) = CTX.get() {
            hide_manager(ctx);
        } else {
            window.orderOut(None);
        }
    }
    // 管理器改成隐藏，避免 Dock 再出现一张窗口缩略图；便签窗口不允许最小化。
    Bool::NO
}

unsafe fn add_instance_method(class_name: &str, sel: Sel, imp: Imp, types: &str) {
    let Some(cls) = AnyClass::get(class_name) else {
        return;
    };
    if cls.instance_method(sel).is_some() {
        return;
    }
    let types = CString::new(types).expect("objc type encoding");
    let added = objc2::ffi::class_addMethod(
        (cls as *const AnyClass).cast_mut().cast(),
        sel.as_ptr(),
        Some(imp),
        types.as_ptr(),
    );
    debug_assert!(Bool::from_raw(added).as_bool(), "failed to add {sel}");
}

#[cfg(test)]
mod tests {
    use super::is_manager_window;

    #[test]
    fn manager_title_is_distinct_from_stickies_and_settings() {
        assert!(is_manager_window("Rustick"));
        assert!(!is_manager_window("Rustick — 工作安排"));
        assert!(!is_manager_window("Rustick 设置"));
        assert!(!is_manager_window("Rustick Settings"));
        assert!(!is_manager_window("图片预览"));
    }
}
