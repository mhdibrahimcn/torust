//! macOS: a magnet / torust:// link or a .torrent opened from a browser or
//! Finder reaches a bundled app as an Apple Event (kAEGetURL, kAEOpenDocuments),
//! never as argv, and LaunchServices sends it to the running instance.
//! winit (under iced) installs no handler for either, so we add ours when the
//! app is about to finish launching (Apple's advice: earlier, AppKit replaces
//! them; later, cold-launch events are missed). Each link goes to the link
//! bus like any other. A Dock icon click on the running app (kAEReopenApplication)
//! brings back a window hidden to the menu bar, through the same bus.
use objc2::rc::Retained;
use objc2::runtime::NSObject;
use objc2::{define_class, msg_send, sel, AllocAnyThread};
use objc2_foundation::{NSAppleEventDescriptor, NSNotification, NSNotificationCenter, NSString};
use std::ptr::NonNull;

const fn fourcc(s: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*s)
}
const K_INTERNET_EVENT_CLASS: u32 = fourcc(b"GURL");
const K_AE_GET_URL: u32 = fourcc(b"GURL");
const K_CORE_EVENT_CLASS: u32 = fourcc(b"aevt");
const K_AE_OPEN_DOCUMENTS: u32 = fourcc(b"odoc");
const K_AE_REOPEN_APPLICATION: u32 = fourcc(b"rapp");
const KEY_DIRECT_OBJECT: u32 = fourcc(b"----");
const TYPE_FILE_URL: u32 = fourcc(b"furl");

fn direct_object(event: &NSAppleEventDescriptor) -> Option<Retained<NSAppleEventDescriptor>> {
    // SAFETY: paramDescriptorForKeyword: takes an AEKeyword (UInt32) and
    // returns an autoreleased descriptor or nil.
    unsafe { msg_send![event, paramDescriptorForKeyword: KEY_DIRECT_OBJECT] }
}

/// A descriptor holding one file -> its file:// URL string.
fn file_url(d: &NSAppleEventDescriptor) -> Option<String> {
    // SAFETY: coerceToDescriptorType: takes a DescType (UInt32), returns a
    // new descriptor or nil; absoluteString is an NSURL method.
    let furl: Option<Retained<NSAppleEventDescriptor>> = unsafe { msg_send![d, coerceToDescriptorType: TYPE_FILE_URL] };
    let furl = furl?;
    let url: Option<Retained<NSObject>> = unsafe { msg_send![&*furl, fileURLValue] };
    let url = url?;
    let s: Option<Retained<NSString>> = unsafe { msg_send![&*url, absoluteString] };
    s.map(|s| s.to_string())
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and LinkHandler has
    // no Drop.
    #[unsafe(super(NSObject))]
    #[name = "TorustLinkHandler"]
    struct LinkHandler;

    impl LinkHandler {
        #[unsafe(method(handleGetURL:withReply:))]
        fn handle_get_url(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            if let Some(s) = direct_object(event).and_then(|d| d.stringValue()) {
                crate::links::post(vec![s.to_string()]);
            }
        }

        #[unsafe(method(handleOpenDocuments:withReply:))]
        fn handle_open_documents(&self, event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            let Some(list) = direct_object(event) else { return };
            let n = list.numberOfItems();
            let mut out = vec![];
            if n <= 0 {
                out.extend(file_url(&list));
            }
            // Apple Event lists are 1-based.
            for i in 1..=n.min(crate::links::MAX_PER_MESSAGE as isize) {
                if let Some(d) = list.descriptorAtIndex(i) {
                    out.extend(file_url(&d));
                }
            }
            if !out.is_empty() {
                crate::links::post(out);
            }
        }

        /// A Dock click: an empty hand-off shows and focuses the window.
        #[unsafe(method(handleReopen:withReply:))]
        fn handle_reopen(&self, _event: &NSAppleEventDescriptor, _reply: &NSAppleEventDescriptor) {
            crate::links::post(vec![]);
        }
    }
);

impl LinkHandler {
    fn new() -> Retained<Self> {
        let this = Self::alloc();
        // SAFETY: NSObject's init.
        unsafe { msg_send![this, init] }
    }
}

fn install_handlers() {
    let handler = LinkHandler::new();
    let mgr: Retained<NSObject> = unsafe { msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager] };
    for (class, id, sel) in [
        (K_INTERNET_EVENT_CLASS, K_AE_GET_URL, sel!(handleGetURL:withReply:)),
        (K_CORE_EVENT_CLASS, K_AE_OPEN_DOCUMENTS, sel!(handleOpenDocuments:withReply:)),
        (K_CORE_EVENT_CLASS, K_AE_REOPEN_APPLICATION, sel!(handleReopen:withReply:)),
    ] {
        // SAFETY: the handler implements the selector with the
        // (event, reply) signature; class and id are FourCharCodes.
        let _: () = unsafe {
            msg_send![&*mgr, setEventHandler: &*handler, andSelector: sel, forEventClass: class, andEventID: id]
        };
    }
    // The event manager does not retain its handlers: keep ours forever.
    std::mem::forget(handler);
}

/// Call once in main(), before the event loop starts.
pub fn install() {
    let center = NSNotificationCenter::defaultCenter();
    let name = NSString::from_str("NSApplicationWillFinishLaunchingNotification");
    let block = block2::RcBlock::new(|_n: NonNull<NSNotification>| install_handlers());
    // SAFETY: a nil object and queue mean any sender, delivered on the
    // posting (main) thread; the block captures nothing.
    let token = unsafe { center.addObserverForName_object_queue_usingBlock(Some(&name), None, None, &block) };
    std::mem::forget(token);
}
