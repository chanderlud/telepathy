use super::prompt;
use super::sleeping_frontend::SleepingFrontend;
use crate::engine::call::slot::CallId;
use crate::types::SessionStatus;
use iroh::SecretKey;
use tokio::sync::oneshot;

/// A caller can withdraw its offer and call again, each time with a large ringtone.
#[tokio::test]
async fn a_sleeping_frontend_gets_three_prompts_and_then_the_one_that_still_rings() {
    let frontend = SleepingFrontend::new();
    let events = &frontend.events;
    let peer = SecretKey::generate().public();
    for call in 1..=10 {
        let _shown = events.incoming_call(prompt(call, peer));
        events.incoming_call_closed(CallId(call));
    }
    events.flush_invocations().await;
    assert_eq!(
        frontend.told(),
        [
            "prompt 1", "closed 1", "prompt 2", "closed 2", "prompt 3", "closed 3"
        ]
    );

    events.session_status(SessionStatus::Inactive, peer);
    events.session_status(SessionStatus::Connecting, peer);
    let mut failed = events.incoming_call(prompt(11, peer));
    events.flush_invocations().await;
    assert_eq!(frontend.told(), [format!("{peer} Inactive")]);
    events.incoming_call_closed(CallId(3));
    events.flush_invocations().await;
    assert_eq!(
        frontend.told(),
        [format!("{peer} Connecting"), "closed 3".to_string()],
        "the end of another call leaves the prompt waiting"
    );
    events.session_status(SessionStatus::Inactive, peer);
    assert!(matches!(
        failed.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));

    frontend.wake_up().await;

    assert_eq!(
        frontend.told(),
        [format!("{peer} Inactive"), "prompt 11".to_string()]
    );
    // Awake, it gets each prompt at once.
    for call in 12..=20 {
        let _shown = events.incoming_call(prompt(call, peer));
        events.flush_invocations().await;
        assert_eq!(frontend.told(), [format!("prompt {call}")]);
    }
}
