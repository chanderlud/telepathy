use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, ProtocolObject};
use objc2_avf_audio::{
    AVAudioSessionPortBuiltInReceiver, AVAudioSessionPortBuiltInSpeaker,
    AVAudioSessionRouteChangeNotification, AVAudioSessionRouteChangePreviousRouteKey,
    AVAudioSessionRouteChangeReason, AVAudioSessionRouteChangeReasonKey,
    AVAudioSessionRouteDescription,
};
use objc2_foundation::{NSNotification, NSNotificationCenter, NSNumber, NSString};
use std::ptr::NonNull;

/// Calls back when a headset or another external output disconnects, until it is dropped.
pub(super) struct HeadsetWatch {
    observer: Retained<ProtocolObject<dyn NSObjectProtocol>>,
}

impl HeadsetWatch {
    /// `disconnected` runs on the thread that posts the notification.
    pub(super) fn start(disconnected: impl Fn() + Send + Sync + 'static) -> Option<Self> {
        let block = RcBlock::new(move |notification: NonNull<NSNotification>| {
            // SAFETY: the notification is valid for the length of the callback.
            if lost_external_output(unsafe { notification.as_ref() }) {
                disconnected();
            }
        });
        // SAFETY: the block takes the notification that the center passes, and it can run on
        // any thread because `disconnected` is `Send` and `Sync`.
        let observer = unsafe {
            NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(
                Some(AVAudioSessionRouteChangeNotification?),
                None,
                None,
                &block,
            )
        };
        Some(Self { observer })
    }
}

// SAFETY: the observer is an opaque token for `removeObserver`, and the notification center
// can be used from any thread.
unsafe impl Send for HeadsetWatch {}
unsafe impl Sync for HeadsetWatch {}

impl Drop for HeadsetWatch {
    fn drop(&mut self) {
        // SAFETY: `observer` is the token that the same center returned.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(self.observer.as_ref()) };
    }
}

fn lost_external_output(notification: &NSNotification) -> bool {
    // SAFETY: these statics are constants of the framework.
    let (reason_key, route_key, built_in) = unsafe {
        (
            AVAudioSessionRouteChangeReasonKey,
            AVAudioSessionRouteChangePreviousRouteKey,
            [
                AVAudioSessionPortBuiltInReceiver,
                AVAudioSessionPortBuiltInSpeaker,
            ],
        )
    };
    let reason = user_info(notification, reason_key)
        .and_then(|reason| reason.downcast::<NSNumber>().ok())
        .map(|reason| AVAudioSessionRouteChangeReason(reason.unsignedIntegerValue()));
    if reason != Some(AVAudioSessionRouteChangeReason::OldDeviceUnavailable) {
        return false;
    }
    let previous = user_info(notification, route_key)
        .and_then(|route| route.downcast::<AVAudioSessionRouteDescription>().ok());
    previous.is_some_and(|route| {
        // SAFETY: a route description does not change after its creation.
        let outputs = unsafe { route.outputs() };
        outputs.iter().any(|output| {
            let port = unsafe { output.portType() };
            !built_in.contains(&Some(&*port))
        })
    })
}

fn user_info(notification: &NSNotification, key: Option<&NSString>) -> Option<Retained<AnyObject>> {
    notification.userInfo()?.objectForKey(key?)
}
