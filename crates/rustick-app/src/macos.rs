use std::cell::RefCell;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use eframe::egui::{self, ViewportCommand};
use objc2::encode::Encode;
use objc2::msg_send;
use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Sel};
use objc2::sel;
use objc2_app_kit::{NSApplication, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask};
use objc2_foundation::{MainThreadMarker, NSRange, NSString};

static CTX: OnceLock<egui::Context> = OnceLock::new();
static ORIG_MINIATURIZE: OnceLock<Imp> = OnceLock::new();
static ORIG_PERFORM_MINIATURIZE: OnceLock<Imp> = OnceLock::new();
static ORIG_KEY_DOWN: OnceLock<Imp> = OnceLock::new();
static ORIG_INSERT_TEXT: OnceLock<Imp> = OnceLock::new();
static DELEGATES_REBOUND: AtomicBool = AtomicBool::new(false);
static IME_HOOKED: AtomicBool = AtomicBool::new(false);
static IME_FRAME: AtomicU64 = AtomicU64::new(0);
static PENDING_IME: Mutex<Vec<DirectImeCommit>> = Mutex::new(Vec::new());

const NSEVENT_FLAG_CONTROL: usize = 1 << 18;
const NSEVENT_FLAG_COMMAND: usize = 1 << 20;

struct DirectImeCommit {
    key_chars: String,
    inserted: String,
    born: u64,
}

#[derive(Clone)]
struct CurrentKey {
    chars: String,
    ignoring_modifiers: String,
    command: bool,
    control: bool,
}

thread_local! {
    static CURRENT_KEY: RefCell<Option<CurrentKey>> = const { RefCell::new(None) };
}

/// 输入法直接提交的文字若和按键原文不同，例如豆包把 `,` 变成 `，`，就应保留提交结果。
pub(crate) fn should_promote_unmarked_insert(
    inserted: &str,
    key_chars: &str,
    ignoring_modifiers: &str,
    command: bool,
    control: bool,
) -> bool {
    if command || control || inserted.is_empty() {
        return false;
    }
    if inserted.chars().next().is_some_and(char::is_control) {
        return false;
    }
    inserted != key_chars && inserted != ignoring_modifiers
}

/// 把本帧里被丢掉的半角按键文本换成输入法真正提交的字符。
pub(crate) fn rewrite_direct_ime_text(
    events: &mut [egui::Event],
    key_chars: &str,
    inserted: &str,
) -> bool {
    for event in events {
        if let egui::Event::Text(text) = event {
            if text == key_chars {
                *text = inserted.to_string();
                return true;
            }
        }
    }
    false
}

/// 每个窗口每帧调用：根窗口推进帧号并丢掉过期提交，各窗口改写自己的文本事件。
pub fn apply_direct_ime_commits(ctx: &egui::Context) {
    if ctx.viewport_id() == egui::ViewportId::ROOT {
        let frame = IME_FRAME.fetch_add(1, Ordering::Relaxed) + 1;
        PENDING_IME
            .lock()
            .expect("ime pending")
            .retain(|item| frame.saturating_sub(item.born) <= 1);
    }
    ctx.input_mut(|input| {
        PENDING_IME.lock().expect("ime pending").retain(|item| {
            // rustick-app/src/macos.rs rewrite_direct_ime_text
            !rewrite_direct_ime_text(&mut input.events, &item.key_chars, &item.inserted)
        });
    });
}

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
        hook_ime_text_input();
    }
}

/// winit 只在有预编辑时接收 insertText，豆包这类输入法直接提交的全角标点会被丢掉。
unsafe fn hook_ime_text_input() {
    if IME_HOOKED.load(Ordering::SeqCst) {
        return;
    }
    let key_down_types = "v@:@";
    let insert_types = "v@:@{_NSRange=QQ}";
    let hooked_key = replace_instance_method(
        "WinitView",
        sel!(keyDown:),
        std::mem::transmute::<unsafe extern "C" fn(&AnyObject, Sel, &AnyObject), Imp>(hooked_key_down),
        key_down_types,
        &ORIG_KEY_DOWN,
    );
    let hooked_insert = replace_instance_method(
        "WinitView",
        sel!(insertText:replacementRange:),
        std::mem::transmute::<
            unsafe extern "C" fn(&AnyObject, Sel, &AnyObject, NSRange),
            Imp,
        >(hooked_insert_text),
        insert_types,
        &ORIG_INSERT_TEXT,
    );
    if hooked_key && hooked_insert {
        IME_HOOKED.store(true, Ordering::SeqCst);
    }
}

unsafe fn replace_instance_method(
    class_name: &str,
    sel: Sel,
    imp: Imp,
    _types: &str,
    orig: &OnceLock<Imp>,
) -> bool {
    let Some(cls) = AnyClass::get(class_name) else {
        return false;
    };
    let Some(method) = cls.instance_method(sel) else {
        return false;
    };
    if orig.get().is_none() {
        let _ = orig.set(method.implementation());
    }
    method.set_implementation(imp);
    true
}

unsafe extern "C" fn hooked_key_down(this: &AnyObject, cmd: Sel, event: &AnyObject) {
    CURRENT_KEY.with(|slot| *slot.borrow_mut() = Some(read_current_key(event)));
    if let Some(orig) = ORIG_KEY_DOWN.get() {
        let func: unsafe extern "C" fn(&AnyObject, Sel, &AnyObject) = std::mem::transmute(*orig);
        func(this, cmd, event);
    }
    CURRENT_KEY.with(|slot| *slot.borrow_mut() = None);
}

unsafe extern "C" fn hooked_insert_text(
    this: &AnyObject,
    cmd: Sel,
    string: &AnyObject,
    range: NSRange,
) {
    let marked: bool = msg_send![this, hasMarkedText];
    if !marked {
        if let Some(key) = CURRENT_KEY.with(|slot| slot.borrow().clone()) {
            let inserted = objc_text(string);
            // rustick-app/src/macos.rs should_promote_unmarked_insert
            if should_promote_unmarked_insert(
                &inserted,
                &key.chars,
                &key.ignoring_modifiers,
                key.command,
                key.control,
            ) {
                PENDING_IME.lock().expect("ime pending").push(DirectImeCommit {
                    key_chars: key.chars,
                    inserted,
                    born: IME_FRAME.load(Ordering::Relaxed),
                });
            }
        }
    }
    if let Some(orig) = ORIG_INSERT_TEXT.get() {
        let func: unsafe extern "C" fn(&AnyObject, Sel, &AnyObject, NSRange) =
            std::mem::transmute(*orig);
        func(this, cmd, string, range);
    }
}

unsafe fn read_current_key(event: &AnyObject) -> CurrentKey {
    let flags: usize = msg_send![event, modifierFlags];
    CurrentKey {
        chars: nsstring_owned(msg_send![event, characters]),
        ignoring_modifiers: nsstring_owned(msg_send![event, charactersIgnoringModifiers]),
        command: flags & NSEVENT_FLAG_COMMAND != 0,
        control: flags & NSEVENT_FLAG_CONTROL != 0,
    }
}

unsafe fn objc_text(string: &AnyObject) -> String {
    let attributed: bool = msg_send![string, respondsToSelector: sel!(string)];
    if attributed {
        nsstring_owned(msg_send![string, string])
    } else {
        nsstring_owned(string as *const AnyObject as *const NSString)
    }
}

unsafe fn nsstring_owned(string: *const NSString) -> String {
    if string.is_null() {
        String::new()
    } else {
        (*string).to_string()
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
    use super::{is_manager_window, rewrite_direct_ime_text, should_promote_unmarked_insert};

    #[test]
    fn manager_title_is_distinct_from_stickies_and_settings() {
        assert!(is_manager_window("Rustick"));
        assert!(!is_manager_window("Rustick — 工作安排"));
        assert!(!is_manager_window("Rustick 设置"));
        assert!(!is_manager_window("Rustick Settings"));
        assert!(!is_manager_window("图片预览"));
    }

    #[test]
    fn unmarked_fullwidth_punctuation_is_kept() {
        assert!(should_promote_unmarked_insert("，", ",", ",", false, false));
        assert!(should_promote_unmarked_insert("。", ".", ".", false, false));
        assert!(should_promote_unmarked_insert("？", "?", "?", false, false));
    }

    #[test]
    fn ordinary_typing_and_shortcuts_are_not_rewritten() {
        assert!(!should_promote_unmarked_insert("a", "a", "a", false, false));
        assert!(!should_promote_unmarked_insert("，", "，", "，", false, false));
        assert!(!should_promote_unmarked_insert("，", ",", ",", true, false));
        assert!(!should_promote_unmarked_insert("，", ",", ",", false, true));
        assert!(!should_promote_unmarked_insert("", ",", ",", false, false));
    }

    #[test]
    fn ascii_text_event_is_replaced_with_ime_punctuation() {
        let mut events = vec![egui::Event::Text(",".into())];
        assert!(rewrite_direct_ime_text(&mut events, ",", "，"));
        assert_eq!(events, vec![egui::Event::Text("，".into())]);
    }

    #[test]
    fn unrelated_text_event_is_left_alone() {
        let mut events = vec![egui::Event::Text("a".into())];
        assert!(!rewrite_direct_ime_text(&mut events, ",", "，"));
        assert_eq!(events, vec![egui::Event::Text("a".into())]);
    }
}
