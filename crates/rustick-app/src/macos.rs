use std::ffi::CString;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;

use eframe::egui::{self, ViewportCommand};
use objc2::encode::Encode;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::sel;
use objc2_app_kit::{NSApplication, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};
use objc2_foundation::MainThreadMarker;

static CTX: OnceLock<egui::Context> = OnceLock::new();
static ORIG_MINIATURIZE: OnceLock<Imp> = OnceLock::new();
static ORIG_PERFORM_MINIATURIZE: OnceLock<Imp> = OnceLock::new();
static DELEGATES_REBOUND: AtomicBool = AtomicBool::new(false);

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
    // AppKit 窗口列表：管理器最小化时改成隐藏；便签/设置不单独占 Dock。
    let app = NSApplication::sharedApplication(mtm);
    rebind_delegates(&app);
    for window in app.windows().iter() {
        if is_manager_window(&window.title().to_string()) {
            hide_miniaturized_manager(&window);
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

fn hide_manager_now(window: &NSWindow) {
    if window.isMiniaturized() {
        unsafe { window.deminiaturize(None) };
    }
    window.orderOut(None);
    if let Some(ctx) = CTX.get() {
        hide_manager(ctx);
    }
}

fn hide_miniaturized_manager(window: &NSWindow) {
    if window.isMiniaturized() {
        hide_manager_now(window);
    }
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
    let window_action_types = format!("v@:{}", <*mut AnyObject>::ENCODING);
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
        override_inherited_method(
            "WinitWindow",
            "NSWindow",
            sel!(miniaturize:),
            std::mem::transmute::<
                unsafe extern "C" fn(&AnyObject, Sel, *mut AnyObject),
                Imp,
            >(miniaturize_window),
            &window_action_types,
            &ORIG_MINIATURIZE,
        );
        override_inherited_method(
            "WinitWindow",
            "NSWindow",
            sel!(performMiniaturize:),
            std::mem::transmute::<
                unsafe extern "C" fn(&AnyObject, Sel, *mut AnyObject),
                Imp,
            >(perform_miniaturize_window),
            &window_action_types,
            &ORIG_PERFORM_MINIATURIZE,
        );
    }
}

fn rebind_delegates(app: &NSApplication) {
    if DELEGATES_REBOUND.swap(true, Ordering::SeqCst) {
        return;
    }
    unsafe {
        if let Some(delegate) = app.delegate() {
            app.setDelegate(None);
            app.setDelegate(Some(&delegate));
        }
        for window in app.windows().iter() {
            if let Some(delegate) = window.delegate() {
                window.setDelegate(None);
                window.setDelegate(Some(&delegate));
            }
        }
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
        hide_manager_now(window);
        return Bool::NO;
    }
    // 便签窗口不允许最小化。
    Bool::NO
}

unsafe extern "C" fn miniaturize_window(this: &AnyObject, cmd: Sel, sender: *mut AnyObject) {
    let window = &*(this as *const AnyObject as *const NSWindow);
    if is_manager_window(&window.title().to_string()) {
        hide_manager_now(window);
        return;
    }
    call_original(&ORIG_MINIATURIZE, this, cmd, sender);
}

unsafe extern "C" fn perform_miniaturize_window(
    this: &AnyObject,
    cmd: Sel,
    sender: *mut AnyObject,
) {
    let window = &*(this as *const AnyObject as *const NSWindow);
    if is_manager_window(&window.title().to_string()) {
        hide_manager_now(window);
        return;
    }
    call_original(&ORIG_PERFORM_MINIATURIZE, this, cmd, sender);
}

unsafe fn call_original(orig: &OnceLock<Imp>, this: &AnyObject, cmd: Sel, sender: *mut AnyObject) {
    let Some(imp) = orig.get() else {
        return;
    };
    let func: unsafe extern "C" fn(&AnyObject, Sel, *mut AnyObject) = std::mem::transmute(*imp);
    func(this, cmd, sender);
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

unsafe fn override_inherited_method(
    class_name: &str,
    super_name: &str,
    sel: Sel,
    imp: Imp,
    types: &str,
    orig: &OnceLock<Imp>,
) {
    let Some(cls) = AnyClass::get(class_name) else {
        return;
    };
    if cls
        .instance_methods()
        .iter()
        .any(|method| method.name() == sel)
    {
        return;
    }
    if orig.get().is_none() {
        let Some(super_cls) = AnyClass::get(super_name) else {
            return;
        };
        let Some(method) = super_cls.instance_method(sel) else {
            return;
        };
        let _ = orig.set(method.implementation());
    }
    let types = CString::new(types).expect("objc type encoding");
    let added = objc2::ffi::class_addMethod(
        (cls as *const AnyClass).cast_mut().cast(),
        sel.as_ptr(),
        Some(imp),
        types.as_ptr(),
    );
    debug_assert!(Bool::from_raw(added).as_bool(), "failed to override {sel}");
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
