//! macOS: the Dock icon. While downloads are unfinished it is the app icon
//! dimmed, filling with color from the bottom ([NSApp
//! setApplicationIconImage:]), with a badge counting the downloads running
//! (the Dock tile's badgeLabel). Back to the bundle's icon (nil) and one
//! bounce (requestUserAttention:, nothing while torust is in front) when
//! everything has finished.
//!
//! AppKit only on the main thread: iced runs `update` (and so this) there,
//! inside the winit event loop; anything else is refused.
use super::fill::Fill;
use super::IconProgress;
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::NSObject;
use objc2::{class, msg_send, MainThreadMarker};
use objc2_foundation::{NSData, NSString};
use std::sync::OnceLock;

/// Pixels of the drawn icon: the Dock shows at most 128 pt (256 px on
/// Retina) outside magnification.
const PX: u32 = 256;
/// NSInformationalRequest: one bounce.
const NS_INFORMATIONAL_REQUEST: usize = 10;

/// Decoded and scaled once, on another thread (None: it failed, no fill).
static FILL: OnceLock<Option<Fill>> = OnceLock::new();

pub struct Icon {
    /// The percent drawn in the Dock now (None: the bundle's icon).
    drawn: Option<u8>,
    badge: u32,
}

impl Icon {
    pub fn new() -> Self {
        let _ = std::thread::Builder::new().name("torust-dock-icon".into()).spawn(|| {
            FILL.get_or_init(|| Fill::new(include_bytes!("../../../../packaging/icon-1024.png"), PX));
        });
        Self { drawn: None, badge: 0 }
    }

    pub fn apply(&mut self, v: IconProgress, bounce: bool) -> bool {
        if MainThreadMarker::new().is_none() {
            return false;
        }
        let (percent, badge) = match v {
            IconProgress::Idle => (None, 0),
            IconProgress::Bar { percent, downloading, .. } => (Some(percent), downloading),
        };
        let fill = match FILL.get() {
            Some(f) => f.as_ref(),
            // Not decoded yet: try again on a later update.
            None if percent.is_some() => return false,
            None => None,
        };
        autoreleasepool(|_| {
            // SAFETY: on the main thread (checked above); NSApplication's
            // sharedApplication returns the (running) app object.
            let app: Retained<NSObject> = unsafe { msg_send![class!(NSApplication), sharedApplication] };
            if percent != self.drawn {
                let image = percent.zip(fill).and_then(|(p, f)| f.png(p)).and_then(|png| ns_image(&png));
                // SAFETY: setApplicationIconImage: takes an NSImage or nil
                // (nil = the bundle's icon again).
                let _: () = unsafe { msg_send![&*app, setApplicationIconImage: image.as_deref()] };
                self.drawn = percent;
            }
            if badge != self.badge {
                let label = (badge > 0).then(|| NSString::from_str(&badge.to_string()));
                // SAFETY: dockTile returns the app's NSDockTile; setBadgeLabel:
                // takes an NSString or nil (no badge).
                let tile: Retained<NSObject> = unsafe { msg_send![&*app, dockTile] };
                let _: () = unsafe { msg_send![&*tile, setBadgeLabel: label.as_deref()] };
                self.badge = badge;
            }
            if bounce {
                // SAFETY: requestUserAttention: takes an
                // NSRequestUserAttentionType (NSUInteger) and returns a
                // request number (NSInteger); an informational request
                // ends by itself.
                let _: isize = unsafe { msg_send![&*app, requestUserAttention: NS_INFORMATIONAL_REQUEST] };
            }
        });
        true
    }
}

/// An NSImage from PNG data (None if AppKit can't read it).
fn ns_image(png: &[u8]) -> Option<Retained<NSObject>> {
    let data = NSData::with_bytes(png);
    // SAFETY: alloc + initWithData: is NSImage's designated way to read
    // image data; it returns nil (None) when the data is not an image.
    unsafe {
        let image: Allocated<NSObject> = msg_send![class!(NSImage), alloc];
        msg_send![image, initWithData: &*data]
    }
}
