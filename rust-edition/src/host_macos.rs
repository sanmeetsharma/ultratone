#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals)]

use crate::{
    macos::{
        self, cg_rect, cls, id, msg_0, msg_1, msg_2, msg_3, msg_4, msg_5, ns_string,
        ns_string_to_rust, sel, AutoreleasePool, BOOL, CGFloat, CGPoint, CGRect, NSInteger,
        NSUInteger, SEL, NO, YES,
    },
    paint::Painter,
    update, App, KeyCommand,
};
use std::{
    ffi::{c_void, CStr},
    fs::{self, File, OpenOptions},
    os::unix::io::AsRawFd,
    path::PathBuf,
    ptr,
    sync::Once,
    time::{Duration, Instant},
};

extern "C" {
    fn CGImageRelease(image: *const c_void);
    static NSRunLoopCommonModes: id;
}

const NS_WINDOW_STYLE_BORDERLESS: NSUInteger = 0;
const NS_BACKING_STORE_BUFFERED: NSUInteger = 2;
const NS_APPLICATION_ACTIVATION_POLICY_REGULAR: NSInteger = 0;
const NS_APPLICATION_PRESENTATION_DEFAULT: NSUInteger = 0;
const NS_APPLICATION_PRESENTATION_AUTO_HIDE_DOCK: NSUInteger = 1 << 0;
const NS_APPLICATION_PRESENTATION_AUTO_HIDE_MENU_BAR: NSUInteger = 1 << 2;
const NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS: NSUInteger = 1 << 1;
const NS_MODAL_RESPONSE_OK: NSInteger = 1;
const NS_ALERT_STYLE_CRITICAL: NSUInteger = 2;
const NS_EVENT_TYPE_APPLICATION_DEFINED: NSUInteger = 15;
const NS_MODIFIER_DEVICE_MASK: NSUInteger = (1 << 18) | (1 << 19) | (1 << 20);
const NS_TRACKING_MOUSE_MOVED: NSUInteger = 0x02;
const NS_TRACKING_ACTIVE_IN_KEY_WINDOW: NSUInteger = 0x20;
const NS_TRACKING_IN_VISIBLE_RECT: NSUInteger = 0x200;

const APP_IVAR: &CStr = c"_appPtr";
const TIMER_IVAR: &CStr = c"_timerPtr";
static REGISTER_CLASSES: Once = Once::new();

unsafe fn set_ptr(obj: id, ivar: &CStr, ptr_val: *mut c_void) {
    macos::object_setInstanceVariable(obj, ivar.as_ptr(), ptr_val);
}

unsafe fn get_ptr(obj: id, ivar: &CStr) -> *mut c_void {
    let mut out: *mut c_void = ptr::null_mut();
    macos::object_getInstanceVariable(obj, ivar.as_ptr(), &mut out);
    out
}

unsafe fn presentation_options(fullscreen: bool) {
    let ns_app = msg_0::<id>(cls("NSApplication"), sel("sharedApplication"));
    let opts = if fullscreen {
        NS_APPLICATION_PRESENTATION_AUTO_HIDE_DOCK | NS_APPLICATION_PRESENTATION_AUTO_HIDE_MENU_BAR
    } else {
        NS_APPLICATION_PRESENTATION_DEFAULT
    };
    let _: () = msg_1(ns_app, sel("setPresentationOptions:"), opts);
}

unsafe fn view_point(view: id, event: id) -> (f32, f32, isize) {
    let win_pt: CGPoint = msg_0(event, sel("locationInWindow"));
    let pt: CGPoint = msg_2(
        view,
        sel("convertPoint:fromView:"),
        win_pt,
        ptr::null_mut::<c_void>(),
    );
    let bounds: CGRect = msg_0(view, sel("bounds"));
    let x = pt.x as f32;
    let y = (bounds.size.height - pt.y) as f32;
    let packed = ((x.round() as i32 as isize) & 0xffff)
        | (((y.round() as i32 as isize) & 0xffff) << 16);
    (x, y, packed)
}

unsafe fn render_now(app: *mut App) {
    if app.is_null() {
        return;
    }
    let app_ref = &mut *app;
    if let Err(error) = app_ref.render() {
        let _ = fs::write(app_ref.directory.join("render-error.log"), error);
    }
}

extern "C" fn yes_method(_self: id, _cmd: SEL) -> BOOL {
    YES
}

extern "C" fn yes_with_sender(_self: id, _cmd: SEL, _sender: id) -> BOOL {
    YES
}

extern "C" fn view_backing_changed(this: id, _cmd: SEL) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        render_now(app);
    }
}

extern "C" fn view_mouse_moved(this: id, _cmd: SEL, event: id) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if !app.is_null() {
            let (x, y, packed) = view_point(this, event);
            (*app).on_pointer_move(x, y, packed);
        }
    }
}

extern "C" fn view_mouse_down(this: id, _cmd: SEL, event: id) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if !app.is_null() {
            let (x, y, packed) = view_point(this, event);
            (*app).on_pointer_down(x, y, packed);
            render_now(app);
        }
    }
}

extern "C" fn view_mouse_dragged(this: id, _cmd: SEL, event: id) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if !app.is_null() {
            let (x, y, packed) = view_point(this, event);
            (*app).on_pointer_move(x, y, packed);
            render_now(app);
        }
    }
}

extern "C" fn view_mouse_up(this: id, _cmd: SEL, event: id) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if !app.is_null() {
            let (x, y, _) = view_point(this, event);
            (*app).on_pointer_up(x, y);
            render_now(app);
        }
    }
}

extern "C" fn view_key_down(this: id, _cmd: SEL, event: id) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if app.is_null() {
            return;
        }
        let repeat: BOOL = msg_0(event, sel("isARepeat"));
        if repeat != NO {
            return;
        }
        let flags: NSUInteger = msg_0(event, sel("modifierFlags"));
        if flags & NS_MODIFIER_DEVICE_MASK != 0 {
            return;
        }
        let key_code: u16 = msg_0(event, sel("keyCode"));
        let cmd = match key_code {
            53 => Some(KeyCommand::Escape),
            49 => Some(KeyCommand::Space),
            123 => Some(KeyCommand::Left),
            124 => Some(KeyCommand::Right),
            _ => None,
        };
        if let Some(cmd) = cmd {
            (*app).on_key_action(cmd);
            render_now(app);
        }
    }
}

extern "C" fn delegate_did_become_active(this: id, _cmd: SEL, _note: id) {
    unsafe {
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if !app.is_null() {
            (*app).focused = true;
            presentation_options(true);
            render_now(app);
        }
    }
}

extern "C" fn delegate_will_resign_active(this: id, _cmd: SEL, _note: id) {
    unsafe {
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if !app.is_null() {
            (*app).focused = false;
            (*app).on_drag_cancel();
        }
        presentation_options(false);
    }
}

extern "C" fn delegate_quit_requested(this: id, _cmd: SEL, _sender: id) {
    unsafe {
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if !app.is_null() {
            if let Some(win) = (*app).mac_window {
                if !win.is_null() {
                    let _: () = msg_1(win, sel("close"), ptr::null_mut::<c_void>());
                }
            }
        }
    }
}

extern "C" fn delegate_window_will_close(this: id, _cmd: SEL, _note: id) {
    unsafe {
        presentation_options(false);
        let timer = get_ptr(this, TIMER_IVAR);
        if !timer.is_null() {
            let _: () = msg_0(timer, sel("invalidate"));
            set_ptr(this, TIMER_IVAR, ptr::null_mut());
        }
        let ns_app = msg_0::<id>(cls("NSApplication"), sel("sharedApplication"));
        let _: () = msg_1(ns_app, sel("stop:"), ptr::null_mut::<c_void>());
        // Wake the AppKit run loop immediately so NSApp.run returns to Rust cleanly.
        let zero_pt = CGPoint { x: 0.0, y: 0.0 };
        let event = msg_4::<id, NSUInteger, CGPoint, NSUInteger, f64>(
            cls("NSEvent"),
            sel("otherEventWithType:location:modifierFlags:timestamp:"),
            NS_EVENT_TYPE_APPLICATION_DEFINED,
            zero_pt,
            0,
            0.0,
        );
        if !event.is_null() {
            let _: () = msg_2(ns_app, sel("postEvent:atStart:"), event, YES);
        }
    }
}

extern "C" fn delegate_on_tick(this: id, _cmd: SEL, _timer: id) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let app = get_ptr(this, APP_IVAR).cast::<App>();
        if app.is_null() {
            return;
        }
        let app_ref = &mut *app;
        if let Some(win) = app_ref.mac_window {
            if !win.is_null() {
                let miniaturized: BOOL = msg_0(win, sel("isMiniaturized"));
                if miniaturized != NO {
                    return;
                }
            }
        }
        if !app_ref.focused {
            let now = Instant::now();
            if now.saturating_duration_since(app_ref.last_frame) < Duration::from_millis(32) {
                return;
            }
        }
        render_now(app);
    }
}

fn ensure_classes() {
    REGISTER_CLASSES.call_once(|| unsafe {
        let size = std::mem::size_of::<*mut c_void>();
        let align = std::mem::align_of::<*mut c_void>().trailing_zeros() as u8;

        let win_cls = macos::objc_allocateClassPair(cls("NSWindow"), c"UltratoneWindow".as_ptr(), 0);
        macos::class_addMethod(
            win_cls,
            sel("canBecomeKeyWindow"),
            yes_method as *const c_void,
            c"c@:".as_ptr(),
        );
        macos::class_addMethod(
            win_cls,
            sel("canBecomeMainWindow"),
            yes_method as *const c_void,
            c"c@:".as_ptr(),
        );
        macos::objc_registerClassPair(win_cls);

        let view_cls = macos::objc_allocateClassPair(cls("NSView"), c"UltratoneView".as_ptr(), 0);
        macos::class_addIvar(view_cls, APP_IVAR.as_ptr(), size, align, c"^v".as_ptr());
        macos::class_addMethod(
            view_cls,
            sel("acceptsFirstResponder"),
            yes_method as *const c_void,
            c"c@:".as_ptr(),
        );
        macos::class_addMethod(
            view_cls,
            sel("isOpaque"),
            yes_method as *const c_void,
            c"c@:".as_ptr(),
        );
        macos::class_addMethod(
            view_cls,
            sel("viewDidChangeBackingProperties"),
            view_backing_changed as *const c_void,
            c"v@:".as_ptr(),
        );
        macos::class_addMethod(
            view_cls,
            sel("mouseMoved:"),
            view_mouse_moved as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            view_cls,
            sel("mouseDown:"),
            view_mouse_down as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            view_cls,
            sel("mouseDragged:"),
            view_mouse_dragged as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            view_cls,
            sel("mouseUp:"),
            view_mouse_up as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            view_cls,
            sel("keyDown:"),
            view_key_down as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::objc_registerClassPair(view_cls);

        let del_cls =
            macos::objc_allocateClassPair(cls("NSObject"), c"UltratoneDelegate".as_ptr(), 0);
        macos::class_addIvar(del_cls, APP_IVAR.as_ptr(), size, align, c"^v".as_ptr());
        macos::class_addIvar(del_cls, TIMER_IVAR.as_ptr(), size, align, c"^v".as_ptr());
        macos::class_addMethod(
            del_cls,
            sel("applicationShouldTerminateAfterLastWindowClosed:"),
            yes_with_sender as *const c_void,
            c"c@:@".as_ptr(),
        );
        macos::class_addMethod(
            del_cls,
            sel("applicationDidBecomeActive:"),
            delegate_did_become_active as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            del_cls,
            sel("applicationWillResignActive:"),
            delegate_will_resign_active as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            del_cls,
            sel("windowDidBecomeKey:"),
            delegate_did_become_active as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            del_cls,
            sel("windowDidResignKey:"),
            delegate_will_resign_active as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            del_cls,
            sel("windowWillClose:"),
            delegate_window_will_close as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            del_cls,
            sel("quitRequested:"),
            delegate_quit_requested as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::class_addMethod(
            del_cls,
            sel("onTick:"),
            delegate_on_tick as *const c_void,
            c"v@:@".as_ptr(),
        );
        macos::objc_registerClassPair(del_cls);
    });
}

unsafe fn setup_menu_bar(ns_app: id, delegate: id) {
    let menu_bar = msg_0::<id>(msg_0(cls("NSMenu"), sel("alloc")), sel("init"));
    let app_menu_item = msg_0::<id>(msg_0(cls("NSMenuItem"), sel("alloc")), sel("init"));
    let app_menu = msg_0::<id>(msg_0(cls("NSMenu"), sel("alloc")), sel("init"));
    let quit_item = msg_3::<id, id, SEL, id>(
        msg_0(cls("NSMenuItem"), sel("alloc")),
        sel("initWithTitle:action:keyEquivalent:"),
        ns_string("Quit Ultratone"),
        sel("quitRequested:"),
        ns_string("q"),
    );
    let _: () = msg_1(quit_item, sel("setTarget:"), delegate);
    let _: () = msg_1(app_menu, sel("addItem:"), quit_item);
    let _: () = msg_1(app_menu_item, sel("setSubmenu:"), app_menu);
    let _: () = msg_1(menu_bar, sel("addItem:"), app_menu_item);
    let _: () = msg_1(ns_app, sel("setMainMenu:"), menu_bar);
}

unsafe fn screen_frame() -> (CGRect, Duration) {
    let main_screen = msg_0::<id>(cls("NSScreen"), sel("mainScreen"));
    if main_screen.is_null() {
        return (
            cg_rect(0.0, 0.0, 1280.0, 720.0),
            Duration::from_secs_f64(1.0 / 60.0),
        );
    }
    let frame: CGRect = msg_0(main_screen, sel("frame"));
    let hz: NSInteger = msg_0(main_screen, sel("maximumFramesPerSecond"));
    let hz = if (24..=240).contains(&hz) {
        hz as u32
    } else {
        60
    };
    let period = Duration::from_secs_f64(hz.div_ceil(90) as f64 / hz as f64);
    (frame, period)
}

unsafe fn activate_existing_instance() {
    let bundle = msg_0::<id>(cls("NSBundle"), sel("mainBundle"));
    let bundle_id = msg_0::<id>(bundle, sel("bundleIdentifier"));
    if bundle_id.is_null() {
        return;
    }
    let list = msg_1::<id, id>(
        cls("NSRunningApplication"),
        sel("runningApplicationsWithBundleIdentifier:"),
        bundle_id,
    );
    let my_pid = std::process::id() as i32;
    let count = macos::CFArrayGetCount(list as macos::CFTypeRef);
    for i in 0..count {
        let app = macos::CFArrayGetValueAtIndex(list as macos::CFTypeRef, i) as id;
        let pid: i32 = msg_0(app, sel("processIdentifier"));
        if pid != my_pid {
            let _: BOOL = msg_1(
                app,
                sel("activateWithOptions:"),
                NS_APPLICATION_ACTIVATE_IGNORING_OTHER_APPS,
            );
            break;
        }
    }
}

fn acquire_single_instance_lock(directory: &PathBuf) -> Option<File> {
    let _ = fs::create_dir_all(directory);
    let lock_path = directory.join("instance.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .open(lock_path)
        .ok()?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc == 0 {
        Some(file)
    } else {
        None
    }
}

pub(crate) fn surface_metrics(app: &App) -> (u32, u32, f64) {
    let (Some(win), Some(v)) = (app.mac_window, app.mac_view) else {
        return (0, 0, 1.0);
    };
    if win.is_null() || v.is_null() {
        return (0, 0, 1.0);
    }
    unsafe {
        let bounds: CGRect = msg_0(v, sel("bounds"));
        let scale: CGFloat = msg_0(win, sel("backingScaleFactor"));
        let lw = bounds.size.width.round().max(0.0) as u32;
        let lh = bounds.size.height.round().max(0.0) as u32;
        (lw, lh, if scale > 0.5 { scale } else { 1.0 })
    }
}

pub(crate) fn create_painter(
    _app: &App,
    w: u32,
    h: u32,
    scale: f64,
) -> std::result::Result<Painter, String> {
    Painter::new(w, h, scale, true)
}

pub(crate) fn present(app: &App, painter: &Painter, scale: f64) {
    let Some(view) = app.mac_view else {
        return;
    };
    if view.is_null() {
        return;
    }
    let img = painter.present_cg_image();
    if img.is_null() {
        return;
    }
    unsafe {
        let ca_tx = cls("CATransaction");
        let _: () = msg_0(ca_tx, sel("begin"));
        let _: () = msg_1(ca_tx, sel("setDisableActions:"), YES);
        let layer: id = msg_0(view, sel("layer"));
        if !layer.is_null() {
            let _: () = msg_1(layer, sel("setContents:"), img as id);
            let _: () = msg_1(layer, sel("setContentsScale:"), scale);
        }
        let _: () = msg_0(ca_tx, sel("commit"));
        CGImageRelease(img);
    }
}

pub(crate) fn invalidate(_app: &App) {}

pub(crate) fn open_url(_app: &App, url: &str) {
    let _ = macos::open_url(url);
}

pub(crate) fn request_exit(app: &App) {
    if let Some(win) = app.mac_window {
        if !win.is_null() {
            unsafe {
                let _: () = msg_1(win, sel("close"), ptr::null_mut::<c_void>());
            }
        }
    }
}

pub(crate) fn pick_wallpaper(app: &mut App) -> Option<PathBuf> {
    unsafe {
        let _pool = AutoreleasePool::new();
        presentation_options(false);
        let panel = msg_0::<id>(cls("NSOpenPanel"), sel("openPanel"));
        if panel.is_null() {
            if app.focused {
                presentation_options(true);
            }
            return None;
        }
        let _: () = msg_1(panel, sel("setCanChooseFiles:"), YES);
        let _: () = msg_1(panel, sel("setCanChooseDirectories:"), NO);
        let _: () = msg_1(panel, sel("setAllowsMultipleSelection:"), NO);
        let _: () = msg_1(
            panel,
            sel("setTitle:"),
            ns_string("Choose custom wallpaper"),
        );
        let exts = [
            "png", "jpg", "jpeg", "webp", "gif", "mp4", "m4v", "mov", "wmv", "mkv", "webm", "avi",
        ];
        let arr = msg_0::<id>(cls("NSMutableArray"), sel("array"));
        for ext in exts {
            let _: () = msg_1(arr, sel("addObject:"), ns_string(ext));
        }
        // NSOpenPanel allowedFileTypes still works directly and handles custom video/image extensions uniformly.
        let _: () = msg_1(panel, sel("setAllowedFileTypes:"), arr);
        let response: NSInteger = msg_0(panel, sel("runModal"));
        let picked = if response == NS_MODAL_RESPONSE_OK {
            let url = msg_0::<id>(panel, sel("URL"));
            if url.is_null() {
                None
            } else {
                let path = ns_string_to_rust(msg_0(url, sel("path")));
                (!path.is_empty()).then(|| PathBuf::from(path))
            }
        } else {
            None
        };
        if let Some(win) = app.mac_window {
            if !win.is_null() {
                let _: () = msg_1(win, sel("makeKeyAndOrderFront:"), ptr::null_mut::<c_void>());
            }
        }
        if app.focused {
            presentation_options(true);
        }
        picked
    }
}

pub(crate) fn show_error(title: &str, message: &str) {
    unsafe {
        let _pool = AutoreleasePool::new();
        let ns_app = msg_0::<id>(cls("NSApplication"), sel("sharedApplication"));
        let _: BOOL = msg_1(
            ns_app,
            sel("setActivationPolicy:"),
            NS_APPLICATION_ACTIVATION_POLICY_REGULAR,
        );
        let alert = msg_0::<id>(msg_0(cls("NSAlert"), sel("alloc")), sel("init"));
        let _: () = msg_1(alert, sel("setMessageText:"), ns_string(title));
        let _: () = msg_1(alert, sel("setInformativeText:"), ns_string(message));
        let _: () = msg_1(alert, sel("setAlertStyle:"), NS_ALERT_STYLE_CRITICAL);
        let _: NSInteger = msg_0(alert, sel("runModal"));
    }
}

pub(crate) fn run() -> Result<(), String> {
    let _pool = AutoreleasePool::new();
    let directory = std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join("Library/Application Support"))
        .unwrap_or_else(std::env::temp_dir)
        .join("Ultratone");
    let _lock = match acquire_single_instance_lock(&directory) {
        Some(file) => file,
        None => {
            unsafe { activate_existing_instance() };
            return Ok(());
        }
    };
    update::sweep_stale();
    let _ = fs::create_dir_all(directory.join("Lyrics"));

    ensure_classes();
    let mut app = Box::new(App::new(directory));
    let app_ptr: *mut App = &mut *app;

    unsafe {
        let ns_app = msg_0::<id>(cls("NSApplication"), sel("sharedApplication"));
        let _: BOOL = msg_1(
            ns_app,
            sel("setActivationPolicy:"),
            NS_APPLICATION_ACTIVATION_POLICY_REGULAR,
        );

        let delegate = msg_0::<id>(msg_0(cls("UltratoneDelegate"), sel("alloc")), sel("init"));
        set_ptr(delegate, APP_IVAR, app_ptr.cast());
        let _: () = msg_1(ns_app, sel("setDelegate:"), delegate);
        setup_menu_bar(ns_app, delegate);

        let (frame, period) = screen_frame();
        let window = msg_4::<id, CGRect, NSUInteger, NSUInteger, BOOL>(
            msg_0(cls("UltratoneWindow"), sel("alloc")),
            sel("initWithContentRect:styleMask:backing:defer:"),
            frame,
            NS_WINDOW_STYLE_BORDERLESS,
            NS_BACKING_STORE_BUFFERED,
            NO,
        );
        let _: () = msg_1(window, sel("setReleasedWhenClosed:"), NO);
        let _: () = msg_1(window, sel("setAcceptsMouseMovedEvents:"), YES);
        let _: () = msg_1(window, sel("setTitle:"), ns_string("Ultratone"));
        let _: () = msg_1(window, sel("setDelegate:"), delegate);

        let bounds = cg_rect(0.0, 0.0, frame.size.width, frame.size.height);
        let view = msg_1::<id, CGRect>(
            msg_0(cls("UltratoneView"), sel("alloc")),
            sel("initWithFrame:"),
            bounds,
        );
        set_ptr(view, APP_IVAR, app_ptr.cast());
        let _: () = msg_1(view, sel("setWantsLayer:"), YES);
        let layer: id = msg_0(view, sel("layer"));
        if !layer.is_null() {
            let _: () = msg_1(layer, sel("setContentsGravity:"), ns_string("resize"));
            let _: () = msg_1(layer, sel("setOpaque:"), YES);
        }
        let tracking = msg_4::<id, CGRect, NSUInteger, id, id>(
            msg_0(cls("NSTrackingArea"), sel("alloc")),
            sel("initWithRect:options:owner:userInfo:"),
            bounds,
            NS_TRACKING_MOUSE_MOVED | NS_TRACKING_ACTIVE_IN_KEY_WINDOW | NS_TRACKING_IN_VISIBLE_RECT,
            view,
            ptr::null_mut(),
        );
        let _: () = msg_1(view, sel("addTrackingArea:"), tracking);

        let _: () = msg_1(window, sel("setContentView:"), view);
        let _: BOOL = msg_1(window, sel("makeFirstResponder:"), view);

        app.mac_window = Some(window);
        app.mac_view = Some(view);

        render_now(app_ptr);
        let _: () = msg_1(window, sel("makeKeyAndOrderFront:"), ptr::null_mut::<c_void>());
        let _: () = msg_1(ns_app, sel("activateIgnoringOtherApps:"), YES);
        presentation_options(true);

        let timer = msg_5::<id, f64, id, SEL, id, BOOL>(
            cls("NSTimer"),
            sel("timerWithTimeInterval:target:selector:userInfo:repeats:"),
            period.as_secs_f64().max(1.0 / 120.0),
            delegate,
            sel("onTick:"),
            ptr::null_mut(),
            YES,
        );
        set_ptr(delegate, TIMER_IVAR, timer.cast());
        let run_loop = msg_0::<id>(cls("NSRunLoop"), sel("mainRunLoop"));
        let _: () = msg_2(run_loop, sel("addTimer:forMode:"), timer, NSRunLoopCommonModes);

        let _: () = msg_0(ns_app, sel("run"));
        if !timer.is_null() {
            let _: () = msg_0(timer, sel("invalidate"));
        }
        set_ptr(delegate, APP_IVAR, ptr::null_mut());
        set_ptr(view, APP_IVAR, ptr::null_mut());
        let _: () = msg_1(window, sel("setDelegate:"), ptr::null_mut::<c_void>());
        let _: () = msg_1(ns_app, sel("setDelegate:"), ptr::null_mut::<c_void>());
        app.mac_view = None;
        app.mac_window = None;
    }
    drop(app);
    Ok(())
}
