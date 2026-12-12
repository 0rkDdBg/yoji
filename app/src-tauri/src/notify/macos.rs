//! Notifications in the macOS Notification Center. Each card is a request
//! whose identifier is the card's key, so a newer one for the same
//! conversation replaces the old one. The link opened on click is carried in
//! the request's userInfo.
//!
//! Notification Center serves app bundles only. Run as a bare binary, as
//! `cargo run` does, yoji shows no notifications.

use std::sync::{Mutex, mpsc};
use std::time::Duration;

use block2::{DynBlock, RcBlock};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{NSArray, NSDictionary, NSError, NSString, ns_string};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions,
    UNNotificationRequest, UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter,
    UNUserNotificationCenterDelegate,
};
use tauri::AppHandle;

use super::{Card, Trouble};

/// Returns whether yoji runs from …/yoji.app/Contents/MacOS/yoji.
fn bundled() -> bool {
    std::env::current_exe()
        .is_ok_and(|exe| exe.ancestors().nth(3).and_then(|app| app.extension()).is_some_and(|e| e == "app"))
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and Delegate does
    // not implement Drop.
    #[unsafe(super(NSObject))]
    #[name = "YojiNotificationDelegate"]
    #[ivars = AppHandle]
    struct Delegate;

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for Delegate {}

    // SAFETY: the methods have the protocol's signatures.
    unsafe impl UNUserNotificationCenterDelegate for Delegate {
        // Show notifications even while yoji is in the foreground.
        #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
        fn will_present(
            &self,
            _center: &UNUserNotificationCenter,
            _notification: &UNNotification,
            handler: &DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
        ) {
            handler.call((UNNotificationPresentationOptions::Banner
                | UNNotificationPresentationOptions::List
                | UNNotificationPresentationOptions::Sound,));
        }

        // On click, bring up the window at what the notification is about.
        #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
        fn did_receive(
            &self,
            _center: &UNUserNotificationCenter,
            response: &UNNotificationResponse,
            handler: &DynBlock<dyn Fn()>,
        ) {
            let info = response.notification().request().content().userInfo();
            // SAFETY: yoji's notifications carry strings keyed by strings.
            let info: &NSDictionary<NSString, AnyObject> = unsafe { info.cast_unchecked() };
            let target = info.objectForKey(ns_string!("target"));
            crate::background::show(self.ivars());
            if let Some(target) = target.as_deref().and_then(|t| t.downcast_ref::<NSString>()) {
                crate::Opens::open(self.ivars(), target.to_string());
            }
            handler.call(());
        }
    }
);

impl Delegate {
    fn new(handle: AppHandle) -> Retained<Self> {
        let this = Self::alloc().set_ivars(handle);
        // SAFETY: NSObject's init on a freshly allocated object.
        unsafe { msg_send![super(this), init] }
    }
}

pub fn init(handle: &AppHandle) {
    if !bundled() {
        return;
    }
    let delegate = Delegate::new(handle.clone());
    UNUserNotificationCenter::currentNotificationCenter().setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    // The center holds its delegate weakly. This one lives as long as yoji.
    std::mem::forget(delegate);
}

/// Shows the cards, requesting authorization first every time. The first
/// request prompts the user. Later ones only return the answer.
pub fn show(cards: &[Card]) -> Result<(), Trouble> {
    if !bundled() {
        return Err(Trouble::Failed("yoji 要从 yoji.app 启动才能发通知".into()));
    }
    let (tx, rx) = mpsc::channel();
    let waiting = Mutex::new(Some((cards.to_vec(), tx)));
    let asked = RcBlock::new(move |allowed: Bool, error: *mut NSError| {
        let Some((cards, tx)) = waiting.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        if !allowed.as_bool() {
            // SAFETY: the error is null or an NSError.
            let _ = tx.send(Err(unsafe { error.as_ref() }.map_or(Trouble::Denied, trouble)));
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        for card in &cards {
            add(&center, card, tx.clone());
        }
    });
    UNUserNotificationCenter::currentNotificationCenter().requestAuthorizationWithOptions_completionHandler(
        UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound,
        &asked,
    );
    drop(asked);
    let mut result = Ok(());
    for i in 0..cards.len() {
        match rx.recv_timeout(Duration::from_secs(if i == 0 { 3 } else { 5 })) {
            Ok(Err(Trouble::Denied)) => return Err(Trouble::Denied),
            Ok(r) => result = result.and(r),
            // The user is being prompted and may take a while. The
            // notifications are shown if they allow them.
            Err(mpsc::RecvTimeoutError::Timeout) if i == 0 => return Ok(()),
            Err(_) => break,
        }
    }
    result
}

fn add(center: &UNUserNotificationCenter, card: &Card, done: mpsc::Sender<Result<(), Trouble>>) {
    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(&card.title));
    content.setBody(&NSString::from_str(&card.body));
    content.setSound(Some(&UNNotificationSound::defaultSound()));
    let target = NSString::from_str(&card.target);
    let info = NSDictionary::from_slices(&[ns_string!("target")], &[&*target]);
    // SAFETY: a dictionary of strings keyed by strings is a property list,
    // as userInfo requires.
    unsafe { content.setUserInfo(info.cast_unchecked()) };
    let request =
        UNNotificationRequest::requestWithIdentifier_content_trigger(&NSString::from_str(&card.key), &content, None);
    let added = RcBlock::new(move |error: *mut NSError| {
        // SAFETY: the error is null or an NSError.
        let _ = done.send(unsafe { error.as_ref() }.map_or(Ok(()), |e| Err(trouble(e))));
    });
    center.addNotificationRequest_withCompletionHandler(&request, Some(&added));
}

fn trouble(e: &NSError) -> Trouble {
    // UNErrorCodeNotificationsNotAllowed.
    if e.code() == 1 && e.domain().to_string() == "UNErrorDomain" {
        Trouble::Denied
    } else {
        Trouble::Failed(e.localizedDescription().to_string())
    }
}

pub fn withdraw(keys: &[String]) {
    if !bundled() {
        return;
    }
    let keys: Vec<Retained<NSString>> = keys.iter().map(|k| NSString::from_str(k)).collect();
    UNUserNotificationCenter::currentNotificationCenter()
        .removeDeliveredNotificationsWithIdentifiers(&NSArray::from_retained_slice(&keys));
}
