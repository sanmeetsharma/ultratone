#![allow(non_camel_case_types, non_snake_case, non_upper_case_globals, dead_code)]

use std::{
    ffi::{c_char, c_void, CStr, CString},
    io::Write,
    process::{Command, Stdio},
};

pub type id = *mut c_void;
pub type Class = *mut c_void;
pub type SEL = *mut c_void;
pub type BOOL = libc::c_char;
pub type NSInteger = libc::c_long;
pub type NSUInteger = libc::c_ulong;
pub type CGFloat = f64;
pub type CFTypeRef = *const c_void;
pub type CFStringRef = *const c_void;
pub type CFDataRef = *const c_void;
pub type CFAllocatorRef = *const c_void;
pub type CFIndex = libc::c_long;
pub type CFStringEncoding = u32;

pub const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
pub const YES: BOOL = 1;
pub const NO: BOOL = 0;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct CGPoint {
    pub x: CGFloat,
    pub y: CGFloat,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct CGSize {
    pub width: CGFloat,
    pub height: CGFloat,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}

pub fn cg_rect(x: f64, y: f64, w: f64, h: f64) -> CGRect {
    CGRect {
        origin: CGPoint { x, y },
        size: CGSize {
            width: w,
            height: h,
        },
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct CGAffineTransform {
    pub a: CGFloat,
    pub b: CGFloat,
    pub c: CGFloat,
    pub d: CGFloat,
    pub tx: CGFloat,
    pub ty: CGFloat,
}

extern "C" {
    pub fn objc_getClass(name: *const c_char) -> Class;
    pub fn objc_allocateClassPair(superclass: Class, name: *const c_char, extra: usize) -> Class;
    pub fn objc_registerClassPair(cls: Class);
    pub fn class_addMethod(cls: Class, name: SEL, imp: *const c_void, types: *const c_char) -> BOOL;
    pub fn class_addIvar(
        cls: Class,
        name: *const c_char,
        size: usize,
        alignment: u8,
        types: *const c_char,
    ) -> BOOL;
    pub fn sel_registerName(name: *const c_char) -> SEL;
    pub fn object_getInstanceVariable(obj: id, name: *const c_char, out: *mut *mut c_void) -> *mut c_void;
    pub fn object_setInstanceVariable(obj: id, name: *const c_char, val: *mut c_void) -> *mut c_void;
    pub fn objc_msgSend();

    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFStringCreateWithBytes(
        alloc: CFAllocatorRef,
        bytes: *const u8,
        num_bytes: CFIndex,
        encoding: CFStringEncoding,
        is_external: u8,
    ) -> CFStringRef;
    pub fn CFDataCreate(alloc: CFAllocatorRef, bytes: *const u8, length: CFIndex) -> CFDataRef;
    pub fn CFDataGetBytePtr(theData: CFDataRef) -> *const u8;
    pub fn CFDataGetLength(theData: CFDataRef) -> CFIndex;
    pub fn CFArrayGetCount(theArray: CFTypeRef) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(theArray: CFTypeRef, idx: CFIndex) -> *const c_void;
    pub fn CFDictionaryCreate(
        alloc: CFAllocatorRef,
        keys: *const *const c_void,
        values: *const *const c_void,
        numValues: CFIndex,
        keyCallBacks: *const c_void,
        valueCallBacks: *const c_void,
    ) -> CFTypeRef;

    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;
}

pub fn cls(name: &str) -> Class {
    let c = CString::new(name).unwrap();
    unsafe { objc_getClass(c.as_ptr()) }
}

pub fn sel(name: &str) -> SEL {
    let c = CString::new(name).unwrap();
    unsafe { sel_registerName(c.as_ptr()) }
}

// Explicit function pointer casts required for Apple Silicon ARM64 objc_msgSend ABI.
#[inline]
pub unsafe fn msg_0<R>(obj: id, s: SEL) -> R {
    let f: unsafe extern "C" fn(id, SEL) -> R = std::mem::transmute(objc_msgSend as *const c_void);
    f(obj, s)
}

#[inline]
pub unsafe fn msg_1<R, A>(obj: id, s: SEL, a: A) -> R {
    let f: unsafe extern "C" fn(id, SEL, A) -> R = std::mem::transmute(objc_msgSend as *const c_void);
    f(obj, s, a)
}

#[inline]
pub unsafe fn msg_2<R, A, B>(obj: id, s: SEL, a: A, b: B) -> R {
    let f: unsafe extern "C" fn(id, SEL, A, B) -> R =
        std::mem::transmute(objc_msgSend as *const c_void);
    f(obj, s, a, b)
}

#[inline]
pub unsafe fn msg_3<R, A, B, C>(obj: id, s: SEL, a: A, b: B, c: C) -> R {
    let f: unsafe extern "C" fn(id, SEL, A, B, C) -> R =
        std::mem::transmute(objc_msgSend as *const c_void);
    f(obj, s, a, b, c)
}

#[inline]
pub unsafe fn msg_4<R, A, B, C, D>(obj: id, s: SEL, a: A, b: B, c: C, d: D) -> R {
    let f: unsafe extern "C" fn(id, SEL, A, B, C, D) -> R =
        std::mem::transmute(objc_msgSend as *const c_void);
    f(obj, s, a, b, c, d)
}

#[inline]
pub unsafe fn msg_5<R, A, B, C, D, E>(obj: id, s: SEL, a: A, b: B, c: C, d: D, e: E) -> R {
    let f: unsafe extern "C" fn(id, SEL, A, B, C, D, E) -> R =
        std::mem::transmute(objc_msgSend as *const c_void);
    f(obj, s, a, b, c, d, e)
}

pub struct AutoreleasePool(id);

impl AutoreleasePool {
    pub fn new() -> Self {
        unsafe {
            let pool: id = msg_0(msg_0(cls("NSAutoreleasePool"), sel("alloc")), sel("init"));
            Self(pool)
        }
    }
}

impl Drop for AutoreleasePool {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _: () = msg_0(self.0, sel("drain"));
            }
        }
    }
}

pub fn cf_str(text: &str) -> CFStringRef {
    unsafe {
        CFStringCreateWithBytes(
            std::ptr::null(),
            text.as_ptr(),
            text.len() as CFIndex,
            K_CF_STRING_ENCODING_UTF8,
            0,
        )
    }
}

pub fn ns_string(text: &str) -> id {
    unsafe {
        let s = cf_str(text);
        if s.is_null() {
            return std::ptr::null_mut();
        }
        let obj: id = msg_0(s as id, sel("autorelease"));
        obj
    }
}

pub unsafe fn ns_string_to_rust(ns: id) -> String {
    if ns.is_null() {
        return String::new();
    }
    let ptr: *const c_char = msg_0(ns, sel("UTF8String"));
    if ptr.is_null() {
        String::new()
    } else {
        CStr::from_ptr(ptr).to_string_lossy().into_owned()
    }
}

pub fn open_url(url: &str) -> bool {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return false;
    }
    Command::new("/usr/bin/open")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .is_ok()
}

pub fn osascript(script: &str) -> Option<String> {
    let mut child = Command::new("/usr/bin/osascript")
        .arg("-")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub fn is_process_running(bundle_or_name: &str) -> bool {
    Command::new("/usr/bin/pgrep")
        .args(["-x", bundle_or_name])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

pub fn pids_by_name(name: &str) -> Vec<u32> {
    let Ok(out) = Command::new("/usr/bin/pgrep")
        .args(["-ix", name])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.trim().parse::<u32>().ok())
        .collect()
}
