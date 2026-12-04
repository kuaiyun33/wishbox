use std::ffi::{CString, c_void};

use objc2::ffi::{class_addMethod, method_getTypeEncoding, object_setClass};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool, ClassBuilder, Imp, Sel};
use objc2::{ClassType, msg_send, sel};
use objc2_app_kit::{NSButton, NSView, NSWindow, NSWindowButton};
use objc2_foundation::NSPoint;

/// 标题栏只保留红绿灯的点击
///
/// 注：透明标题栏盖住头部，不放行的话拖拽区域收不到按下
pub fn pass_titlebar_clicks(ns_window: *mut c_void) {
    unsafe {
        let window = &*(ns_window as *const NSWindow);
        let Some(close) = window.standardWindowButton(NSWindowButton::CloseButton) else {
            return;
        };
        let Some(content) = window.contentView() else {
            return;
        };
        let Some(frame) = content.superview() else {
            return;
        };
        // 注：标题栏每一层 hitTest 失败时会返回自己，只改最外层挡不住
        let mut current = close.superview();
        while let Some(view) = current {
            if ptr_eq(&view, &frame) {
                break;
            }
            let class = pass_through_class(view.class());
            let object = Retained::as_ptr(&view) as *mut AnyObject;
            object_setClass(object, class);
            current = view.superview();
        }
    }
}

fn ptr_eq(left: &Retained<NSView>, right: &Retained<NSView>) -> bool {
    std::ptr::eq(Retained::as_ptr(left), Retained::as_ptr(right))
}

fn pass_through_class(superclass: &AnyClass) -> &'static AnyClass {
    let name = CString::new(format!(
        "ZiyongPass_{}",
        superclass.name().to_string_lossy()
    ))
    .unwrap();
    if let Some(existing) = AnyClass::get(&name) {
        return existing;
    }
    let method = superclass
        .instance_method(sel!(hitTest:))
        .expect("hitTest:");
    let class = ClassBuilder::new(&name, superclass)
        .expect("ZiyongPass")
        .register();
    unsafe {
        let types = method_getTypeEncoding(method);
        let added = class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            sel!(hitTest:),
            std::mem::transmute::<
                unsafe extern "C-unwind" fn(*mut AnyObject, Sel, NSPoint) -> *mut AnyObject,
                Imp,
            >(hit_test),
            types,
        );
        assert!(added.as_bool(), "hitTest: 没有挂上");
    }
    class
}

unsafe extern "C-unwind" fn hit_test(
    this: *mut AnyObject,
    _cmd: Sel,
    point: NSPoint,
) -> *mut AnyObject {
    unsafe {
        let class: &AnyClass = msg_send![this, class];
        let Some(superclass) = class.superclass() else {
            return std::ptr::null_mut();
        };
        let hit: *mut AnyObject = msg_send![super(this, superclass), hitTest: point];
        if hit.is_null() || !inside_window_button(hit, this) {
            std::ptr::null_mut()
        } else {
            hit
        }
    }
}

unsafe fn inside_window_button(mut view: *mut AnyObject, stop: *mut AnyObject) -> bool {
    let button = NSButton::class();
    let stop_ptr = stop.cast_const();
    unsafe {
        while !view.is_null() {
            if std::ptr::eq(view.cast_const(), stop_ptr) {
                return false;
            }
            let is_button: Bool = msg_send![view, isKindOfClass: button];
            if is_button.as_bool() {
                return true;
            }
            view = msg_send![view, superview];
        }
    }
    false
}
