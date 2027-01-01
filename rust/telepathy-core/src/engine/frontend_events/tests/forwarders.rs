use crate::engine::call::slot::CallId;
use crate::engine::frontend_events::FrontendEvents;
use crate::types::{
    CallState, CoreEvent, Statistics, VideoLifecycleEvent, VideoPhase, VideoRole, VideoSessionId,
    VideoSessionIdentity, VideoSource,
};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tokio::sync::mpsc::unbounded_channel;

/// The forwarder of a video session or of a call's statistics holds one event at a time,
/// however long the frontend takes. The events keep their order with the call states.
#[tokio::test]
async fn a_forwarded_event_waits_for_the_frontend_to_answer_the_one_before() {
    let (told, mut heard) = unbounded_channel();
    let answers = Arc::new(Semaphore::new(0));
    let events = {
        let answers = Arc::clone(&answers);
        FrontendEvents::new(Arc::new(move |event| {
            let (name, waits) = match event {
                CoreEvent::Call { state, .. } => (format!("{state:?}"), false),
                CoreEvent::Video(event) => (format!("{:?}", event.phase), true),
                CoreEvent::Statistics(sample) => (format!("{} ms", sample.latency), true),
                _ => return Box::pin(async { Ok(()) }),
            };
            told.send(name).unwrap();
            let answers = Arc::clone(&answers);
            Box::pin(async move {
                if waits {
                    answers.acquire().await?.forget();
                }
                Ok(())
            })
        }))
    };
    events.call_state(CallId(7), CallState::Connected);
    let forwarder = tokio::spawn({
        let events = events.clone();
        async move {
            for phase in [VideoPhase::Active, VideoPhase::Terminal] {
                let event = VideoLifecycleEvent {
                    identity: VideoSessionIdentity {
                        peer_id: String::new(),
                        session_id: VideoSessionId([0; 16]),
                    },
                    role: VideoRole::Sender,
                    source: VideoSource::Display,
                    phase,
                    terminal_reason: None,
                };
                events.video(event).await;
            }
            for latency in [20, 30] {
                let sample = Statistics {
                    latency,
                    ..Statistics::default()
                };
                events.statistics(sample).await;
            }
        }
    });

    assert_eq!(heard.recv().await.unwrap(), "Connected");
    for expected in ["Active", "Terminal", "20 ms", "30 ms"] {
        assert_eq!(heard.recv().await.unwrap(), expected);
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        events.flush_invocations().await;
        assert!(heard.try_recv().is_err(), "{expected} is not answered yet");
        answers.add_permits(1);
    }
    forwarder.await.unwrap();
}
